use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// True when the request arrived over HTTPS, directly or behind a
/// reverse proxy (Cloudflare/Caddy) forwarding the scheme in
/// `X-Forwarded-Proto`. Same rule the Secure cookie logic uses.
pub fn is_tls(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

/// Redirect plain-HTTP requests to the https:// equivalent, preserving
/// path and query. `enabled` should follow the public URL (true when
/// BASE_URL=https://...): with an http:// BASE_URL (bare-IP installs
/// without a domain) it stays off so direct-IP deploys keep working.
/// Mount on the HTML group only — machine endpoints (/healthz, /static,
/// /favicon.ico, /.well-known/*) stay plain HTTP so local health polls
/// and edge fetches never break. 307 keeps the method and body intact
/// (a 301 would downgrade POSTs to GET and drop form data). Requests
/// without any host (malformed, never happens through real proxies)
/// pass through instead of redirecting nowhere.
pub async fn force_https(State(enabled): State<bool>, req: Request, next: Next) -> Response {
    if enabled && !is_tls(req.headers()) {
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .or_else(|| req.uri().host());
        let pq = req.uri().path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
        if let Some(host) = host {
            let url = format!("https://{host}{pq}");
            return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, url)], "").into_response();
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tower::ServiceExt;

    fn app(enabled: bool) -> Router {
        async fn ok() -> &'static str {
            "ok"
        }
        Router::new().route("/", get(ok).post(ok)).layer(axum::middleware::from_fn_with_state(enabled, force_https))
    }

    async fn resp(app: Router, uri: &str, xfp: Option<&str>) -> Response {
        let mut b = Request::builder().uri(uri).header("host", "demo.example.com");
        if let Some(p) = xfp {
            b = b.header("x-forwarded-proto", p);
        }
        app.oneshot(b.body(axum::body::Body::empty()).unwrap()).await.unwrap()
    }

    #[tokio::test]
    async fn redirects_plain_http_preserving_path_and_query() {
        let r = resp(app(true), "/login?next=/todos", None).await;
        assert_eq!(r.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(r.headers()[header::LOCATION], "https://demo.example.com/login?next=/todos");
    }

    #[tokio::test]
    async fn passes_through_on_https() {
        let r = resp(app(true), "/", Some("https")).await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn disabled_for_http_base_url() {
        // Bare-IP installs (BASE_URL=http://...) keep working over plain HTTP.
        let r = resp(app(false), "/", None).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
}
