use ntex::http::{HeaderMap, header};

/// True when the request arrived over HTTPS, directly or behind a
/// reverse proxy (Cloudflare/Caddy) forwarding the scheme in
/// `X-Forwarded-Proto`. Same rule the Secure cookie logic uses.
pub fn is_tls(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

/// The https:// redirect target for a plain-HTTP request, preserving
/// path and query — or None when no redirect applies (already TLS, or
/// no host to build the URL from). `enabled` should follow the public
/// URL (true when BASE_URL=https://...): with an http:// BASE_URL
/// (bare-IP installs without a domain) it stays off so direct-IP
/// deploys keep working. Applied to the HTML group only by the
/// https filter — machine endpoints (/healthz, /static, /favicon.ico,
/// /.well-known/*) stay plain HTTP so local health polls and edge
/// fetches never break. 307 keeps the method and body intact (a 301
/// would downgrade POSTs to GET and drop form data).
pub fn redirect_target(
    enabled: bool,
    headers: &HeaderMap,
    uri_host: Option<&str>,
    path_and_query: &str,
) -> Option<String> {
    if !enabled || is_tls(headers) {
        return None;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or(uri_host)?;
    Some(format!("https://{host}{path_and_query}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(host: Option<&str>, xfp: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(host) = host {
            h.insert(header::HOST, host.parse().unwrap());
        }
        if let Some(xfp) = xfp {
            h.insert(ntex::http::header::HeaderName::from_static("x-forwarded-proto"), xfp.parse().unwrap());
        }
        h
    }

    #[test]
    fn redirects_plain_http_preserving_path_and_query() {
        let t = redirect_target(
            true,
            &headers(Some("demo.example.com"), None),
            None,
            "/login?next=/todos",
        );
        assert_eq!(t.as_deref(), Some("https://demo.example.com/login?next=/todos"));
    }

    #[test]
    fn passes_through_on_https() {
        assert_eq!(
            redirect_target(true, &headers(Some("demo.example.com"), Some("https")), None, "/"),
            None
        );
    }

    #[test]
    fn disabled_for_http_base_url() {
        // Bare-IP installs (BASE_URL=http://...) keep working over plain HTTP.
        assert_eq!(
            redirect_target(false, &headers(Some("demo.example.com"), None), None, "/"),
            None
        );
    }

    #[test]
    fn host_falls_back_to_uri_and_missing_host_passes_through() {
        let t = redirect_target(true, &headers(None, None), Some("uri.example.com"), "/x");
        assert_eq!(t.as_deref(), Some("https://uri.example.com/x"));
        assert_eq!(redirect_target(true, &headers(None, None), None, "/x"), None);
    }
}
