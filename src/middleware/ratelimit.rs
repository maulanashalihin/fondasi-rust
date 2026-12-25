use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ntex::http::HeaderMap;

use super::ip::real_ip;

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
        Self {
            max: max_per_minute,
            trust_proxy: false,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_trust_proxy(mut self, trust_proxy: bool) -> Self {
        self.trust_proxy = trust_proxy;
        self
    }

    fn sweep_expired(m: &mut HashMap<String, Bucket>, now: Instant) {
        m.retain(|_, b| now < b.reset);
    }

    /// Record one hit for this client; true = allowed, false = over limit.
    pub fn check(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        let ip = real_ip(headers, peer, self.trust_proxy);
        let now = Instant::now();
        let mut m = self.buckets.lock().unwrap();
        if m.len() > 10000 {
            Self::sweep_expired(&mut m, now);
        }
        let b = m.entry(ip).or_insert(Bucket {
            count: 0,
            reset: now + Duration::from_secs(60),
        });
        if now >= b.reset {
            *b = Bucket {
                count: 0,
                reset: now + Duration::from_secs(60),
            };
        }
        b.count += 1;
        b.count <= self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn peer(octet: u8) -> Option<SocketAddr> {
        Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, octet)),
            1234,
        ))
    }

    #[test]
    fn limit_and_reset() {
        let rl = RateLimit::new(2);
        let h = HeaderMap::new();
        assert!(rl.check(&h, peer(1)));
        assert!(rl.check(&h, peer(1)));
        assert!(!rl.check(&h, peer(1)));
        assert!(rl.check(&h, peer(2)));
    }

    #[test]
    fn sweep_removes_expired() {
        let mut m = HashMap::new();
        let now = Instant::now();
        m.insert(
            "old".into(),
            Bucket {
                count: 9,
                reset: now - Duration::from_secs(1),
            },
        );
        m.insert(
            "new".into(),
            Bucket {
                count: 1,
                reset: now + Duration::from_secs(60),
            },
        );
        RateLimit::sweep_expired(&mut m, now);
        assert!(!m.contains_key("old"));
        assert!(m.contains_key("new"));
    }

    #[test]
    fn sweep_triggers_over_capacity() {
        let rl = RateLimit::new(1000);
        {
            let mut m = rl.buckets.lock().unwrap();
            let stale = Instant::now() - Duration::from_secs(61);
            for i in 0..10001 {
                m.insert(format!("stale-{i}"), Bucket { count: 1, reset: stale });
            }
        }
        assert!(rl.check(&HeaderMap::new(), peer(9)));
        let m = rl.buckets.lock().unwrap();
        assert!(m.len() < 100, "stale buckets should have been swept, len={}", m.len());
    }

    #[test]
    fn expired_bucket_resets_instead_of_limiting() {
        let rl = RateLimit::new(2);
        {
            let mut m = rl.buckets.lock().unwrap();
            // At the limit but expired: the next hit must reset, not reject.
            m.insert(
                "10.0.0.99".to_string(),
                Bucket { count: 2, reset: Instant::now() - Duration::from_secs(1) },
            );
        }
        assert!(rl.check(&HeaderMap::new(), peer(99)));
        assert!(rl.check(&HeaderMap::new(), peer(99)));
        assert!(!rl.check(&HeaderMap::new(), peer(99)));
    }

    #[test]
    fn cf_ips_get_separate_buckets_behind_proxy() {
        let rl = RateLimit::new(1).with_trust_proxy(true);
        let hit_cf = |ip: &str| {
            let mut h = HeaderMap::new();
            h.insert(
                ntex::http::header::HeaderName::from_static("cf-connecting-ip"),
                ip.parse().unwrap(),
            );
            rl.check(&h, peer(1))
        };
        // Same edge peer, different clients: independent buckets.
        assert!(hit_cf("203.0.113.7"));
        assert!(!hit_cf("203.0.113.7"));
        assert!(hit_cf("198.51.100.9"));
    }
}
