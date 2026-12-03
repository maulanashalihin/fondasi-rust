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
    println!("cargo:rerun-if-changed={dir}/app.css");
    println!("cargo:rerun-if-changed={dir}/app.js");
    println!("cargo:rerun-if-changed={dir}/theme.js");
    println!("cargo:rerun-if-changed={dir}/favicon.svg");
    println!("cargo:rerun-if-changed=web/assets/app.js");
    println!("cargo:rerun-if-changed=web/assets/theme.js");
    println!("cargo:rerun-if-changed=web/templates");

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

    let mut manifest = HashMap::new();
    for name in ["app.css", "app.js", "theme.js", "favicon.svg"] {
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
