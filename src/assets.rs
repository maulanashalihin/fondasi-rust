//! Aset statis: URL dengan hash content untuk production (mirror fondasi).
//! Tanpa manifest.json (dev) pakai nama plain.
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

static MANIFEST: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();

fn map() -> &'static RwLock<HashMap<String, String>> {
    MANIFEST.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Load manifest.json dari static dir. Missing = dev mode.
pub fn load(dir: &str) {
    let Ok(b) = std::fs::read(format!("{dir}/manifest.json")) else { return };
    if let Ok(m) = serde_json::from_slice::<HashMap<String, String>>(&b) {
        *map().write().unwrap() = m;
    }
}

/// URL publik: "/static/app.<hash>.css" bila ada di manifest.
/// Dipakai saat build.rs menghasilkan manifest (phase 9).
#[allow(dead_code)]
pub fn path(name: &str) -> String {
    match map().read().unwrap().get(name) {
        Some(h) => format!("/static/{h}"),
        None => format!("/static/{name}"),
    }
}

/// Nama file di disk (untuk serve file): hash atau plain.
pub fn file(name: &str) -> String {
    map().read().unwrap().get(name).cloned().unwrap_or_else(|| name.to_string())
}

/// Immutable menandai file hasil hash (cache 1 tahun aman).
pub fn hashed(url_path: &str) -> bool {
    let p = url_path.split('?').next().unwrap_or(url_path);
    let Some(dot) = p.rfind('.') else { return false };
    let (stem, ext) = (&p[..dot], &p[dot + 1..]);
    if !matches!(ext, "css" | "js" | "svg" | "png" | "woff" | "woff2" | "ico") {
        return false;
    }
    let Some(dot2) = stem.rfind('.') else { return false };
    let h = &stem[dot2 + 1..];
    h.len() >= 8 && h.chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_dan_hashed() {
        *map().write().unwrap() = HashMap::new();
        assert_eq!(path("app.css"), "/static/app.css");
        assert_eq!(file("app.css"), "app.css");
        assert!(!hashed("/static/app.css"));
        *map().write().unwrap() = [("app.css".to_string(), "app.abc12345.css".to_string())].into();
        assert_eq!(path("app.css"), "/static/app.abc12345.css");
        assert_eq!(file("app.css"), "app.abc12345.css");
        assert!(hashed("/static/app.abc12345.css"));
        assert!(hashed("/static/favicon.84b78f4ab.svg"));
        assert!(!hashed("/static/app.js?v=1"));
        *map().write().unwrap() = HashMap::new();
    }

    #[test]
    fn load_missing_dan_rusak() {
        *map().write().unwrap() = HashMap::new();
        load("/tmp/fr-tidak-ada");
        assert_eq!(path("a.css"), "/static/a.css");
        let dir = std::env::temp_dir().join("fr-manifest");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), "{oops").unwrap();
        load(dir.to_str().unwrap());
        std::fs::write(dir.join("manifest.json"), r#"{"a.css":"a.12345678.css"}"#).unwrap();
        load(dir.to_str().unwrap());
        assert_eq!(path("a.css"), "/static/a.12345678.css");
        *map().write().unwrap() = HashMap::new();
    }
}
