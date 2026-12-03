use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};
use std::net::SocketAddr;

use super::ip::real_ip;

/// Request ID: honor an incoming X-Request-ID (cross-service tracing),
/// generate one when empty. Always echoed on the response.
pub async fn request_id(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(new_id);
    req.extensions_mut().insert(RequestId(id.clone()));
    let mut resp = next.run(req).await;
    resp.headers_mut().insert("x-request-id", id.parse().unwrap());
    resp
}

fn new_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Clone)]
pub struct RequestId(pub String);

/// Access log config: `TRUST_PROXY` decides whether `CF-Connecting-IP` /
/// `X-Forwarded-For` may supply the logged `client_ip`.
#[derive(Clone, Copy)]
pub struct AccessLog {
    pub enabled: bool,
    pub trust_proxy: bool,
}

/// Access log: one line per request with the request_id + client IP
/// (mirrors fondasi). Prod = JSON via the tracing subscriber; dev = text.
/// Disabled entirely when ACCESS_LOG=false (skips timing + string work).
pub async fn access_log(State(cfg): State<AccessLog>, req: Request, next: Next) -> Response {
    if !cfg.enabled {
        return next.run(req).await;
    }
    let start = std::time::Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = real_ip(req.headers(), peer, cfg.trust_proxy);
    let id = req.extensions().get::<RequestId>().map(|r| r.0.clone()).unwrap_or_default();
    let resp = next.run(req).await;
    tracing::info!(request_id = %id, client_ip = %ip, method = %method, path = %path, status = resp.status().as_u16(), elapsed_ms = start.elapsed().as_millis() as u64, "request");
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::StatusCode, routing::get};
    use tower::ServiceExt;

    async fn ok() -> &'static str {
        "x"
    }

    #[tokio::test]
    async fn echo_and_generate() {
        let app = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn(request_id));
        let r = app.clone().oneshot(Request::builder().uri("/").header("x-request-id", "abc-123").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.headers()["x-request-id"], "abc-123");
        let r = app.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert!(!r.headers()["x-request-id"].to_str().unwrap().is_empty());
        // access log runs without panicking, on and off
        let on = AccessLog { enabled: true, trust_proxy: false };
        let app2 = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn_with_state(on, access_log));
        let r = app2.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let off = AccessLog { enabled: false, trust_proxy: false };
        let app3 = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn_with_state(off, access_log));
        let r = app3.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
}
