//! Build script: hash static/* -> hashed copies + manifest.json.
//! Mirror fondasi `scripts/dev assets`: plain names in source control,
//! hashed names + manifest at build time. Templates call
//! `crate::assets::path()` so HTML otomatis pakai URL hashed.
use std::collections::HashMap;

/// Mirror fondasi `scripts/dev assets`: NAMA PLAIN di dev, hashed +
/// manifest HANYA untuk production build (cargo build --release).
/// Dev pakai nama polos agar gampang dibaca/debug, tanpa hash basi.
fn main() {
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let dir = format!("{root}/static");
    let manifest_path = format!("{dir}/manifest.json");
    println!("cargo:rerun-if-changed={dir}/app.css");
    println!("cargo:rerun-if-changed={dir}/app.js");
    println!("cargo:rerun-if-changed={dir}/favicon.svg");
    println!("cargo:rerun-if-changed=templates");

    if profile != "release" {
        // dev: pastikan tidak ada sisa hash dari build release sebelumnya
        let _ = std::fs::remove_file(&manifest_path);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                // file hash = <nama>.<hex>.<ext>; sumber cuma satu titik
                if n.matches('.').count() >= 2 && n != "manifest.json" {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        return;
    }

    let mut manifest = HashMap::new();
    for name in ["app.css", "app.js", "favicon.svg"] {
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
