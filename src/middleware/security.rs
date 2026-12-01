use axum::{
    extract::Request,
    http::header,
    middleware::Next,
    response::Response,
};

use crate::assets::hashed;

/// Security headers standar (mirror fondasi middleware/security.go).
/// unsafe-eval WAJIB untuk hx-on:* + Alpine (kompilasi ekspresi).
pub async fn security(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'self'; img-src 'self' data:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' https://cdn.jsdelivr.net https://unpkg.com 'unsafe-eval'; connect-src 'self'; form-action 'self'".parse().unwrap(),
    );
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "strict-origin-when-cross-origin".parse().unwrap());
    h.insert("permissions-policy", "camera=(), microphone=(), geolocation=()".parse().unwrap());
    resp
}

/// CacheStatic: file hashed (app.<hash>.css) -> immutable 1 tahun.
/// Tanpa manifest (dev) -> no-store.
pub async fn cache_static(req: Request, next: Next) -> Response {
    let immutable = req.uri().path().rsplit('.').next().map_or(false, |_| hashed(req.uri().path()));
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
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
