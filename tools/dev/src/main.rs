//! Dev server lifecycle manager for AI agents (mirrors Go `scripts/dev`).
//!
//! Cross-platform: Mac/Linux/Windows, needs cargo only (no bash/make).
//! Run from the repo root, via just or directly:
//!
//! ```sh
//! just dev-bg      # or: cargo run -p fondasi-dev -- background
//! just dev-status  # or: cargo run -p fondasi-dev -- status
//! just dev-logs    # or: cargo run -p fondasi-dev -- logs
//! just dev-stop    # or: cargo run -p fondasi-dev -- stop
//! ```
//!
//! Commands: run (= foreground, human), background, status, stop, logs,
//! restart, smoke, guard, css, js, reset. Lock file: `.fondasi/dev.json`.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TAILWIND_VERSION: &str = "v4.3.5";
/// Pinned esbuild (mirrors Go `github.com/evanw/esbuild` — but Rust has no
/// in-process API, so tools/dev downloads the platform binary instead).
/// Binaries ship via npm platform tarballs (upstream publishes no GitHub
/// binaries): https://registry.npmjs.org/@esbuild/<pkg>/-/<pkg>-<ver>.tgz
const ESBUILD_VERSION: &str = "0.28.2";
const READY_MARK: &str = "fondasi listening";

#[derive(Debug)]
struct Lock {
    pid: u32,
    port: String,
    url: String,
    started_at: String,
}

fn root_dir() -> PathBuf {
    // The manager always runs from the repo root (just recipes run there too).
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn run_dir(root: &Path) -> PathBuf {
    root.join(".fondasi")
}

fn lock_path(root: &Path) -> PathBuf {
    run_dir(root).join("dev.json")
}

fn log_path(root: &Path) -> PathBuf {
    run_dir(root).join("dev.log")
}

fn env_or(key: &str, def: &str) -> String {
    env::var(key).unwrap_or_else(|_| def.to_string())
}

/// Load `.env` (repo root) into this process: real env wins, `.env` fills gaps.
/// Minimal parser: `KEY=VALUE`, skips blanks/`#`, strips `export ` and quotes.
fn load_dotenv(root: &Path) {
    let Ok(text) = fs::read_to_string(root.join(".env")) else {
        return;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() || env::var(key).is_ok() {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        env::set_var(key, val);
    }
}

fn read_lock(root: &Path) -> Option<Lock> {
    let text = fs::read_to_string(lock_path(root)).ok()?;
    let mut pid = None;
    let mut port = None;
    let mut url = None;
    let mut started_at = None;
    for line in text.lines() {
        let line = line.trim().trim_matches(',').trim_matches('{').trim_matches('}');
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let val = v.trim().trim_matches('"');
        match k.trim().trim_matches('"') {
            "pid" => pid = val.parse().ok(),
            "port" => port = Some(val.to_string()),
            "url" => url = Some(val.to_string()),
            "startedAt" => started_at = Some(val.to_string()),
            _ => {}
        }
    }
    Some(Lock {
        pid: pid?,
        port: port?,
        url: url?,
        started_at: started_at.unwrap_or_default(),
    })
}

fn write_lock(root: &Path, pid: u32, port: &str, url: &str) {
    let _ = fs::create_dir_all(run_dir(root));
    // UTC timestamp without deps: fall back to empty on clock failure is fine.
    let started_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("@{}", d.as_secs()))
        .unwrap_or_default();
    let body = format!(
        "{{\n  \"pid\": {pid},\n  \"port\": \"{port}\",\n  \"url\": \"{url}\",\n  \"startedAt\": \"{started_at}\"\n}}\n"
    );
    let _ = fs::write(lock_path(root), body);
}

#[cfg(not(windows))]
fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output();
    match out {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout);
            text.contains(&format!("\"{pid}\""))
        }
        Err(_) => false,
    }
}

struct HttpResp {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn http_raw(port: &str, req: &str) -> Option<HttpResp> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .to_socket_addrs()
        .ok()?
        .next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    // Server closes the connection (Connection: close) — read till EOF.
    let _ = stream.read_to_end(&mut buf);
    parse_response(&buf)
}

fn parse_response(buf: &[u8]) -> Option<HttpResp> {
    let text = String::from_utf8_lossy(buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let mut lines = head.lines();
    let status_line = lines.next()?;
    let status: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    Some(HttpResp {
        status,
        headers,
        body: body.to_string(),
    })
}

fn http_get(port: &str, path: &str, cookies: &[(String, String)]) -> Option<HttpResp> {
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    if !cookies.is_empty() {
        let jar: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        req.push_str(&format!("Cookie: {}\r\n", jar.join("; ")));
    }
    req.push_str("\r\n");
    http_raw(port, &req)
}

fn http_post_form(port: &str, path: &str, form: &str, cookies: &[(String, String)]) -> Option<HttpResp> {
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n",
        form.len()
    );
    if !cookies.is_empty() {
        let jar: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        req.push_str(&format!("Cookie: {}\r\n", jar.join("; ")));
    }
    req.push_str(&format!("\r\n{form}"));
    http_raw(port, &req)
}

fn port_busy(port: &str) -> bool {
    matches!(http_get(port, "/healthz", &[]), Some(r) if r.status == 200)
}

fn managed_up(root: &Path, port: &str) -> bool {
    match read_lock(root) {
        Some(l) => alive(l.pid) || port_busy(port),
        None => false,
    }
}

fn last_lines(path: &Path, n: usize) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].iter().map(|s| s.to_string()).collect()
}

fn has_ready_line(root: &Path) -> bool {
    fs::read_to_string(log_path(root))
        .map(|t| t.contains(READY_MARK))
        .unwrap_or(false)
}

fn ensure_watch() -> Result<(), String> {
    if Command::new("cargo")
        .args(["watch", "--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    println!("installing cargo-watch (one-time, auto-reload needs it)...");
    let st = Command::new("cargo")
        .args(["install", "cargo-watch", "--locked"])
        .status()
        .map_err(|e| format!("could not run cargo install: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err("cargo install cargo-watch failed — install it manually, then retry".into())
    }
}

fn tailwind_asset() -> Result<&'static str, String> {
    // Must stay in sync with Go Makefile TAILWIND_VER.
    if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        Ok("tailwindcss-macos-arm64")
    } else if cfg!(target_os = "macos") {
        Ok("tailwindcss-macos-x64")
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "aarch64") {
        Ok("tailwindcss-linux-arm64")
    } else if cfg!(target_os = "linux") {
        Ok("tailwindcss-linux-x64")
    } else if cfg!(target_os = "windows") && cfg!(target_arch = "aarch64") {
        Ok("tailwindcss-windows-arm64.exe")
    } else if cfg!(target_os = "windows") {
        Ok("tailwindcss-windows-x64.exe")
    } else {
        Err("tailwind: unsupported OS/arch".into())
    }
}

fn ensure_tailwind(root: &Path) -> Result<PathBuf, String> {    let exe = if cfg!(windows) {
        "tailwindcss.exe"
    } else {
        "tailwindcss"
    };
    let bin = root.join(".tools").join(exe);
    if bin.is_file() {
        return Ok(bin);
    }
    let asset = tailwind_asset()?;
    println!("downloading tailwind {TAILWIND_VERSION} {asset} (one-time)...");
    let url = format!(
        "https://github.com/tailwindlabs/tailwindcss/releases/download/{TAILWIND_VERSION}/{asset}"
    );
    // GitHub serves a redirect chain — download_file follows it (curl/-L).
    download_file(&url, &bin)?;
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = fs::metadata(&bin)
            .map_err(|e| format!("tailwind: {e}"))?
            .permissions();
        perm.set_mode(0o755);
        fs::set_permissions(&bin, perm).map_err(|e| format!("tailwind: {e}"))?;
    }
    Ok(bin)
}

/// npm platform package for this OS/arch (same matrix shape as tailwind).
fn esbuild_pkg() -> Result<&'static str, String> {
    if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        Ok("darwin-arm64")
    } else if cfg!(target_os = "macos") {
        Ok("darwin-x64")
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "aarch64") {
        Ok("linux-arm64")
    } else if cfg!(target_os = "linux") && cfg!(target_arch = "arm") {
        Ok("linux-arm")
    } else if cfg!(target_os = "linux") {
        Ok("linux-x64")
    } else if cfg!(target_os = "windows") && cfg!(target_arch = "aarch64") {
        Ok("win32-arm64")
    } else if cfg!(target_os = "windows") {
        Ok("win32-x64")
    } else {
        Err("esbuild: unsupported OS/arch".into())
    }
}

fn esbuild_tarball(pkg: &str) -> String {
    format!("https://registry.npmjs.org/@esbuild/{pkg}/-/{pkg}-{ESBUILD_VERSION}.tgz")
}

fn ensure_esbuild(root: &Path) -> Result<PathBuf, String> {
    let exe = if cfg!(windows) { "esbuild.exe" } else { "esbuild" };
    let bin = root.join(".tools").join(exe);
    if bin.is_file() {
        return Ok(bin);
    }
    let pkg = esbuild_pkg()?;
    println!("downloading esbuild {ESBUILD_VERSION} {pkg} (one-time)...");
    let tgz = root.join(".tools").join(format!("esbuild-{ESBUILD_VERSION}-{pkg}.tgz"));
    download_file(&esbuild_tarball(pkg), &tgz)?;
    // Tarball layout: package/bin/esbuild[.exe]. System tar exists on
    // macOS/Linux and Windows 10+; no extra deps.
    let members = if cfg!(windows) { "package/bin/esbuild.exe" } else { "package/bin/esbuild" };
    let st = Command::new("tar")
        .args(["-xzf"])
        .arg(&tgz)
        .args(["-C", ".tools", members])
        .current_dir(root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_file(&tgz);
    match st {
        Ok(s) if s.success() => {}
        _ => return Err("esbuild: extract failed (need `tar`) — or place the esbuild binary at .tools/esbuild manually".into()),
    }
    let got = root.join(".tools").join(members);
    if got != bin {
        fs::rename(&got, &bin).map_err(|e| format!("esbuild: {e}"))?;
    }
    let _ = fs::remove_dir_all(root.join(".tools").join("package"));
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = fs::metadata(&bin)
            .map_err(|e| format!("esbuild: {e}"))?
            .permissions();
        perm.set_mode(0o755);
        fs::set_permissions(&bin, perm).map_err(|e| format!("esbuild: {e}"))?;
    }
    Ok(bin)
}

/// Download a file over HTTPS: curl (`-sSL`, follows redirects) when present,
/// else PowerShell `Invoke-WebRequest` on Windows, else fail with a hint.
fn download_file(url: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir .tools: {e}"))?;
    }
    if Command::new("curl")
        .args(["-sSL", "-o"])
        .arg(dest)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
        && dest.is_file()
    {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let ps = format!(
            "Invoke-WebRequest -Uri '{}' -OutFile '{}'",
            url,
            dest.display()
        );
        if Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && dest.is_file()
        {
            return Ok(());
        }
    }
    Err(format!(
        "could not download {url} — install curl, or place the binary at {} manually",
        dest.display()
    ))
}

fn server_env(port: &str, agent: bool) -> Vec<(String, String)> {
    let mut v = vec![
        ("PORT".into(), port.to_string()),
        (
            "DB_PATH".into(),
            env_or("DB_PATH", "./data/app.db"),
        ),
        (
            "BASE_URL".into(),
            env_or("BASE_URL", &format!("http://localhost:{port}")),
        ),
        ("APP_ENV".into(), "dev".into()),
        ("EMAIL_DRIVER".into(), "log".into()),
    ];
    if agent {
        v.push(("RUN_BY".into(), "agent".into()));
    }
    v
}

fn cmd_css(root: &Path) -> i32 {
    let tw = match ensure_tailwind(root) {
        Ok(t) => t,
        Err(e) => {
            println!("{e}");
            return 1;
        }
    };
    // Build to a temp file first: identical output must not bump mtime,
    // or the watcher would restart the server on every template-only save.
    if let Err(e) = fs::create_dir_all(root.join(".fondasi")) {
        println!("mkdir .fondasi: {e}");
        return 1;
    }
    let tmp = root.join(".fondasi/app.css.tmp");
    let st = Command::new(&tw)
        .arg("-i")
        .arg("web/assets/input.css")
        .arg("-o")
        .arg(&tmp)
        .arg("--minify")
        .current_dir(root)
        .status();
    match st {
        Ok(s) if s.success() => {
            let out = root.join("web/static/app.css");
            let fresh = fs::read(&tmp).unwrap_or_default();
            let same = fs::read(&out).map(|old| old == fresh).unwrap_or(false);
            let _ = fs::remove_file(&tmp);
            if same {
                println!("css: web/static/app.css unchanged");
            } else {
                if let Err(e) = fs::write(&out, fresh) {
                    println!("css: write failed: {e}");
                    return 1;
                }
                println!("css: web/static/app.css rebuilt");
            }
            write_css_memo(root);
            clean_dev_assets(root);
            0
        }
        _ => {
            println!("css: tailwind build failed");
            1
        }
    }
}

/// Fingerprint of the CSS inputs: tailwind version + input.css + every
/// web/templates/**/*.html (sorted). A template class addition changes the
/// fingerprint, so `css-if-changed` rebuilds exactly when needed.
fn css_fingerprint(root: &Path) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    fn hash_file<H: Hasher>(h: &mut H, path: &Path) {
        // Missing file still advances the hash (its absence is state too).
        match fs::read(path) {
            Ok(b) => b.hash(h),
            Err(_) => path.hash(h),
        }
    }
    fn collect_html(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_html(&p, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some("html") {
                out.push(p);
            }
        }
    }
    let mut h = DefaultHasher::new();
    TAILWIND_VERSION.hash(&mut h);
    hash_file(&mut h, &root.join("web/assets/input.css"));
    let mut templates = Vec::new();
    collect_html(&root.join("web/templates"), &mut templates);
    templates.sort();
    for p in &templates {
        p.strip_prefix(root).unwrap_or(p).to_string_lossy().hash(&mut h);
        hash_file(&mut h, p);
    }
    format!("{:x}", h.finish())
}

/// Record the current fingerprint so `css-if-changed` can skip rebuilds.
fn write_css_memo(root: &Path) {
    let _ = fs::create_dir_all(root.join(".fondasi"));
    let _ = fs::write(root.join(".fondasi/css.hash"), css_fingerprint(root));
}

/// Dev serves PLAIN asset names (`assets::path` falls back when no manifest).
/// A previous `cargo build --release` (incl. zig cross-compile for deploy)
/// leaves `manifest.json` + `<name>.<hex>.<ext>` copies in web/static; without
/// cleanup the dev server keeps rendering hashed URLs (stale after `just css`).
/// Mirrors `build.rs` dev branch — belt-and-suspenders so a cached build
/// script can never leak release hashes into dev.
fn clean_dev_assets(root: &Path) {
    let dir = root.join("web/static");
    let _ = fs::remove_file(dir.join("manifest.json"));
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            // hashed output = <name>.<hex>.<ext> (2+ dots); plain sources have one.
            if n.matches('.').count() >= 2 {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Rebuild app.css only when its inputs changed (see css_fingerprint).
/// Quiet on no-op so every watcher cycle stays noise-free.
fn cmd_css_if_changed(root: &Path) -> i32 {
    let out_missing = !root.join("web/static/app.css").is_file();
    if !out_missing {
        if let Ok(have) = fs::read_to_string(root.join(".fondasi/css.hash")) {
            if have.trim() == css_fingerprint(root) {
                return 0;
            }
        }
    }
    cmd_css(root)
}

/// Bundle entries for `just js`, relative to web/assets and web/static:
/// app.js (always) plus every .ts/.tsx file in web/assets/ (each becomes
/// web/static/<stem>.js). Sorted for a stable build order. A .ts entry
/// whose stem collides with an earlier outfile (e.g. app.ts vs app.js)
/// is skipped — don't name entries that way.
fn js_entries(assets_dir: &Path) -> Vec<(String, String)> {
    let mut out = vec![("app.js".to_string(), "app.js".to_string())];
    if let Ok(rd) = fs::read_dir(assets_dir) {
        let mut extra: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
                (is_file && (n.ends_with(".ts") || n.ends_with(".tsx"))).then_some(n)
            })
            .collect();
        extra.sort();
        for n in extra {
            let stem = n.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| n.clone());
            let outfile = format!("{stem}.js");
            if !out.iter().any(|(_, o)| o == &outfile) {
                out.push((n, outfile));
            }
        }
    }
    out
}

fn cmd_js(root: &Path) -> i32 {
    let es = match ensure_esbuild(root) {
        Ok(e) => e,
        Err(e) => {
            println!("{e}");
            return 1;
        }
    };
    let need_npm_hint = !root.join("web/assets/node_modules").is_dir();
    let mut built: Vec<String> = Vec::new();
    for (src, out) in js_entries(&root.join("web/assets")) {
        // Bundle ESM (relative vendor imports resolve; bare npm imports
        // resolve via web/assets/node_modules after `npm install` there).
        // Falls back to a plain copy when bundling fails so a bundler edge
        // never blocks dev (mirrors Go bundleJS).
        let st = Command::new(&es)
            .args([
                format!("web/assets/{src}"),
                "--bundle".to_string(),
                "--minify".to_string(),
                "--platform=browser".to_string(),
                "--target=es2017".to_string(),
                format!("--outfile=web/static/{out}"),
            ])
            .current_dir(root)
            .status();
        match st {
            Ok(s) if s.success() => built.push(out),
            _ => {
                if need_npm_hint {
                    println!("js: bundling web/assets/{src} failed and web/assets/node_modules is missing — if it imports npm packages, run `npm install` in web/assets first (see web/assets/package.json)");
                }
                if src == "app.js" {
                    println!("esbuild fallback to copy");
                    if fs::copy(root.join("web/assets/app.js"), root.join("web/static/app.js"))
                        .is_err()
                    {
                        println!("js: copy fallback failed");
                        return 1;
                    }
                    built.push(out);
                } else {
                    println!("js: web/assets/{src} skipped (esbuild failed)");
                }
            }
        }
    }
    // theme.js stays a separate sync file (pre-paint, never bundled).
    if fs::copy(root.join("web/assets/theme.js"), root.join("web/static/theme.js")).is_err() {
        println!("js: theme.js copy failed");
        return 1;
    }
    built.push("theme.js".to_string());
    clean_dev_assets(root);
    println!("js: rebuilt {}", built.join(", "));
    0
}

fn cmd_background(root: &Path, port: &str) -> i32 {
    if let Some(l) = read_lock(root) {
        if alive(l.pid) {
            println!("Server already running at {} (pid {})", l.url, l.pid);
            println!("Run `just dev-stop` to stop it first.");
            return 0;
        }
    }
    let _ = fs::remove_file(lock_path(root));
    if port_busy(port) {
        println!("Port {port} is already in use (MANUAL human server / other process).");
        println!("Do not run both — use the running one, or stop it first.");
        return 1;
    }
    if let Err(e) = fs::create_dir_all(run_dir(root)) {
        println!("mkdir .fondasi: {e}");
        return 1;
    }
    clean_dev_assets(root);
    if let Err(e) = ensure_watch() {
        println!("{e}");
        return 1;
    }
    let log = match fs::File::create(log_path(root)) {
        Ok(f) => f,
        Err(e) => {
            println!("open log: {e}");
            return 1;
        }
    };
    let log_err = match log.try_clone() {
        Ok(f) => f,
        Err(e) => {
            println!("open log: {e}");
            return 1;
        }
    };
    // Detached: stdio redirected + handle dropped without waiting —
    // the child is reparented (Unix) / keeps running (Windows).
    // (Default kill_on_drop(false): dropping Child never kills it.)
    let mut cmd = Command::new("cargo");
    cmd.args(["watch", "-q", "-x", "run -p fondasi-dev -- css-if-changed", "-x", "run"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);
    for (k, v) in server_env(port, true) {
        cmd.env(k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            println!("start: {e}");
            return 1;
        }
    };
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(90);
    let base_url = format!("http://localhost:{port}");
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                println!("Server exited (code {st}). Logs:");
                for ln in last_lines(&log_path(root), 20) {
                    println!("{ln}");
                }
                return 1;
            }
            Ok(None) => {}
            Err(e) => {
                println!("wait: {e}");
                return 1;
            }
        }
        if has_ready_line(root) && port_busy(port) {
            write_lock(root, pid, port, &base_url);
            println!("Server ready at {base_url} (pid {pid})");
            println!("Logs:  just dev-logs");
            println!("Stop:  just dev-stop");
            return 0;
        }
        if Instant::now() > deadline {
            println!("Server not ready within 90s. Logs:");
            for ln in last_lines(&log_path(root), 20) {
                println!("{ln}");
            }
            // Don't orphan the watcher: nothing will ever become ready,
            // and a flapping server (e.g. port conflict) would otherwise
            // accumulate as a zombie competing for the port.
            let _ = child.kill();
            let _ = fs::remove_file(lock_path(root));
            return 1;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Foreground human server. Refuses when the agent server (or port) is taken.
fn cmd_run(root: &Path, port: &str) -> i32 {
    if cmd_guard(root, port) != 0 {
        return 1;
    }
    clean_dev_assets(root);
    if let Err(e) = ensure_watch() {
        println!("{e}");
        return 1;
    }
    let mut cmd = Command::new("cargo");
    cmd.args(["watch", "-q", "-x", "run -p fondasi-dev -- css-if-changed", "-x", "run"]).current_dir(root);
    for (k, v) in server_env(port, false) {
        cmd.env(k, v);
    }
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            println!("run: {e}");
            1
        }
    }
}

fn cmd_guard(root: &Path, port: &str) -> i32 {
    if let Some(l) = read_lock(root) {
        if alive(l.pid) {
            println!("Agent dev server is already running at {} (pid {}).", l.url, l.pid);
            println!("Use that one, or stop it first: just dev-stop.");
            return 1;
        }
    }
    if port_busy(port) {
        println!("Port {port} is already in use (another server?).");
        println!("Stop it first, or use the running one.");
        return 1;
    }
    0
}

fn cmd_status(root: &Path) -> i32 {
    let Some(l) = read_lock(root) else {
        println!("No dev server running.");
        return 0;
    };
    if !alive(l.pid) && !port_busy(&l.port) {
        println!("Dev server is not running (stale lock removed).");
        let _ = fs::remove_file(lock_path(root));
        return 0;
    }
    if alive(l.pid) {
        println!("Running: {} (pid {}, started {})", l.url, l.pid, l.started_at);
    } else {
        // Windows: PID not verifiable — port responds.
        println!("Running: {} (port responds, pid {} not verifiable on this OS)", l.url, l.pid);
    }
    for ln in last_lines(&log_path(root), 3) {
        println!("  {ln}");
    }
    0
}

fn cmd_stop(root: &Path) -> i32 {
    let Some(l) = read_lock(root) else {
        println!("No dev server running.");
        return 0;
    };
    terminate(l.pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if read_lock(root).is_none() {
            break;
        }
        if !alive(l.pid) && !port_busy(&l.port) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    force_kill(l.pid);
    std::thread::sleep(Duration::from_millis(300));
    // The lock holds the *watcher* pid (cargo-watch). Its server child can
    // survive as an orphan and keep the port bound — then the lock is gone
    // while the port stays busy and the next background start refuses.
    // Reap the port owner so stop really frees the port.
    if port_busy(&l.port) {
        kill_port_owner(&l.port);
        std::thread::sleep(Duration::from_millis(300));
    }
    let _ = fs::remove_file(lock_path(root));
    if port_busy(&l.port) {
        println!("Agent STOPPED, but the port is still used by someone else (manual server?).");
    } else {
        println!("Dev server stopped.");
    }
    0
}

#[cfg(not(windows))]
fn terminate(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn terminate(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn force_kill(pid: u32) {
    let _ = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn force_kill(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// PIDs currently listening on `port`. Unix: `lsof -ti`. Windows:
/// parse `netstat -ano` LISTENING lines. Never includes our own pid.
fn port_owner_pids(port: &str) -> Vec<u32> {
    let me = std::process::id();
    #[cfg(not(windows))]
    {
        // -sTCP:LISTEN is critical: without it lsof also returns browser
        // client sockets on this port, and we would kill the user's browser.
        let Ok(out) = Command::new("lsof")
            .args(["-ti", &format!(":{port}"), "-sTCP:LISTEN"])
            .output()
        else {
            return vec![];
        };
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|s| s.parse::<u32>().ok())
            .filter(|pid| *pid != me)
            .collect()
    }
    #[cfg(windows)]
    {
        let Ok(out) = Command::new("cmd")
            .args(["/C", &format!("netstat -ano | findstr :{port}")])
            .output()
        else {
            return vec![];
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                // TCP 0.0.0.0:8081 ... LISTENING 1234
                if parts.len() >= 4
                    && parts[0] == "TCP"
                    && parts[1].ends_with(&format!(":{port}"))
                    && parts[parts.len() - 2] == "LISTENING"
                {
                    parts[parts.len() - 1].parse::<u32>().ok()
                } else {
                    None
                }
            })
            .filter(|pid| *pid != me)
            .collect()
    }
}

/// SIGKILL whoever still listens on `port` (orphaned server child).
fn kill_port_owner(port: &str) {
    for pid in port_owner_pids(port) {
        force_kill(pid);
    }
}

fn cmd_logs(root: &Path) -> i32 {
    if env::var("LOGS_FOLLOW").as_deref() == Ok("1") {
        let Ok(mut f) = fs::File::open(log_path(root)) else {
            println!("No log file found. Is the server running?");
            return 0;
        };
        let mut buf = [0u8; 8192];
        loop {
            match f.read(&mut buf) {
                Ok(0) => std::thread::sleep(Duration::from_millis(500)),
                Ok(n) => {
                    let _ = io::stdout().write_all(&buf[..n]);
                }
                Err(_) => break,
            }
        }
        return 0;
    }
    let lines = last_lines(&log_path(root), 50);
    if lines.is_empty() {
        println!("No log file found. Is the server running?");
        return 0;
    }
    for ln in lines {
        println!("{ln}");
    }
    0
}

fn header<'a>(r: &'a HttpResp, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn cmd_smoke(root: &Path, port: &str) -> i32 {
    if !managed_up(root, port) {
        println!("Server is not running. Run: just dev-bg");
        return 1;
    }
    let mut jar: Vec<(String, String)> = Vec::new();
    let mut do_req = |method: &str, path: &str, form: &str| -> (u16, String, String) {
        let resp = if method == "POST" {
            http_post_form(port, path, form, &jar)
        } else {
            http_get(port, path, &jar)
        };
        let Some(r) = resp else {
            return (0, String::new(), String::new());
        };
        for (k, v) in &r.headers {
            if k == "set-cookie" {
                if let Some(pair) = v.split(';').next() {
                    if let Some((n, val)) = pair.split_once('=') {
                        jar.push((n.trim().to_string(), val.trim().to_string()));
                    }
                }
            }
        }
        (r.status, header(&r, "location").unwrap_or("").to_string(), r.body)
    };
    let (s, _, _) = do_req("GET", "/", "");
    println!("1. anon home: {s}");
    let (s, loc, _) = do_req("POST", "/register", "email=agent@test.id&password=password123");
    println!("2. register: {s} {loc}");
    let (s, _, body) = do_req("GET", "/", "");
    println!("3. nav login ({s}): email tampil {}x", body.matches("agent@test.id").count());
    let (s, loc, _) = do_req("GET", "/login", "");
    println!("4. /login while authed: {s} {loc}");
    let (s, _, _) = do_req("GET", "/todos", "");
    println!("5. todos: {s}");
    0
}

fn cmd_reset(root: &Path, port: &str) -> i32 {
    let _ = cmd_stop(root);
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let _ = fs::remove_file(root.join(format!("data/app.db{suffix}")));
    }
    println!("database wiped (migrations re-run on boot)");
    cmd_background(root, port)
}

fn print_usage() {
    eprintln!("usage: fondasi-dev {{run|background|status|stop|logs|restart|smoke|guard|css|css-if-changed|js|reset}}");
}

fn main() {
    let root = root_dir();
    load_dotenv(&root);
    let port = env_or("PORT", "8081");
    let mut args = env::args().skip(1);
    let Some(cmd) = args.next() else {
        print_usage();
        std::process::exit(1);
    };
    let code = match cmd.as_str() {
        "run" => cmd_run(&root, &port),
        "background" => cmd_background(&root, &port),
        "status" => cmd_status(&root),
        "stop" => cmd_stop(&root),
        "logs" => cmd_logs(&root),
        "restart" => {
            let c = cmd_stop(&root);
            if c == 0 {
                cmd_background(&root, &port)
            } else {
                c
            }
        }
        "smoke" => cmd_smoke(&root, &port),
        "guard" => cmd_guard(&root, &port),
        "css" => cmd_css(&root),
        "css-if-changed" => cmd_css_if_changed(&root),
        "js" => cmd_js(&root),
        "reset" => cmd_reset(&root, &port),
        _ => {
            print_usage();
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_parsing() {
        let dir = std::env::temp_dir().join(format!("fondasi-dev-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(".env"),
            "# comment\nPORT=9090\nQUOTED=\"a b\"\nSINGLE='c d'\nexport EXP=yes\nEMPTY=\nBADLINE\n",
        )
        .unwrap();
        env::remove_var("FDEV_PORT_X");
        env::remove_var("FDEV_QUOTED_X");
        // Parse via a scratch map instead of the process env.
        let text = fs::read_to_string(dir.join(".env")).unwrap();
        let mut map = std::collections::HashMap::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            if let Some((k, v)) = line.split_once('=') {
                if !k.trim().is_empty() {
                    let mut val = v.trim();
                    if val.len() >= 2
                        && ((val.starts_with('"') && val.ends_with('"'))
                            || (val.starts_with('\'') && val.ends_with('\'')))
                    {
                        val = &val[1..val.len() - 1];
                    }
                    map.insert(k.trim().to_string(), val.to_string());
                }
            }
        }
        assert_eq!(map.get("PORT").map(|s| s.as_str()), Some("9090"));
        assert_eq!(map.get("QUOTED").map(|s| s.as_str()), Some("a b"));
        assert_eq!(map.get("SINGLE").map(|s| s.as_str()), Some("c d"));
        assert_eq!(map.get("EXP").map(|s| s.as_str()), Some("yes"));
        assert_eq!(map.get("EMPTY").map(|s| s.as_str()), Some(""));
        assert!(!map.contains_key("BADLINE"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn response_parsing() {
        let raw = b"HTTP/1.1 302 Found\r\nLocation: /login\r\nSet-Cookie: fondasi_session=abc; Path=/; HttpOnly\r\nContent-Length: 5\r\n\r\nhello";
        let r = parse_response(raw).unwrap();
        assert_eq!(r.status, 302);
        assert_eq!(header(&r, "location"), Some("/login"));
        assert_eq!(r.body, "hello");
        assert!(parse_response(b"garbage").is_none());
    }

    #[test]
    fn esbuild_tarball_url() {
        assert_eq!(
            super::esbuild_tarball("darwin-arm64"),
            format!(
                "https://registry.npmjs.org/@esbuild/darwin-arm64/-/darwin-arm64-{}.tgz",
                super::ESBUILD_VERSION
            )
        );
        // current platform must have a package (or the function errors loudly)
        assert!(super::esbuild_pkg().is_ok());
    }

    #[test]
    fn last_lines_tail() {
        let dir = std::env::temp_dir().join(format!("fondasi-dev-tail-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("l.log");
        fs::write(&p, "a\nb\nc\nd\n").unwrap();
        assert_eq!(last_lines(&p, 2), vec!["c".to_string(), "d".to_string()]);
        assert!(last_lines(&dir.join("missing"), 2).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn js_entries_convention() {
        // app.js always first; every root .ts/.tsx becomes <stem>.js;
        // stem collisions and non-entry files are skipped; missing dir
        // still yields just app.js.
        let dir = std::env::temp_dir().join(format!("fondasi-dev-js-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::js_entries(&dir), vec![("app.js".to_string(), "app.js".to_string())]);
        for n in ["editor.ts", "admin.tsx", "app.ts", "note.txt", "theme.js"] {
            fs::write(dir.join(n), "x").unwrap();
        }
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/nested.ts"), "x").unwrap();
        let got = super::js_entries(&dir);
        assert_eq!(
            got,
            vec![
                ("app.js".to_string(), "app.js".to_string()),
                ("admin.tsx".to_string(), "admin.js".to_string()),
                ("editor.ts".to_string(), "editor.js".to_string()),
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn css_fingerprint_tracks_inputs() {
        // Same inputs -> same fingerprint (memo hit path); any template
        // or input.css change flips it; missing dirs never panic.
        let dir = std::env::temp_dir().join(format!("fondasi-dev-css-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("web/assets");
        let templates = dir.join("web/templates");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&templates).unwrap();
        fs::write(assets.join("input.css"), "@import \"tailwindcss\";").unwrap();
        fs::write(templates.join("a.html"), "<div class=\"flex\"></div>").unwrap();
        let base = super::css_fingerprint(&dir);
        assert_eq!(super::css_fingerprint(&dir), base);
        fs::write(templates.join("a.html"), "<div class=\"grid\"></div>").unwrap();
        assert_ne!(super::css_fingerprint(&dir), base);
        let base2 = super::css_fingerprint(&dir);
        fs::write(templates.join("b.html"), "x").unwrap();
        assert_ne!(super::css_fingerprint(&dir), base2);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(super::css_fingerprint(&dir), super::css_fingerprint(&dir));
    }

    #[test]
    fn dev_assets_cleanup_removes_hash_and_manifest() {
        // Stale release outputs (manifest + <name>.<hex>.<ext>) must go;
        // plain build outputs stay.
        let dir = std::env::temp_dir().join(format!("fondasi-dev-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let static_dir = dir.join("web/static");
        fs::create_dir_all(&static_dir).unwrap();
        for n in ["app.css", "app.js", "theme.js", "favicon.svg"] {
            fs::write(static_dir.join(n), "plain").unwrap();
        }
        for n in ["app.3ef9d4c44e4df052.css", "app.19922ca675701943.js", "manifest.json"] {
            fs::write(static_dir.join(n), "stale").unwrap();
        }
        super::clean_dev_assets(&dir);
        assert!(!static_dir.join("manifest.json").is_file());
        assert!(!static_dir.join("app.3ef9d4c44e4df052.css").is_file());
        assert!(!static_dir.join("app.19922ca675701943.js").is_file());
        for n in ["app.css", "app.js", "theme.js", "favicon.svg"] {
            assert!(static_dir.join(n).is_file());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
