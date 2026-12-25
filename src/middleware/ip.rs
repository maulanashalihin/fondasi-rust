use std::net::SocketAddr;

use ntex::http::HeaderMap;

/// Resolve the client IP for logging and rate limiting.
/// Proxy headers are ONLY honored when `trust_proxy` is set
/// (TRUST_PROXY=true — deploy behind Cloudflare/Caddy and keep the origin
/// unreachable except via those proxies, otherwise headers are spoofable
/// on direct hits). `CF-Connecting-IP` wins (set-and-overwritten by
/// Cloudflare), then the leftmost entry of `X-Forwarded-For`
/// (client-first through chains like CF → router → app).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusts_cf_header_only_when_enabled() {
        let peer: SocketAddr = "172.70.1.1:443".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(ntex::http::header::HeaderName::from_static("cf-connecting-ip"), "203.0.113.7".parse().unwrap());
        assert_eq!(real_ip(&h, Some(peer), false), "172.70.1.1");
        assert_eq!(real_ip(&h, Some(peer), true), "203.0.113.7");
    }

    #[test]
    fn empty_and_unknown_headers_fall_through() {
        let peer: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        // blank CF header is ignored, xff all-unknown is ignored
        let mut h = HeaderMap::new();
        h.insert(ntex::http::header::HeaderName::from_static("cf-connecting-forwarder"), "x".parse().unwrap());
        h.insert(ntex::http::header::HeaderName::from_static("cf-connecting-ip"), "   ".parse().unwrap());
        h.insert(ntex::http::header::HeaderName::from_static("x-forwarded-for"), "unknown, ,unknown".parse().unwrap());
        assert_eq!(real_ip(&h, Some(peer), true), "127.0.0.1");
        // no peer at all -> unknown
        assert_eq!(real_ip(&HeaderMap::new(), None, false), "unknown");
    }

    #[test]
    fn falls_back_to_xff_then_peer() {
        let peer: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(ntex::http::header::HeaderName::from_static("x-forwarded-for"), "198.51.100.9, 127.0.0.1".parse().unwrap());
        assert_eq!(real_ip(&h, Some(peer), true), "198.51.100.9");
        assert_eq!(real_ip(&HeaderMap::new(), Some(peer), true), "127.0.0.1");
        assert_eq!(real_ip(&HeaderMap::new(), None, true), "unknown");
    }
}
