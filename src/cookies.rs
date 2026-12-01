use axum::http::HeaderMap;

/// Read a cookie from the Cookie header. Good enough for our needs
/// (one cookie per name, no fancy attributes).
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

/// Build a Set-Cookie header value. `attrs` e.g. "Path=/; HttpOnly".
pub fn set_cookie(name: &str, value: &str, attrs: &str) -> String {
    format!("{name}={value}; {attrs}")
}
