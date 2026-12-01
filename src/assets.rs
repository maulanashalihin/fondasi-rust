//! Static assets: content-hashed URLs for production (mirrors fondasi).
//! Without manifest.json (dev) plain names are used.
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

static MANIFEST: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();

fn map() -> &'static RwLock<HashMap<String, String>> {
    MANIFEST.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Load manifest.json from the static dir. Missing = dev mode.
pub fn load(dir: &str) {
    let Ok(b) = std::fs::read(format!("{dir}/manifest.json")) else { return };
    if let Ok(m) = serde_json::from_slice::<HashMap<String, String>>(&b) {
        *map().write().unwrap() = m;
    }
}

/// Public URL: "/static/app.<hash>.css" when present in the manifest.
/// Used once build.rs generates the manifest (phase 9).
#[allow(dead_code)]
pub fn path(name: &str) -> String {
    match map().read().unwrap().get(name) {
        Some(h) => format!("/static/{h}"),
        None => format!("/static/{name}"),
    }
}

/// On-disk file name (for serving): hashed or plain.
pub fn file(name: &str) -> String {
    map().read().unwrap().get(name).cloned().unwrap_or_else(|| name.to_string())
}

/// Immutable marks hashed output files (safe to cache for 1 year).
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
    fn plain_and_hashed() {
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
    fn load_missing_and_corrupt() {
        *map().write().unwrap() = HashMap::new();
        load("/tmp/fr-missing");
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
