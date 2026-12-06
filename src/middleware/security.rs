use std::sync::LazyLock;

use axum::{
    extract::Request,
    http::{HeaderName, HeaderValue, header},
    middleware::Next,
    response::Response,
};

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

/// Standard security headers (mirrors fondasi middleware/security.go).
/// unsafe-eval is REQUIRED for hx-on:* + Alpine (expression compilation).
/// Cache-Control: all pages using this stack render user-specific content
/// and CSRF forms, so shared caches must not store them and the browser
/// must not serve stale copies (a cached form carries a dead CSRF token).
pub async fn security(req: Request, next: Next) -> Response {
    let tls = super::https::is_tls(req.headers());
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    for (k, v) in FULL_HEADERS.iter() {
        h.insert(k, v.clone());
    }
    // Pin this host to HTTPS once the browser has seen it over TLS.
    // Exact host only: no includeSubDomains (subdomains under it are
    // not guaranteed HTTPS) and no preload (reversible via max-age).
    // Plain-HTTP responses never carry it (browsers would ignore it
    // anyway), so dev/localhost stays unaffected.
    if tls {
        h.insert(
            HeaderName::from_static("strict-transport-security"),
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    // Default only: route-specific caching (e.g. immutable static assets)
    // wins when already set further down the stack.
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("private, no-store"));
    resp
}

/// Minimal headers for machine endpoints: no HTML rendered, no forms,
/// no session — CSP/referrer/permissions would be dead bytes.
pub async fn security_minimal(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    for (k, v) in MINIMAL_HEADERS.iter() {
        h.insert(k, v.clone());
    }
    resp
}

/// CachePublic: `/public/*` brand/feature images (favicons, og-image,
/// thumbnails) use plain unhashed filenames, so `immutable` would risk
/// stale-forever on rename-free updates. A bounded 1-day `max-age` still
/// lets browsers and Cloudflare cache (HIT) with at most a day of
/// staleness. Handler-set Cache-Control wins when already present
/// (e.g. no-store on a 404 miss).
pub async fn cache_public(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    resp.headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("public, max-age=86400"));
    resp
}

/// CacheStatic: hashed files (app.<hash>.css) -> immutable for 1 year.
/// Without a manifest (dev) -> no-store.
pub async fn cache_static(req: Request, next: Next) -> Response {
    let immutable = hashed(req.uri().path());
    let mut resp = next.run(req).await;
    // or_insert: a handler-set value (e.g. no-store on a 404 miss) always
    // wins over the URL-hash guess.
    resp.headers_mut().entry(header::CACHE_CONTROL).or_insert(
        if immutable { "public, max-age=31536000, immutable" } else { "no-store" }.parse().unwrap(),
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tower::ServiceExt;

    #[tokio::test]
    async fn public_brand_assets_are_shared_cached() {
        // /public/* filenames carry no content hash, so they get a bounded
        // 1-day max-age (browser + Cloudflare HIT) instead of immutable.
        async fn ok() -> &'static str {
            "x"
        }
        let app = Router::new().route("/public/icon.png", get(ok)).layer(axum::middleware::from_fn(cache_public));
        let r = app.oneshot(Request::builder().uri("/public/icon.png").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.headers()["cache-control"], "public, max-age=86400");
    }

    #[tokio::test]
    async fn headers_and_cache() {
        async fn ok() -> &'static str {
            "x"
        }
        let app = Router::new().route("/s/app.abc12345.css", get(ok)).route("/s/app.css", get(ok)).layer(axum::middleware::from_fn(cache_static)).layer(axum::middleware::from_fn(security));
        let r = app.clone().oneshot(Request::builder().uri("/s/app.abc12345.css").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert!(r.headers()["content-security-policy"].to_str().unwrap().contains("script-src"));
        assert_eq!(r.headers()["cache-control"], "public, max-age=31536000, immutable");
        let r = app.oneshot(Request::builder().uri("/s/app.css").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.headers()["cache-control"], "no-store");
    }
}
