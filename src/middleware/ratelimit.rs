use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{extract::{ConnectInfo, Request}, http::{HeaderMap, StatusCode}, middleware::Next, response::{IntoResponse, Response}};

struct Bucket {
    count: u32,
    reset: Instant,
}

/// Fixed-window per-IP rate limit (mirrors fondasi: anti login brute-force).
/// In-memory, enough for a single instance.
/// By default only the peer address is used — proxy headers are spoofable
/// on direct hits. Set `trust_proxy` (TRUST_PROXY=true) when behind
/// Cloudflare or Caddy, then `CF-Connecting-IP` wins, followed by the first
/// entry of `X-Forwarded-For`.
#[derive(Clone)]
pub struct RateLimit {
    max: u32,
    trust_proxy: bool,
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
}

impl RateLimit {
    pub fn new(max_per_minute: u32) -> Self {
        Self { max: max_per_minute, trust_proxy: false, buckets: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub fn with_trust_proxy(mut self, trust_proxy: bool) -> Self {
        self.trust_proxy = trust_proxy;
        self
    }

    /// Resolve the client IP. Proxy headers are only honored when
    /// `trust_proxy` is set (deploy behind CF/Caddy + firewall origin to
    /// those proxies so direct-hit spoofing is impossible).
    pub fn real_ip(headers: &HeaderMap, peer: Option<SocketAddr>, trust_proxy: bool) -> String {
        if trust_proxy {
            if let Some(cf) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
                let cf = cf.trim();
                if !cf.is_empty() {
                    return cf.to_string();
                }
            }
            if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
                if let Some(first) = xff.split(',').map(str::trim).find(|s| !s.is_empty() && *s != "unknown") {
                    return first.to_string();
                }
            }
        }
        peer.map(|p| p.ip().to_string()).unwrap_or_else(|| "unknown".to_string())
    }

    fn sweep_expired(m: &mut HashMap<String, Bucket>, now: Instant) {
        m.retain(|_, b| now < b.reset);
    }

    pub async fn layer(&self, req: Request, next: Next) -> Response {
        let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
        let ip = Self::real_ip(req.headers(), peer, self.trust_proxy);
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

    #[test]
    fn real_ip_trusts_cf_header_only_when_enabled() {
        let peer: SocketAddr = "172.70.1.1:443".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", "203.0.113.7".parse().unwrap());
        // Untrusted: spoofable header ignored, peer wins.
        assert_eq!(RateLimit::real_ip(&h, Some(peer), false), "172.70.1.1");
        // Trusted (behind Cloudflare): real client wins.
        assert_eq!(RateLimit::real_ip(&h, Some(peer), true), "203.0.113.7");
    }

    #[test]
    fn real_ip_falls_back_to_xff_then_peer() {
        let peer: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "198.51.100.9, 127.0.0.1".parse().unwrap());
        assert_eq!(RateLimit::real_ip(&h, Some(peer), true), "198.51.100.9");
        assert_eq!(RateLimit::real_ip(&HeaderMap::new(), Some(peer), true), "127.0.0.1");
        assert_eq!(RateLimit::real_ip(&HeaderMap::new(), None, true), "unknown");
    }

    #[tokio::test]
    async fn cf_ips_get_separate_buckets_behind_proxy() {
        use axum::extract::State;
        let rl = RateLimit::new(1).with_trust_proxy(true);
        let app = Router::new().route("/", get(|| async { "ok" })).layer(axum::middleware::from_fn_with_state(rl, |State(s): State<RateLimit>, req: Request, next: Next| async move { s.layer(req, next).await }));
        async fn hit_cf(app: &Router, cf_ip: &str) -> StatusCode {
            let mut r = Request::builder().uri("/").header("cf-connecting-ip", cf_ip).body(axum::body::Body::empty()).unwrap();
            r.extensions_mut().insert(ConnectInfo("172.70.1.1:443".parse::<SocketAddr>().unwrap()));
            app.clone().oneshot(r).await.unwrap().status()
        }
        // Same edge peer, different clients: independent buckets.
        assert_eq!(hit_cf(&app, "203.0.113.7").await, StatusCode::OK);
        assert_eq!(hit_cf(&app, "203.0.113.7").await, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(hit_cf(&app, "198.51.100.9").await, StatusCode::OK);
    }
}
