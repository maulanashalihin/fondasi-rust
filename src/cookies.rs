use axum::http::HeaderMap;

/// Ambil cookie dari header Cookie. Cukup untuk kebutuhan kita
/// (satu cookie per nama, tanpa atribut canggih).
pub fn get(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for h in headers.get_all(axum::http::header::COOKIE).iter() {
        for part in h.to_str().unwrap_or("").split(';') {
            let part = part.trim();
            if let Some(v) = part.strip_prefix(&prefix) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Bangun nilai header Set-Cookie. `attrs` misal "Path=/; HttpOnly".
pub fn set_cookie(name: &str, value: &str, attrs: &str) -> String {
    format!("{name}={value}; {attrs}")
}
