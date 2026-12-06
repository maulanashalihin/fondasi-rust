//! Scaffold a fresh app from the fondasi-rust starter:
//!
//! ```sh
//! cargo install --git https://github.com/maulanashalihin/fondasi-rust fondasi-new
//! fondasi-new my-app
//! fondasi-new my-app --name my-app
//! ```
//!
//! Needs git in PATH. Works on Mac/Linux/Windows (pure std, no deps).

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const TEMPLATE_REPO: &str = "https://github.com/maulanashalihin/fondasi-rust.git";
const TEMPLATE_CRATE: &str = "fondasi-rust";

/// Advanced: point at a mirror with `FONDASI_NEW_REPO`
/// (e.g. a local path for testing). Defaults to the GitHub template.
fn template_repo() -> String {
    env::var("FONDASI_NEW_REPO").unwrap_or_else(|_| TEMPLATE_REPO.to_string())
}

fn fail(msg: &str) -> ! {
    eprintln!("fondasi-new: {msg}");
    std::process::exit(1);
}

fn run(dir: &Path, prog: &str, args: &[&str]) -> bool {
    match Command::new(prog).args(args).current_dir(dir).status() {
        Ok(s) => s.success(),
        Err(e) => {
            eprintln!("fondasi-new: could not run {prog}: {e}");
            false
        }
    }
}

/// Directory name: lowercase, spaces/underscores become dashes,
/// only `a-z 0-9 - . _`. Mirrors `scripts/new` in fondasi Go.
fn sanitize_dir(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase().replace([' ', '_'], "-");
    if s.is_empty() || s == "." || s == ".." || s.contains(['/', '\\']) {
        return None;
    }
    s.retain(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_');
    if s.is_empty() {
        return None;
    }
    Some(s)
}

/// Crate name for Cargo.toml: lowercase, only `a-z 0-9 - _`.
fn sanitize_crate(raw: &str) -> Option<String> {
    let s = raw.trim().to_lowercase().replace(' ', "-");
    if s.is_empty() || s.contains(['/', '\\', '.', ':', ' ']) {
        return None;
    }
    if !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    Some(s)
}

fn prompt_line(prompt: &str) -> Option<String> {
    print!("{prompt} ");
    if io::stdout().flush().is_err() {
        return None;
    }
    let stdin = io::stdin();
    stdin.lock().lines().next()?.ok().map(|l| l.trim().to_string())
}

fn dir_is_empty(dir: &Path) -> bool {
    match fs::read_dir(dir) {
        Ok(mut it) => it.next().is_none(),
        Err(_) => true, // does not exist yet: fine
    }
}

fn interactive_input(def_crate: &str) -> Option<(String, String)> {
    println!("Create a new fondasi-rust app. Press Ctrl+C to cancel.");
    let mut name = String::new();
    for _ in 0..3 {
        let raw = prompt_line("Project directory (e.g. my-app):")?;
        match sanitize_dir(&raw) {
            Some(d) => {
                let p = PathBuf::from(&d);
                if p.is_dir() && !dir_is_empty(&p) {
                    println!("directory {d:?} already exists and is not empty — choose another name.");
                    continue;
                }
                name = d;
                break;
            }
            None => println!("Use lowercase letters, digits, dashes, dots, underscores."),
        }
    }
    if name.is_empty() {
        return None;
    }
    if !def_crate.is_empty() {
        return Some((name.clone(), def_crate.to_string()));
    }
    let def = name.clone();
    let answer = prompt_line(&format!("Crate name [{def}]:"))?;
    if answer.is_empty() {
        return Some((name.clone(), def));
    }
    match sanitize_crate(&answer) {
        Some(c) => Some((name, c)),
        None => {
            println!("invalid crate name: use lowercase letters, digits, dashes, underscores.");
            None
        }
    }
}

fn rewrite_file(path: &Path, from: &str, to: &str) {
    let Ok(bytes) = fs::read(path) else { return };
    let Ok(text) = String::from_utf8(bytes) else { return };
    if !text.contains(from) {
        return;
    }
    let _ = fs::write(path, text.replace(from, to));
}

/// Replace the template crate name in build-relevant files; shrink the
/// `[workspace]` block to the dev manager (the installer itself is
/// one-time and never ships in scaffolded apps).
/// Prompts/README keep template defaults (deploy fills them in later).
fn rename_crate(root: &Path, new_name: &str) {
    for rel in ["Cargo.toml", "justfile", "Dockerfile"] {
        rewrite_file(&root.join(rel), TEMPLATE_CRATE, new_name);
    }
    let manifest = root.join("Cargo.toml");
    if let Ok(bytes) = fs::read(&manifest) {
        if let Ok(mut text) = String::from_utf8(bytes) {
            // drop only the installer member; keep the rest (e.g. tools/backup)
            // regardless of member order or count (exact whole-line match
            // silently stopped working once tools/backup joined members).
            text = text.replace("\"tools/new\", ", "");
            let _ = fs::write(&manifest, text);
        }
    }
}

fn remove_if_exists(path: &Path) {
    if path.is_symlink() || path.is_file() {
        let _ = fs::remove_file(path);
    } else if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

fn strip_template_outputs(root: &Path) {
    for rel in [
        ".git",
        ".fondasi",
        "data",
        "backups",
        "target",
        "tools/new", // the installer is one-time, not part of scaffolded apps
        ".tools",
        "Cargo.lock",
        "lcov.info",
        "web/static/manifest.json",
    ] {
        remove_if_exists(&root.join(rel));
    }
    // Hashed static assets: <name>.<hex>.<ext> (sources have a single dot).
    let static_dir = root.join("web/static");
    if let Ok(entries) = fs::read_dir(&static_dir) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.matches('.').count() >= 2 {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn print_usage() {
    eprintln!("usage: fondasi-new [name] [--name <crate-name>] [--version]");
}

fn main() {
    let mut name = String::new();
    let mut krate = String::new();
    let mut args = env::args().skip(1);
    let mut ask_start = false;
    while let Some(a) = args.next() {
        if a == "--name" {
            match args.next() {
                Some(v) => krate = v,
                None => {
                    print_usage();
                    fail("flag --name needs a value");
                }
            }
        } else if a == "--version" || a == "-V" {
            println!("fondasi-new {}", env!("CARGO_PKG_VERSION"));
            return;
        } else if a.starts_with("--") {
            print_usage();
            fail(&format!("unknown flag {a:?}"));
        } else if name.is_empty() {
            name = a;
        } else {
            print_usage();
            fail(&format!("unexpected argument {a:?}"));
        }
    }

    if name.is_empty() {
        match interactive_input(&krate) {
            Some((n, c)) => {
                name = n;
                krate = c;
                ask_start = true;
            }
            None => {
                print_usage();
                fail("need a project directory");
            }
        }
    }
    let Some(dir) = sanitize_dir(&name) else {
        fail("name must be a plain directory name (a-z, 0-9, -, ., _)");
    };
    if krate.is_empty() {
        krate = dir.clone();
    }
    let Some(krate) = sanitize_crate(&krate) else {
        fail("crate name must be lowercase alphanumeric plus - or _");
    };

    if Command::new("git").arg("--version").output().is_err() {
        fail("git not found in PATH — install git first (https://git-scm.com/downloads)");
    }
    let root = PathBuf::from(&dir);
    if root.is_dir() && !dir_is_empty(&root) {
        fail(&format!("directory {dir:?} already exists and is not empty"));
    }

    println!("cloning template...");
    let repo = template_repo();
    if !run(Path::new("."), "git", &["clone", "--depth", "1", &repo, &dir]) {
        fail("git clone failed");
    }
    strip_template_outputs(&root);

    println!("renaming crate to {krate}...");
    rename_crate(&root, &krate);

    let readme = format!(
        "# {dir}\n\nBuilt with [fondasi-rust](https://github.com/maulanashalihin/fondasi-rust).\n\n```sh\ncp .env.example .env\njust dev\n```\n\nSee `prompts/` in a fondasi-rust checkout for AI-assisted deploy prompts.\n"
    );
    if fs::write(root.join("README.md"), readme).is_err() {
        fail("could not write README.md");
    }

    // .env never ships from the template (.gitignore) but the app needs
    // one to boot with defaults — create it so there is one less step.
    let env_path = root.join(".env");
    if !env_path.exists() {
        if let Ok(example) = fs::read(root.join(".env.example")) {
            if fs::write(&env_path, example).is_ok() {
                println!("created .env from .env.example (edit it for real credentials)");
            }
        }
    }

    println!("initialising git...");
    if !run(&root, "git", &["init", "-q"]) {
        fail("git init failed");
    }
    if !run(&root, "git", &["add", "-A"]) {
        fail("git add failed");
    }
    if !run(&root, "git", &["commit", "-qm", "init from fondasi-rust"]) {
        println!("note: could not create the initial commit (missing git identity?).");
        println!("run this inside {dir}:");
        println!("  git config user.email \"you@example.com\" && git config user.name \"Your Name\" && git commit -m \"init from fondasi-rust\"");
    }

    println!("\nDone. Your app is in ./{dir} (crate {krate}).");
    println!("Docs live in AGENTS.md (for your AI agent). Happy building.");

    // Offer to boot straight into the dev server, but ONLY in an
    // interactive session. Scripted runs (args given) must not block.
    if ask_start {
        match prompt_line("Start the dev server now? [Y/n]:") {
            Some(a)
                if a.is_empty() || a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes") =>
            {
                if Command::new("just").arg("--version").output().is_err() {
                    println!("`just` not found — start it manually instead:");
                    println!("  cd {dir} && just dev   # then open http://localhost:8081");
                    println!("  (install just: https://github.com/casey/just)");
                    return;
                }
                println!("starting dev server (Ctrl+C to stop)...");
                let _ = Command::new("just")
                    .arg("dev")
                    .current_dir(&root)
                    .status();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        assert_eq!(sanitize_dir("my-app"), Some("my-app".into()));
        assert_eq!(sanitize_dir("My App"), Some("my-app".into()));
        assert_eq!(sanitize_dir("my_app"), Some("my-app".into()));
        assert_eq!(sanitize_dir("a/b"), None);
        assert_eq!(sanitize_dir(".."), None);
        assert_eq!(sanitize_dir(""), None);
    }

    #[test]
    fn crate_names() {
        assert_eq!(sanitize_crate("my-app"), Some("my-app".into()));
        assert_eq!(sanitize_crate("my_app"), Some("my_app".into()));
        assert_eq!(sanitize_crate("My App"), Some("my-app".into()));
        assert_eq!(sanitize_crate("a/b"), None);
        assert_eq!(sanitize_crate("a.b"), None);
        assert_eq!(sanitize_crate(""), None);
    }

    #[test]
    fn rename_rewrites_build_files() {
        let dir = std::env::temp_dir().join(format!("fondasi-new-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Cargo.toml"), "name = \"fondasi-rust\"\n").unwrap();
        fs::write(dir.join("justfile"), "./target/debug/fondasi-rust\n").unwrap();
        fs::write(dir.join("keep.txt"), "fondasi-rust stays\n").unwrap();
        rename_crate(&dir, "my-app");
        assert!(fs::read_to_string(dir.join("Cargo.toml")).unwrap().contains("my-app"));
        assert!(fs::read_to_string(dir.join("justfile")).unwrap().contains("my-app"));
        assert!(fs::read_to_string(dir.join("keep.txt")).unwrap().contains("fondasi-rust"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_drops_installer_member() {
        let dir = std::env::temp_dir().join(format!("fondasi-new-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"fondasi-rust\"\n\n[workspace]\nmembers = [\"tools/new\", \"tools/dev\"]\n",
        )
        .unwrap();
        rename_crate(&dir, "my-app");
        let out = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(out.contains("name = \"my-app\""));
        assert!(out.contains("members = [\"tools/dev\"]"));
        assert!(!out.contains("tools/new"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_drops_installer_member_with_three_members() {
        // regression: exact whole-line match silently broke when
        // tools/backup joined members (Batch C) — scaffold kept a
        // stripped member and failed to load the manifest.
        let dir = std::env::temp_dir().join(format!("fondasi-new-ws3-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"fondasi-rust\"\n\n[workspace]\nmembers = [\"tools/new\", \"tools/dev\", \"tools/backup\"]\n",
        )
        .unwrap();
        rename_crate(&dir, "my-app");
        let out = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(out.contains("members = [\"tools/dev\", \"tools/backup\"]"));
        assert!(!out.contains("tools/new"));
        let _ = fs::remove_dir_all(&dir);
    }
}
