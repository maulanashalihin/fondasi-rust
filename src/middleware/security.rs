use std::sync::LazyLock;

use ntex::http::header;
use ntex::http::header::{HeaderMap, HeaderName, HeaderValue};

use crate::assets::hashed;

/// Parsed once: per-request `HeaderValue::from_str` on a ~300-char CSP
/// string showed up as pure overhead in benchmarks. Values unchanged.
static FULL_HEADERS: LazyLock<Vec<(HeaderName, HeaderValue)>> = LazyLock::new(|| {
    vec![
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'self'; img-src 'self' data:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' https://cdn.jsdelivr.net https://unpkg.com 'unsafe-eval'; connect-src 'self'; form-action 'self'"),
        ),
        (HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff")),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN")),
        (
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ),
        (
            HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
        ),
    ]
});

/// Machine endpoints (/healthz, /static, security.txt) never render HTML,
/// so the document-oriented headers (CSP, referrer, permissions) have no
/// consumer there. Keep only the transport-level ones.
static MINIMAL_HEADERS: LazyLock<Vec<(HeaderName, HeaderValue)>> = LazyLock::new(|| {
    vec![
        (HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff")),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN")),
    ]
});

/// Apply the full HTML security stack to a response (in place).
/// Standard security headers (mirrors fondasi middleware/security.go).
/// unsafe-eval is REQUIRED for hx-on:* + Alpine (expression compilation).
/// Cache-Control: all pages using this stack render user-specific content
/// and CSRF forms, so shared caches must not store them and the browser
/// must not serve stale copies (a cached form carries a dead CSRF token).
/// `tls`: the request arrived over HTTPS (direct or via X-Forwarded-Proto)
/// — pin HSTS on the exact host, no includeSubDomains, no preload.
pub fn apply_full(h: &mut HeaderMap, tls: bool) {
    for (k, v) in FULL_HEADERS.iter() {
        h.insert(k.clone(), v.clone());
    }
    if tls {
        h.insert(
            HeaderName::from_static("strict-transport-security"),
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    // Default only: route-specific caching (e.g. /public brand assets)
    // wins when already set further down the stack.
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
}

/// Minimal headers for machine endpoints: no HTML rendered, no forms,
/// no session — CSP/referrer/permissions would be dead bytes.
pub fn apply_minimal(h: &mut HeaderMap) {
    for (k, v) in MINIMAL_HEADERS.iter() {
        h.insert(k.clone(), v.clone());
    }
}

/// CachePublic: `/public/*` brand/feature images (favicons, og-image,
/// thumbnails) use plain unhashed filenames, so `immutable` would risk
/// stale-forever on rename-free updates. A bounded 1-day `max-age` still
/// lets browsers and Cloudflare cache (HIT) with at most a day of
/// staleness. Handler-set Cache-Control wins when already present
/// (e.g. no-store on a 404 miss).
pub fn apply_cache_public(h: &mut HeaderMap) {
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400"),
        );
    }
}

/// CacheStatic: hashed files (app.<hash>.css) -> immutable for 1 year.
/// Without a manifest (dev) -> no-store. `raw_path` is the captured tail
/// path (percent-encoded form is fine: the hash check is a suffix match).
/// Handler-set values (no-store on a 404 miss) always win.
pub fn apply_cache_static(h: &mut HeaderMap, raw_path: &str) {
    if h.contains_key(header::CACHE_CONTROL) {
        return;
    }
    let v: HeaderValue = if hashed(raw_path) {
        HeaderValue::from_static("public, max-age=31536000, immutable")
    } else {
        HeaderValue::from_static("no-store")
    };
    h.insert(header::CACHE_CONTROL, v);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_brand_assets_are_shared_cached() {
        // /public/* filenames carry no content hash, so they get a bounded
        // 1-day max-age (browser + Cloudflare HIT) instead of immutable.
        let mut h = HeaderMap::new();
        apply_cache_public(&mut h);
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=86400");
        // Handler-set value (no-store on a miss) always wins.
        let mut h2 = HeaderMap::new();
        h2.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        apply_cache_public(&mut h2);
        assert_eq!(h2.get("cache-control").unwrap(), "no-store");
    }

    #[test]
    fn headers_and_cache() {
        // Full stack carries the CSP and defaults to private,no-store.
        let mut h = HeaderMap::new();
        apply_full(&mut h, false);
        assert!(h.get("content-security-policy").unwrap().to_str().unwrap().contains("script-src"));
        assert_eq!(h.get("cache-control").unwrap(), "private, no-store");
        assert!(h.get("strict-transport-security").is_none());
        // Over TLS: HSTS pinned on the exact host.
        let mut h = HeaderMap::new();
        apply_full(&mut h, true);
        assert_eq!(h.get("strict-transport-security").unwrap(), "max-age=31536000");
        // Route-specific caching set by the handler wins over the default.
        let mut h = HeaderMap::new();
        h.insert(header::CACHE_CONTROL, "public, max-age=86400".parse().unwrap());
        apply_full(&mut h, false);
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=86400");

        // Static cache contract keys off the URL hash alone.
        let mut h = HeaderMap::new();
        apply_cache_static(&mut h, "app.abc12345.css");
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=31536000, immutable");
        let mut h = HeaderMap::new();
        apply_cache_static(&mut h, "app.css");
        assert_eq!(h.get("cache-control").unwrap(), "no-store");
        // Handler-set no-store (404 miss) beats the hashed-looking URL.
        let mut h = HeaderMap::new();
        h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        apply_cache_static(&mut h, "app.abc12345.css");
        assert_eq!(h.get("cache-control").unwrap(), "no-store");
    }

    #[test]
    fn minimal_has_no_csp() {
        let mut h = HeaderMap::new();
        apply_minimal(&mut h);
        assert!(h.get(header::CONTENT_SECURITY_POLICY).is_none());
        assert_eq!(h.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(h.get("x-frame-options").unwrap(), "SAMEORIGIN");
    }
}
