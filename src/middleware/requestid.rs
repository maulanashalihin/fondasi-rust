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
    // Table hex, ONE allocation: the old version did 8x format! + collect
    // (9 allocations) on every request — this runs on the hot path.
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut b = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut b);
    let mut s = String::with_capacity(16);
    for x in b {
        s.push(HEX[(x >> 4) as usize] as char);
        s.push(HEX[(x & 15) as usize] as char);
    }
    s
}

#[derive(Clone)]
pub struct RequestId(pub String);

/// Access log config: `mode` selects the stream (`errors` = only 4xx/5xx),
/// `trust_proxy` decides whether `CF-Connecting-IP` / `X-Forwarded-For`
/// may supply the logged `client_ip`.
#[derive(Clone, Copy)]
pub struct AccessLog {
    pub mode: AccessLogMode,
    pub trust_proxy: bool,
}

pub use crate::config::AccessLogMode;

/// True when this response should emit an access line.
fn should_log(mode: AccessLogMode, status: u16) -> bool {
    match mode {
        AccessLogMode::On => true,
        AccessLogMode::Off => false,
        AccessLogMode::Errors => status >= 400,
    }
}

/// Access log: one line per request with the request_id + client IP
/// (mirrors fondasi). Prod = JSON via the tracing subscriber; dev = text.
/// Skipped entirely when mode is Off. The per-request captures are small
/// (method bytes, 3 short strings); the expensive part — the tracing event
/// itself — only runs when its severity level is actually enabled, so a
/// RUST_LOG=warn bench flood of 200s pays no JSON format pipeline.
pub async fn access_log(State(cfg): State<AccessLog>, req: Request, next: Next) -> Response {
    let mode = cfg.mode;
    if mode == AccessLogMode::Off {
        return next.run(req).await;
    }
    // Cheap pre-move captures only (Method::clone is a bytes bump, path + ip +
    // request-id are one small alloc each). Everything expensive (the tracing
    // event itself) waits until we know it will be emitted.
    let start = std::time::Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = real_ip(req.headers(), peer, cfg.trust_proxy);
    let id = req.extensions().get::<RequestId>().map(|r| r.0.clone()).unwrap_or_default();
    let resp = next.run(req).await;
    let status = resp.status().as_u16();
    if !should_log(mode, status) {
        return resp;
    }
    // Severity follows the outcome: failures surface in warn/error streams.
    // Check the tracing level BEFORE building strings — disabled events cost
    // nothing here instead of a wasted format pipeline.
    if status >= 500 {
        if !tracing::enabled!(tracing::Level::ERROR) {
            return resp;
        }
    } else if status >= 400 {
        if !tracing::enabled!(tracing::Level::WARN) {
            return resp;
        }
    } else if !tracing::enabled!(tracing::Level::INFO) {
        return resp;
    }
    // Severity follows the outcome: failures surface in warn/error streams.
    if status >= 500 {
        tracing::error!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms = start.elapsed().as_millis() as u64, "request");
    } else if status >= 400 {
        tracing::warn!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms = start.elapsed().as_millis() as u64, "request");
    } else {
        tracing::info!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms = start.elapsed().as_millis() as u64, "request");
    }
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

    async fn boom() -> StatusCode {
        StatusCode::INTERNAL_SERVER_ERROR
    }
    async fn missing() -> StatusCode {
        StatusCode::NOT_FOUND
    }

    #[tokio::test]
    async fn access_log_error_and_warn_branches() {
        for (route, status) in [("/boom", StatusCode::INTERNAL_SERVER_ERROR), ("/missing", StatusCode::NOT_FOUND)] {
            let on = AccessLog { mode: AccessLogMode::Errors, trust_proxy: false };
            let app = Router::new()
                .route("/boom", get(boom))
                .route("/missing", get(missing))
                .layer(axum::middleware::from_fn_with_state(on, access_log));
            let r = app
                .oneshot(Request::builder().uri(route).body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r.status(), status);
        }
        // Off mode skips logging entirely
        let off = AccessLog { mode: AccessLogMode::Off, trust_proxy: false };
        let app = Router::new().route("/boom", get(boom)).layer(axum::middleware::from_fn_with_state(off, access_log));
        let r = app.oneshot(Request::builder().uri("/boom").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn echo_and_generate() {
        let app = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn(request_id));
        let r = app.clone().oneshot(Request::builder().uri("/").header("x-request-id", "abc-123").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.headers()["x-request-id"], "abc-123");
        let r = app.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert!(!r.headers()["x-request-id"].to_str().unwrap().is_empty());
        // access log runs without panicking, in every mode
        let on = AccessLog { mode: AccessLogMode::On, trust_proxy: false };
        let app2 = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn_with_state(on, access_log));
        let r = app2.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let off = AccessLog { mode: AccessLogMode::Off, trust_proxy: false };
        let app3 = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn_with_state(off, access_log));
        let r = app3.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let errs = AccessLog { mode: AccessLogMode::Errors, trust_proxy: false };
        let app4 = Router::new().route("/", get(ok)).layer(axum::middleware::from_fn_with_state(errs, access_log));
        let r = app4.oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[test]
    fn should_log_modes() {
        assert!(should_log(AccessLogMode::On, 200));
        assert!(should_log(AccessLogMode::On, 500));
        assert!(!should_log(AccessLogMode::Off, 200));
        assert!(!should_log(AccessLogMode::Off, 500));
        assert!(!should_log(AccessLogMode::Errors, 200));
        assert!(!should_log(AccessLogMode::Errors, 301));
        assert!(should_log(AccessLogMode::Errors, 400));
        assert!(should_log(AccessLogMode::Errors, 429));
        assert!(should_log(AccessLogMode::Errors, 500));
    }
}
