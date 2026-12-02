use axum::{
    body::Body,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{auth::token, cookies};

pub const CSRF_COOKIE: &str = "fondasi_csrf";

/// This request's CSRF token (populated by ensure_token, read by templates).
#[derive(Clone)]
pub struct CsrfToken(pub String);

/// One middleware for two modes (mirrors fondasi's nosurf setup):
/// - always: ensure the token cookie exists + put it in extensions.
/// - when `enforce` (prod): POST/PUT/PATCH/DELETE must carry the matching
///   token via the `csrf_token` form field or the `x-csrf-token` header,
///   otherwise 400.
pub async fn csrf(State(enforce): State<bool>, mut req: Request, next: Next) -> Response {
    // Lazy cookie: browsers send the token back, so steady-state responses
    // skip both regeneration and the redundant Set-Cookie echo. Only a
    // cookieless client (first visit, health checker, bench tool) pays
    // generation — and only once per session.
    let (token, is_new) = match cookies::get(req.headers(), CSRF_COOKIE) {
        Some(t) => (t, false),
        None => {
            let (t, _) = token::new_token();
            (t, true)
        }
    };
    req.extensions_mut().insert(CsrfToken(token.clone()));

    if enforce && matches!(*req.method(), axum::http::Method::POST | axum::http::Method::PUT | axum::http::Method::PATCH | axum::http::Method::DELETE) {
        let header_ok = req
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == token);
        let mut body_ok = false;
        if !header_ok {
            // read the body to check the form field, then restore it intact.
            let body = std::mem::replace(req.body_mut(), Body::from(""));
            match axum::body::to_bytes(body, 1024 * 1024).await {
                Ok(b) => {
                    let s = String::from_utf8_lossy(&b);
                    body_ok = s.split('&').any(|kv| {
                        let mut it = kv.splitn(2, '=');
                        it.next() == Some("csrf_token") && it.next() == Some(token.as_str())
                    });
                    *req.body_mut() = Body::from(b);
                }
                Err(_) => return (StatusCode::BAD_REQUEST, "csrf fail").into_response(),
            }
        }
        if !(header_ok || body_ok) {
            return (StatusCode::BAD_REQUEST, "csrf fail").into_response();
        }
    }

    let mut resp = next.run(req).await;
    // Echo the cookie only when it was just minted. Re-sending an
    // identical value every response is dead bytes on the wire.
    if !is_new {
        return resp;
    }
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookies::set_cookie(
        CSRF_COOKIE,
        &token,
        "Path=/; HttpOnly; SameSite=Lax",
    )) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

pub fn current(req: &Request) -> String {
    req.extensions().get::<CsrfToken>().map(|t| t.0.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tower::ServiceExt;

    fn app(enforce: bool) -> Router {
        async fn ok() -> &'static str {
            "ok"
        }
        Router::new()
            .route("/", get(ok).post(ok))
            .layer(axum::middleware::from_fn_with_state(enforce, csrf))
    }

    fn token_of(resp: &Response) -> Option<String> {
        resp.headers().get_all(header::SET_COOKIE).iter().find_map(|v| {
            let s = v.to_str().ok()?;
            s.strip_prefix(&format!("{CSRF_COOKIE}="))?.split(';').next().map(|x| x.to_string())
        })
    }

    #[tokio::test]
    async fn dev_allows_without_token() {
        let resp = app(false).oneshot(Request::builder().uri("/").method("POST").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(token_of(&resp).is_some());
    }

    #[tokio::test]
    async fn prod_rejects_without_token() {
        let resp = app(true).oneshot(Request::builder().uri("/").method("POST").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn prod_accepts_header_and_form() {
        // get the cookie first
        let resp = app(true).oneshot(Request::builder().uri("/").body(Body::empty()).unwrap()).await.unwrap();
        let tok = token_of(&resp).unwrap();
        let r = Request::builder().uri("/").method("POST").header("x-csrf-token", &tok).header("cookie", format!("{CSRF_COOKIE}={tok}")).body(Body::empty()).unwrap();
        assert_eq!(app(true).oneshot(r).await.unwrap().status(), StatusCode::OK);
        let body = format!("email=a%40b.c&csrf_token={tok}");
        let r = Request::builder().uri("/").method("POST").header("cookie", format!("{CSRF_COOKIE}={tok}")).header("content-type", "application/x-www-form-urlencoded").body(Body::from(body)).unwrap();
        assert_eq!(app(true).oneshot(r).await.unwrap().status(), StatusCode::OK);
        // wrong token
        let r = Request::builder().uri("/").method("POST").header("cookie", format!("{CSRF_COOKIE}={tok}")).body(Body::from("csrf_token=wrong")).unwrap();
        assert_eq!(app(true).oneshot(r).await.unwrap().status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn prod_rejects_unreadable_body() {
        // A body larger than the 1 MiB inspection limit fails to_bytes -> 400.
        let resp = app(true).oneshot(Request::builder().uri("/").body(Body::empty()).unwrap()).await.unwrap();
        let tok = token_of(&resp).unwrap();
        let big = "a".repeat(1024 * 1024 + 16);
        let r = Request::builder().uri("/").method("POST").header("cookie", format!("{CSRF_COOKIE}={tok}")).body(Body::from(big)).unwrap();
        assert_eq!(app(true).oneshot(r).await.unwrap().status(), StatusCode::BAD_REQUEST);
    }
}
