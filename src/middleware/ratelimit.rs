use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{extract::{ConnectInfo, Request}, http::StatusCode, middleware::Next, response::{IntoResponse, Response}};

struct Bucket {
    count: u32,
    reset: Instant,
}

/// Fixed-window per-IP rate limit (mirrors fondasi: anti login brute-force).
/// In-memory, enough for a single instance. Ignores X-Forwarded-For
/// (spoofable) — uses the peer address as-is.
#[derive(Clone)]
pub struct RateLimit {
    max: u32,
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
}

impl RateLimit {
    pub fn new(max_per_minute: u32) -> Self {
        Self { max: max_per_minute, buckets: Arc::new(Mutex::new(HashMap::new())) }
    }

    fn sweep_expired(m: &mut HashMap<String, Bucket>, now: Instant) {
        m.retain(|_, b| now < b.reset);
    }

    pub async fn layer(&self, req: Request, next: Next) -> Response {
        let ip = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let now = Instant::now();
        let over = {
            let mut m = self.buckets.lock().unwrap();
            if m.len() > 10000 {
                Self::sweep_expired(&mut m, now);
            }
            let b = m.entry(ip).or_insert(Bucket { count: 0, reset: now + Duration::from_secs(60) });
            if now >= b.reset {
                *b = Bucket { count: 0, reset: now + Duration::from_secs(60) };
            }
            b.count += 1;
            b.count > self.max
        };
        if over {
            return (StatusCode::TOO_MANY_REQUESTS, [("Retry-After", "60")], "too many requests").into_response();
        }
        next.run(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use std::net::{IpAddr, Ipv4Addr};
    use tower::ServiceExt;

    #[tokio::test]
    async fn limit_and_reset() {
        use axum::extract::State;
        let rl = RateLimit::new(2);
        let app = Router::new().route("/", get(|| async { "ok" })).layer(axum::middleware::from_fn_with_state(rl, |State(s): State<RateLimit>, req: Request, next: Next| async move { s.layer(req, next).await }));
        async fn hit(app: &Router, octet: u8) -> StatusCode {
            let mut r = Request::builder().uri("/").body(axum::body::Body::empty()).unwrap();
            r.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, octet)), 1234)));
            app.clone().oneshot(r).await.unwrap().status()
        }
        assert_eq!(hit(&app, 1).await, StatusCode::OK);
        assert_eq!(hit(&app, 1).await, StatusCode::OK);
        assert_eq!(hit(&app, 1).await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(hit(&app, 2).await, StatusCode::OK);
    }

    #[test]
    fn sweep_removes_expired() {
        let mut m = HashMap::new();
        let now = Instant::now();
        m.insert("old".into(), Bucket { count: 9, reset: now - Duration::from_secs(1) });
        m.insert("new".into(), Bucket { count: 1, reset: now + Duration::from_secs(60) });
        RateLimit::sweep_expired(&mut m, now);
        assert!(!m.contains_key("old"));
        assert!(m.contains_key("new"));
    }

    #[tokio::test]
    async fn sweep_triggers_over_capacity() {
        use axum::extract::State;
        let rl = RateLimit::new(1000);
        {
            let mut m = rl.buckets.lock().unwrap();
            let stale = Instant::now() - Duration::from_secs(61);
            for i in 0..10001 {
                m.insert(format!("stale-{i}"), Bucket { count: 1, reset: stale });
            }
        }
        let app = Router::new().route("/", get(|| async { "ok" })).layer(axum::middleware::from_fn_with_state(rl.clone(), |State(s): State<RateLimit>, req: Request, next: Next| async move { s.layer(req, next).await }));
        let mut r = Request::builder().uri("/").body(axum::body::Body::empty()).unwrap();
        r.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 9)), 1234)));
        let resp = app.oneshot(r).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let m = rl.buckets.lock().unwrap();
        assert!(m.len() < 100, "stale buckets should have been swept, len={}", m.len());
    }

    #[tokio::test]
    async fn expired_bucket_resets_instead_of_limiting() {
        use axum::extract::State;
        let rl = RateLimit::new(2);
        {
            let mut m = rl.buckets.lock().unwrap();
            // At the limit but expired: the next hit must reset, not reject.
            m.insert("10.0.0.99".to_string(), Bucket { count: 2, reset: Instant::now() - Duration::from_secs(1) });
        }
        let app = Router::new().route("/", get(|| async { "ok" })).layer(axum::middleware::from_fn_with_state(rl, |State(s): State<RateLimit>, req: Request, next: Next| async move { s.layer(req, next).await }));
        async fn hit(app: &Router, octet: u8) -> StatusCode {
            let mut r = Request::builder().uri("/").body(axum::body::Body::empty()).unwrap();
            r.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, octet)), 1234)));
            app.clone().oneshot(r).await.unwrap().status()
        }
        assert_eq!(hit(&app, 99).await, StatusCode::OK);
        assert_eq!(hit(&app, 99).await, StatusCode::OK);
        assert_eq!(hit(&app, 99).await, StatusCode::TOO_MANY_REQUESTS);
    }
}
