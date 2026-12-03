use axum::{
    extract::Request,
    http::header,
    middleware::Next,
    response::Response,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::cookies;

const FLASH_COOKIE: &str = "fondasi_flash";

/// Single-read flash (mirrors fondasi flash.Load): read from the cookie,
/// placed into extensions, and cleared on the response.
#[derive(Clone, Debug, PartialEq)]
pub struct Flash {
    pub kind: String,
    pub msg: String,
}

pub async fn load_flash(mut req: Request, next: Next) -> Response {
    let cookie = cookies::get(req.headers(), FLASH_COOKIE);
    if let Some(ref v) = cookie {
        if let Ok(raw) = URL_SAFE_NO_PAD.decode(v) {
            if let Some((kind, msg)) = String::from_utf8_lossy(&raw).split_once('|') {
                req.extensions_mut().insert(Flash {
                    kind: kind.to_string(),
                    msg: msg.to_string(),
                });
            }
        }
    }
    let mut resp = next.run(req).await;
    // Clear only when a flash cookie came in: without one there is nothing
    // to consume, and a handler-set flash must survive (it is the response's
    // own Set-Cookie, not a leftover).
    if cookie.is_none() {
        return resp;
    }
    if let Ok(hv) = axum::http::HeaderValue::from_str(&cookies::set_cookie(
        FLASH_COOKIE,
        "",
        "Path=/; Max-Age=0; HttpOnly; SameSite=Lax",
    )) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

/// Set a flash for the next response (base64url-encoded "kind|msg").
pub fn set_flash(headers: &mut axum::http::HeaderMap, kind: &str, msg: &str) {
    let v = URL_SAFE_NO_PAD.encode(format!("{kind}|{msg}"));
    if let Ok(hv) = axum::http::HeaderValue::from_str(&cookies::set_cookie(
        FLASH_COOKIE,
        &v,
        "Path=/; Max-Age=60; HttpOnly; SameSite=Lax",
    )) {
        headers.append(header::SET_COOKIE, hv);
    }
}

pub fn current(req: &Request) -> Option<Flash> {
    req.extensions().get::<Flash>().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tower::ServiceExt;

    #[tokio::test]
    async fn roundtrip_and_clear() {
        async fn h(req: Request) -> String {
            match current(&req) {
                Some(f) => format!("{}:{}", f.kind, f.msg),
                None => "none".to_string(),
            }
        }
        let app = Router::new().route("/", get(h)).layer(axum::middleware::from_fn(load_flash));
        // without cookie -> none, and no clearing header (nothing to consume;
        // a handler-set flash must survive its own response).
        let resp = app.clone().oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert!(resp.headers().get_all(header::SET_COOKIE).iter().next().is_none());
        let b = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], b"none");
        // set then read
        let mut headers = axum::http::HeaderMap::new();
        set_flash(&mut headers, "success", "hello world");
        let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        let val = cookie.split(';').next().unwrap().to_string();
        let req = Request::builder().uri("/").header(header::COOKIE, val).body(axum::body::Body::empty()).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let cleared = resp.headers().get_all(header::SET_COOKIE).iter().any(|v| v.to_str().unwrap().contains("Max-Age=0"));
        assert!(cleared, "flash must be cleared after being read");
        let b = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], b"success:hello world");
    }

    #[tokio::test]
    async fn invalid_flash_cookie_is_ignored() {
        async fn h(req: Request) -> String {
            match current(&req) {
                Some(f) => format!("{}:{}", f.kind, f.msg),
                None => "none".to_string(),
            }
        }
        let app = Router::new().route("/", get(h)).layer(axum::middleware::from_fn(load_flash));
        // not base64 -> decode fails, no flash
        let req = Request::builder().uri("/").header(header::COOKIE, format!("{FLASH_COOKIE}=!!!not-base64!!!")).body(axum::body::Body::empty()).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let b = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], b"none");
        // valid base64 but no kind|msg separator -> no flash
        let encoded = URL_SAFE_NO_PAD.encode("noseparator");
        let req = Request::builder().uri("/").header(header::COOKIE, format!("{FLASH_COOKIE}={encoded}")).body(axum::body::Body::empty()).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let b = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], b"none");
        // valid cookie through the same handler exercises the Some arm
        let mut headers = axum::http::HeaderMap::new();
        set_flash(&mut headers, "info", "hi");
        let val = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        let cookie = val.split(';').next().unwrap();
        let req = Request::builder().uri("/").header(header::COOKIE, cookie).body(axum::body::Body::empty()).unwrap();
        let resp = app.oneshot(req).await.unwrap();
        let b = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&b[..], b"info:hi");
    }
}
