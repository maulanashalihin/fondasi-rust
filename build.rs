//! Build script: hash static/* -> hashed copies + manifest.json.
//! Mirrors fondasi `scripts/dev assets`: plain names in source control,
//! hashed names + manifest at build time. Templates call
//! `crate::assets::path()` so HTML automatically uses hashed URLs.
use std::collections::HashMap;

/// Mirrors fondasi `scripts/dev assets`: PLAIN names in dev, hashed +
/// manifest ONLY for production builds (cargo build --release).
/// Dev uses plain names for easy reading/debugging, no stale hashes.
fn main() {
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let dir = format!("{root}/web/static");
    let manifest_path = format!("{dir}/manifest.json");
    // PROFILE switch (release <-> dev) must re-run this script, otherwise a
    // release manifest + hashed copies survive into dev (stale hashed HTML)
    // because cargo caches build-script output keyed by rerun-if-changed.
    println!("cargo:rerun-if-env-changed=PROFILE");
    // Track the manifest itself: dev and release keep separate script
    // fingerprints, so without this neither notices when the other profile
    // creates/deletes it (release manifest leaking into dev, or dev cleanup
    // leaving release without hashes). Any create/delete flips the owning
    // profile dirty and it re-runs (cleanup is idempotent — no loop).
    println!("cargo:rerun-if-changed={dir}/manifest.json");
    println!("cargo:rerun-if-changed={dir}/app.css");
    println!("cargo:rerun-if-changed={dir}/app.js");
    println!("cargo:rerun-if-changed={dir}/theme.js");
    println!("cargo:rerun-if-changed={root}/web/assets/favicon.svg");
    println!("cargo:rerun-if-changed=web/assets/app.js");
    println!("cargo:rerun-if-changed=web/assets/theme.js");
    println!("cargo:rerun-if-changed=web/templates");

    // favicon.svg source of truth lives in web/assets/ (web/static holds
    // only build outputs); refresh the plain copy when it changed so dev
    // serving and release hashing never read a stale file. Conditional:
    // an unconditional copy bumps mtime on every script re-run and
    // cargo-watch would restart the server in a loop.
    {
        let src_path = format!("{root}/web/assets/favicon.svg");
        let dst_path = format!("{dir}/favicon.svg");
        let fresh = std::fs::read(&src_path).unwrap_or_default();
        let same = std::fs::read(&dst_path).map(|old| old == fresh).unwrap_or(false);
        if !same {
            let _ = std::fs::write(&dst_path, fresh);
        }
    }

    if profile != "release" {
        // dev: make sure no hashed leftovers remain from a previous release build
        let _ = std::fs::remove_file(&manifest_path);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                // hashed file = <name>.<hex>.<ext>; sources have a single dot
                if n.matches('.').count() >= 2 && n != "manifest.json" {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        return;
    }

    // Release: hash every plain asset the server may serve by hashed URL:
    // all *.js / *.css / *.svg in web/static (theme.js included — it is
    // never *bundled* but still gets a hashed URL via the manifest).
    // manifest.json and already-hashed outputs (<name>.<hex>.<ext>) are
    // skipped so a rebuild never hashes its own outputs. New `just js`
    // entries (e.g. editor.ts -> editor.js) are picked up with no code
    // change.
    let mut names: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == "manifest.json" {
                continue;
            }
            let Some((stem, ext)) = n.rsplit_once('.') else { continue };
            if !matches!(ext, "js" | "css" | "svg") {
                continue;
            }
            if stem.contains('.') {
                continue; // already-hashed output from a previous build
            }
            names.push(n);
        }
    }
    names.sort();

    let mut manifest = HashMap::new();
    for name in names {
        let src = format!("{dir}/{name}");
        let Ok(bytes) = std::fs::read(&src) else { continue };
        let mut h = sha2::Sha256::new();
        use sha2::Digest;
        h.update(&bytes);
        let hex = format!("{:x}", h.finalize());
        let short = &hex[..16];
        let (stem, ext) = name.rsplit_once('.').unwrap();
        let hashed = format!("{stem}.{short}.{ext}");
        std::fs::write(format!("{dir}/{hashed}"), &bytes).unwrap();
        manifest.insert(name.to_string(), hashed);
        println!("cargo:rerun-if-changed={src}");
    }
    let mut entries: Vec<_> = manifest.iter().collect();
    entries.sort();
    let json = format!(
        "{{\n{}\n}}",
        entries
            .iter()
            .map(|(k, v)| format!("  \"{k}\": \"{v}\""))
            .collect::<Vec<_>>()
            .join(",\n")
    );
    std::fs::write(&manifest_path, json).unwrap();
}
