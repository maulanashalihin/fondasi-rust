use ntex::http::HeaderMap;

use crate::{auth::token, cookies};

pub const CSRF_COOKIE: &str = "fondasi_csrf";

/// This request's CSRF token (populated by the csrf filter/cookies
/// middleware, read by templates via Ctx).
#[derive(Clone)]
pub struct CsrfToken(pub String);

/// Token carried by the request cookie, if any.
pub fn token_from(headers: &HeaderMap) -> Option<String> {
    cookies::get(headers, CSRF_COOKIE)
}

/// Mint a fresh token (used when the request carried no cookie; the
/// cookies middleware then echoes it via Set-Cookie on the way out).
pub fn mint() -> String {
    token::new_token().0
}

/// Set-Cookie value echoing a just-minted token.
pub fn cookie_header_value(token: &str) -> String {
    cookies::set_cookie(CSRF_COOKIE, token, "Path=/; HttpOnly; SameSite=Lax")
}

/// True when the `x-csrf-token` header matches the cookie token.
pub fn header_ok(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == token)
}

/// True when the urlencoded body carries a matching `csrf_token` field.
pub fn body_ok(body: &[u8], token: &str) -> bool {
    let s = String::from_utf8_lossy(body);
    s.split('&').any(|kv| {
        let mut it = kv.splitn(2, '=');
        it.next() == Some("csrf_token") && it.next() == Some(token)
    })
}

pub fn current(req: &ntex::web::HttpRequest) -> String {
    req.extensions()
        .get::<CsrfToken>()
        .map(|t| t.0.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_body_checks() {
        let tok = mint();
        let mut h = HeaderMap::new();
        h.insert(
            ntex::http::header::HeaderName::from_static("x-csrf-token"),
            tok.parse().unwrap(),
        );
        assert!(header_ok(&h, &tok));
        assert!(!header_ok(&h, "wrong"));
        assert!(!header_ok(&HeaderMap::new(), &tok));

        assert!(body_ok(
            format!("email=a%40b.c&csrf_token={tok}").as_bytes(),
            &tok
        ));
        assert!(!body_ok(b"csrf_token=wrong", &tok));
        assert!(!body_ok(b"email=a%40b.c", &tok));
    }

    #[test]
    fn token_from_cookie_header() {
        let mut h = HeaderMap::new();
        h.insert(
            ntex::http::header::COOKIE,
            "other=1; fondasi_csrf=abc123; x=y".parse().unwrap(),
        );
        assert_eq!(token_from(&h).as_deref(), Some("abc123"));
        assert_eq!(token_from(&HeaderMap::new()), None);
        assert!(cookie_header_value("t").starts_with("fondasi_csrf=t;"));
    }
}
