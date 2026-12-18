pub mod admin;
pub mod api;
pub mod api_keys;
pub mod auth;
pub mod device;
pub mod bench;
pub mod errors;
pub mod notes;
pub mod profile;
pub mod todos;
#[cfg(test)]
pub mod testsupport;

use std::convert::Infallible;
use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRequestParts, Path, Request, State},
    http::{StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
};

use crate::{config::Config, db, mail, middleware as mw, templates};

#[derive(Clone)]
pub struct AppState {
    pub pool: db::Pool,
    pub cfg: Arc<Config>,
    pub mail: Arc<dyn mail::Sender>,
    pub static_dir: String,
    /// Hand-placed images served as-is via /public (og-image, thumbnails).
    pub public_dir: String,
    /// Boot time for /healthz uptime. Zero-ish in tests (Instant::now at setup).
    pub started_at: std::time::Instant,
}

#[cfg(test)]
impl AppState {
    /// Test app: temp DB + log mail. `verify`: REQUIRE_EMAIL_VERIFICATION.
    pub fn test_with(verify: bool) -> (Self, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        let pool = db::open(db_path.to_str().unwrap());
        db::migrate(&pool);
        let mut cfg = Config::load();
        cfg.env = "dev".into();
        cfg.base_url = "http://test".into();
        cfg.email_driver = "log".into();
        cfg.require_email_verification = verify;
        let mail: Arc<dyn mail::Sender> = new_log_sender();
        let tmp_static = dir.path().join("static");
        std::fs::create_dir_all(&tmp_static).unwrap();
        std::fs::write(tmp_static.join("app.js"), "x").unwrap();
        std::fs::write(tmp_static.join("theme.js"), "x").unwrap();
        std::fs::write(tmp_static.join("favicon.svg"), "<svg/>").unwrap();
        let tmp_public = dir.path().join("public");
        std::fs::create_dir_all(&tmp_public).unwrap();
        (Self { pool, cfg: Arc::new(cfg), mail, static_dir: tmp_static.to_str().unwrap().to_string(), public_dir: tmp_public.to_str().unwrap().to_string(), started_at: std::time::Instant::now() }, dir)
    }
}

#[cfg(test)]
fn new_log_sender() -> Arc<dyn mail::Sender> {
    struct L;
    impl mail::Sender for L {
        fn send(&self, _to: &str, _s: &str, _h: &str, _t: &str) -> Result<(), String> {
            Ok(())
        }
    }
    Arc::new(L)
}

/// Epoch seconds now — shared by device-flow timestamps (auth keeps its
/// own identical helper for session cookies, matching the Go port).
pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn display_user(req: &Request) -> Option<crate::templates::DisplayUser> {
    mw::session::current(req).map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin()))
}

/// Ctx: per-request summary for handlers (no body — safe to combine with Form).
/// User/CSRF/flash come from middleware; headers are for cookies + TLS detection.
/// `query` is the raw query string (for `?format=json` detection).
pub struct Ctx {
    pub user: Option<mw::session::User>,
    pub csrf: String,
    pub flash: Option<mw::flash::Flash>,
    pub headers: axum::http::HeaderMap,
    pub query: Option<String>,
}

impl Ctx {
    pub fn from_request(req: &Request) -> Self {
        Self {
            user: mw::session::current(req),
            csrf: mw::csrf::current(req),
            flash: mw::flash::current(req),
            headers: req.headers().clone(),
            query: req.uri().query().map(str::to_string),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Ctx {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _s: &S) -> Result<Self, Self::Rejection> {
        Ok(Ctx {
            user: parts.extensions.get::<mw::session::User>().cloned(),
            csrf: parts
                .extensions
                .get::<mw::csrf::CsrfToken>()
                .map(|t| t.0.clone())
                .unwrap_or_default(),
            flash: parts.extensions.get::<mw::flash::Flash>().cloned(),
            headers: parts.headers.clone(),
            query: parts.uri.query().map(str::to_string),
        })
    }
}

/// Single router (mirrors fondasi routes.go): used by main + tests.
/// Two groups: `machine` (health/static/public/well-known — no HTML, no forms,
/// no session, minimal security headers) and `html` (everything else,
/// full stack: flash + session + CSRF + full CSP).
pub fn router(state: AppState) -> Router {
    // CSRF: on by default (fail closed). Only env=dev disables it for
    // local curl/HTMX convenience — any other value (prod, staging,
    // typo) gets enforcement.
    let enforce_csrf = state.cfg.env != "dev";
    let rl = mw::ratelimit::RateLimit::new(20).with_trust_proxy(state.cfg.trust_proxy);
    let device_rl = mw::ratelimit::RateLimit::new(30).with_trust_proxy(state.cfg.trust_proxy);
    let mut machine = Router::new()
        .route("/healthz", get(healthz))
        .merge(api::v1_routes())
        .merge(device::machine_routes().route_layer(middleware::from_fn_with_state(device_rl, auth_limit)))
        .route("/events", get(events))
        .route(
            "/public/{*path}",
            get(serve_public).route_layer(middleware::from_fn(mw::security::cache_public)),
        )
        .route(
            "/static/{*path}",
            get(serve_static).route_layer(middleware::from_fn(mw::security::cache_static)),
        )
        .route("/.well-known/security.txt", get(errors::security_txt))
        .route("/favicon.ico", get(favicon))
        .layer(middleware::from_fn(mw::security::security_minimal));
    // Bench harness (ENABLE_BENCH=true only): unauthenticated JSON
    // list/create, same isolation as /healthz. Off by default.
    if std::env::var("ENABLE_BENCH").as_deref() == Ok("true") {
        machine = machine.merge(bench::routes());
    }
    let admin_router = Router::new()
        .route("/admin", get(admin::page))
        .route_layer(middleware::from_fn(require_auth))
        .route_layer(middleware::from_fn(require_role));
    // HTTP->HTTPS redirect first (outermost): plain-HTTP public traffic
    // goes to https:// (only when BASE_URL says the public URL is HTTPS)
    // before any session/flash DB work runs. Machine endpoints above
    // stay HTTP.
    let https_only = state.cfg.base_url.starts_with("https://");
    let html = Router::new()
        .route("/", get(home))
        .merge(auth::routes().route_layer(middleware::from_fn_with_state(
            rl,
            auth_limit,
        )))
        .merge(admin_router)
        .merge(errors::routes())
        .merge(todos::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(notes::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(profile::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(api_keys::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(device::routes().route_layer(middleware::from_fn(require_auth)))
        .layer(middleware::from_fn(mw::flash::load_flash))
        .layer(middleware::from_fn_with_state(state.pool.clone(), mw::session::load_user))
        .layer(middleware::from_fn_with_state(enforce_csrf, mw::csrf::csrf))
        .layer(middleware::from_fn(mw::security::security))
        .layer(middleware::from_fn_with_state(https_only, mw::https::force_https));
    Router::new().merge(machine).merge(html).with_state(state)
}

async fn auth_limit(
    State(rl): State<mw::ratelimit::RateLimit>,
    req: Request,
    next: Next,
) -> Response {
    rl.layer(req, next).await
}

fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "css" => "text/css",
        "js" => "application/javascript",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    }
}

async fn serve_static(State(s): State<AppState>, Path(path): Path<String>) -> impl IntoResponse {
    serve_file(&s.static_dir, path).await
}

async fn serve_public(State(s): State<AppState>, Path(path): Path<String>) -> impl IntoResponse {
    serve_file(&s.public_dir, path).await
}

async fn serve_file(dir: &str, path: String) -> impl IntoResponse {
    // Block path traversal (CWE-22): axum percent-decodes before matching,
    // so `%2e%2e` arrives here as `..`. Reject any `..` segment plus
    // absolute and Windows-style paths before touching the filesystem.
    // Legit asset names are bare filenames, so this never false-positives.
    let traversal = path.starts_with('/') || path.contains('\\') || path.split('/').any(|seg| seg == "..");
    if traversal {
        // Explicit no-store: the cache_static layer keys off the URL hash
        // alone, so without this a hashed-looking miss would be served
        // `immutable` — permanently poisoning edge caches with a 404.
        return (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")], "not found").into_response();
    }
    let name = crate::assets::file(&path);
    let full = format!("{}/{}", dir.trim_end_matches('/'), name);
    match tokio::fs::read(&full).await {
        Ok(b) => ([(header::CONTENT_TYPE, mime_for(&full))], b).into_response(),
        // Same poison-404 guard as the traversal branch (hashed URL, missing file).
        Err(_) => (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")], "not found").into_response(),
    }
}

/// Percent-decode a query value (`%XX`, `+` = space). Malformed escapes
/// stay literal; invalid UTF-8 is lossy-replaced (never panics).
pub(crate) fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b[i]);
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode a string for use as ONE query value (keeps `/` so
/// paths stay readable in logs; encodes `?&=+%` and everything unsafe).
pub(crate) fn pct_encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decoded value of `key` in a raw query string ("" when absent).
pub(crate) fn query_param(query: &str, key: &str) -> String {
    for pair in query.split('&') {
        let mut kv = pair.splitn(2, '=');
        if kv.next() == Some(key) {
            return pct_decode(kv.next().unwrap_or(""));
        }
    }
    String::new()
}

/// `/login?next=<target>` — the target is re-validated by
/// `auth::safe_next` after login, so encoding alone is not the guard.
pub(crate) fn login_url_with_next(target: &str) -> String {
    format!("/login?next={}", pct_encode_query_value(target))
}

async fn require_auth(req: Request, next: middleware::Next) -> impl IntoResponse {
    if req.extensions().get::<mw::session::User>().is_some() {
        next.run(req).await
    } else {
        // Bounce to login with a return URL (e.g. /device?code=XXXX) so
        // the user lands back here after signing in. The path+query is
        // percent-encoded into one `next` value; safe_next re-checks it.
        let uri = req.uri();
        let target = match uri.query() {
            Some(q) => format!("{}?{}", uri.path(), q),
            None => uri.path().to_string(),
        };
        let loc = login_url_with_next(&target);
        (StatusCode::SEE_OTHER, [(axum::http::header::LOCATION, loc)], String::new()).into_response()
    }
}

/// Mirrors Go `middleware.RequireRole("admin")`: anon -> login, non-admin -> 403.
async fn require_role(req: Request, next: middleware::Next) -> impl IntoResponse {
    match req.extensions().get::<mw::session::User>() {
        None => {
            let uri = req.uri();
            let target = match uri.query() {
                Some(q) => format!("{}?{}", uri.path(), q),
                None => uri.path().to_string(),
            };
            let loc = login_url_with_next(&target);
            (StatusCode::SEE_OTHER, [(axum::http::header::LOCATION, loc)], String::new()).into_response()
        }
        Some(u) if !u.is_admin() => (StatusCode::FORBIDDEN, "forbidden").into_response(),
        _ => next.run(req).await.into_response(),
    }
}

// Browsers request /favicon.ico unprompted on every fresh visit. Serve the
// hashed favicon (immutable, like Go) instead of a full-stack 404 page.
// Fixed filename — no user input, so no traversal check needed.
async fn favicon(State(s): State<AppState>) -> impl IntoResponse {
    let full = format!("{}/{}", s.static_dir.trim_end_matches('/'), crate::assets::file("favicon.svg"));
    match tokio::fs::read(&full).await {
        Ok(b) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            b,
        )
            .into_response(),
        // Same poison-404 guard as serve_static (hashed URL, missing file).
        Err(_) => (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")], "not found").into_response(),
    }
}

async fn home(axum::extract::State(s): axum::extract::State<AppState>, req: Request) -> impl IntoResponse {
    let ctx = templates::Ctx {
        title: "home",
        desc: "Rust starter: axum, SQLite, askama.",
        user: display_user(&req),
        csrf: mw::csrf::current(&req),
        flash: mw::flash::current(&req),
    };
    let (todo_count, note_count) = match mw::session::current(&req) {
        Some(u) => {
            let pool = s.pool.clone();
            let uid = u.id;
            db::blocking(&pool, move |c| {
                let todos = db::todos::count(c, uid)?;
                let notes = db::notes::count(c, uid)?;
                Ok::<_, rusqlite::Error>((todos, notes))
            })
            .await
            .unwrap_or((0, 0))
        }
        None => (0, 0),
    };
    let body = templates::HomeT { user: ctx.user.clone(), todo_count, note_count }.to_string();
    Html(templates::page(&ctx, body))
}

async fn healthz(axum::extract::State(s): axum::extract::State<AppState>, req: Request) -> impl IntoResponse {
    if db::ping(&s.pool).await.is_err() {
        if wants_json(req.uri().query(), req.headers()) {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                [(header::CONTENT_TYPE, "application/json")],
                "{\"status\":\"unhealthy\",\"error\":\"db ping failed\"}".to_string(),
            )
                .into_response();
        }
        return (StatusCode::SERVICE_UNAVAILABLE, "unhealthy").into_response();
    }
    if wants_json(req.uri().query(), req.headers()) {
        let mut body = format!("{{\"status\":\"ok\",\"env\":{:?},\"uptime\":{:?}", s.cfg.env, uptime(&s));
        let pool = s.pool.clone();
        if let Ok(n) = db::blocking(&pool, |c| db::jobs::count(c)).await {
            body.push_str(&format!(",\"queue_depth\":{n}"));
        }
        body.push('}');
        return ([(header::CONTENT_TYPE, "application/json")], body).into_response();
    }
    (StatusCode::OK, "ok").into_response()
}

/// JSON when `?format=json` or `Accept: application/json` (mirrors Go wantsJSON).
pub(crate) fn wants_json(query: Option<&str>, headers: &axum::http::HeaderMap) -> bool {
    if query.is_some_and(|q| {
        q.split('&').any(|p| {
            let mut kv = p.splitn(2, '=');
            kv.next() == Some("format") && kv.next() == Some("json")
        })
    }) {
        return true;
    }
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|part| part.trim().split(';').next().unwrap_or("").trim() == "application/json")
}

/// JSON envelope (mirrors Go writeJSON): status + application/json body.
pub(crate) fn json(status: StatusCode, v: serde_json::Value) -> impl IntoResponse {
    (status, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
}

/// Truncated-second uptime like Go (`1m2s`, never sub-second noise).
fn uptime(s: &AppState) -> String {
    fmt_uptime(s.started_at.elapsed().as_secs())
}

fn fmt_uptime(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{}s", secs / 60, secs % 60)
    } else {
        format!("{}h{}m{}s", secs / 3600, (secs % 3600) / 60, secs % 60)
    }
}

/// Payload for one SSE `health` event (also unit-tested directly).
async fn health_payload(s: &AppState) -> String {
    let pool = s.pool.clone();
    let depth = db::blocking(&pool, |c| db::jobs::count(c)).await.unwrap_or(-1);
    format!("{{\"uptime\":{:?},\"queue_depth\":{depth}}}", uptime(s))
}

/// Lightweight stats stream: first event immediate, then every 5s
/// (mirrors Go Events). Plain EventSource, no HTMX extension needed.
async fn events(State(s): State<AppState>) -> impl IntoResponse {
    let first =
        axum::response::sse::Event::default().event("health").data(health_payload(&s).await);
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let s2 = s.clone();
    tokio::spawn(async move {
        if tx.send(Ok::<_, std::convert::Infallible>(first)).await.is_err() {
            return;
        }
        let mut t = tokio::time::interval(std::time::Duration::from_secs(5));
        t.tick().await; // consume the immediate tick; loop ticks every 5s after
        loop {
            t.tick().await;
            let ev =
                axum::response::sse::Event::default().event("health").data(health_payload(&s2).await);
            if tx.send(Ok(ev)).await.is_err() {
                return;
            }
        }
    });
    let mut resp = axum::response::Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx))
        .into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    resp.headers_mut().insert("x-accel-buffering", "no".parse().unwrap());
    resp
}

#[cfg(test)]
mod tests {
    use super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn home_anon() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/").await;
        assert!(s == StatusCode::OK && b.contains("Ship your first"), "{b}");
        assert!(b.contains("/login"), "{b}");
    }

    #[tokio::test]
    async fn home_logged_in() {
        let mut t = testsupport::T::login("home@t.id").await;
        let (s, b) = t.get("/").await;
        assert!(s == StatusCode::OK && b.contains("you are signed in as") && b.contains("home@t.id"), "{b}");
    }

    #[tokio::test]
    async fn healthz_ok() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/healthz").await;
        assert!(s == StatusCode::OK && b == "ok", "{b}");
    }

    #[tokio::test]
    async fn health_json_has_queue_depth() {
        let mut t = testsupport::T::new(true);
        // ?format=json
        let (s, h, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h.get("content-type").unwrap(), "application/json");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["status"], "ok");
        assert!(v.get("queue_depth").is_some(), "health must include queue_depth, got {b}");
        // Accept: application/json (raw request with header)
        use axum::http::{HeaderValue, Request, header};
        use tower::ServiceExt;
        let req = Request::builder()
            .uri("/healthz")
            .header(header::ACCEPT, HeaderValue::from_static("application/json; charset=utf-8"))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = t.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("queue_depth").is_some(), "accept json must include queue_depth");
    }

    #[tokio::test]
    async fn health_payload_carries_stats() {
        let t = testsupport::T::new(true);
        let p = super::health_payload(&t.state).await;
        assert!(p.contains("queue_depth"), "{p}");
        assert!(p.contains("uptime"), "{p}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn events_first_send_failure_returns() {
        // drop the stream immediately: the first send fails, handler returns
        use axum::http::Request;
        use tower::ServiceExt;
        let t = testsupport::T::new(true);
        let req = Request::builder().uri("/events").body(axum::body::Body::empty()).unwrap();
        let resp = t.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        drop(resp.into_body());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn events_second_send_failure_returns() {
        // read the first frame, then drop: the 5s tick send fails
        use axum::http::Request;
        use tower::ServiceExt;
        use http_body_util::BodyExt;
        let t = testsupport::T::new(true);
        let req = Request::builder().uri("/events").body(axum::body::Body::empty()).unwrap();
        let resp = t.app.clone().oneshot(req).await.unwrap();
        let mut body = resp.into_body();
        let f = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame())
            .await
            .expect("first frame")
            .expect("stream open")
            .expect("decodable");
        assert!(String::from_utf8_lossy(&f.into_data().expect("data")).contains("queue_depth"));
        drop(body);
        tokio::time::sleep(std::time::Duration::from_millis(6100)).await;
    }

    #[tokio::test]
    async fn events_stream_first_event() {
        use axum::http::Request;
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let t = testsupport::T::new(true);
        let req = Request::builder().uri("/events").body(axum::body::Body::empty()).unwrap();
        let resp = t.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()["content-type"], "text/event-stream");
        // first frame arrives immediately and carries the stats payload
        let mut body = resp.into_body();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame())
            .await
            .expect("first SSE event must be immediate")
            .expect("stream must not end")
            .expect("frame must decode");
        let bytes = frame.into_data().expect("data frame");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("event: health"), "{text}");
        assert!(text.contains("queue_depth"), "{text}");
    }

    #[tokio::test]
    async fn theme_toggle_present() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/").await;
        assert_eq!(s, StatusCode::OK);
        for want in ["theme.js", "id=\"theme-toggle\"", "aria-label=\"toggle dark mode\""] {
            assert!(b.contains(want), "home must contain {want}");
        }
    }

    #[tokio::test]
    async fn forms_use_novalidate() {
        // Native browser bubbles would shadow our designed server-side
        // per-field errors — forms must opt out (novalidate).
        let mut t = testsupport::T::new(true);
        for uri in ["/register", "/login", "/forgot", "/reset?token=x", "/verify-resend"] {
            let (s, b) = t.get(uri).await;
            assert!(s == StatusCode::OK && b.contains("novalidate"), "{uri}: {b}");
        }
    }

    #[tokio::test]
    async fn nav_underline_marks_current_page() {
        let mut t = testsupport::T::login("nav@t.id").await;
        let (s, b) = t.get("/todos").await;
        assert_eq!(s, StatusCode::OK);
        assert!(b.contains("<a href=\"/todos\" aria-current=\"page\""), "{b}");
        assert!(!b.contains("<a href=\"/notes\" aria-current"), "{b}");
        let (s, b) = t.get("/notes").await;
        assert_eq!(s, StatusCode::OK);
        assert!(b.contains("<a href=\"/notes\" aria-current=\"page\""), "{b}");
    }

    #[tokio::test]
    async fn static_hit_and_miss() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/static/app.js").await;
        assert!(s == StatusCode::OK && b == "x", "{b}");
        let (s, b) = t.get("/static/does-not-exist.css").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(b.contains("not found"), "{b}");
        // Misses are never cacheable — even hashed-looking ones, or the
        // edge would store the 404 for a year (poison-404 regression).
        let (_, h, _) = t.get_full("/static/does-not-exist.abc12345.css").await;
        assert_eq!(h.get("cache-control").unwrap(), "no-store");
    }

    #[tokio::test]
    async fn static_traversal_blocked() {
        // CWE-22: encoded `..` must not escape the static dir (regression:
        // /static/%2e%2e/Cargo.toml once returned 200 with file contents).
        // canary.txt lives ONLY in the parent of the static dir.
        let mut t = testsupport::T::new(true);
        let parent = std::path::Path::new(&t.state.static_dir).parent().unwrap().to_path_buf();
        std::fs::write(parent.join("canary.txt"), "CANARY").unwrap();
        for uri in [
            "/static/%2e%2e/canary.txt",
            "/static/%2E%2E/canary.txt",
            "/static/%2e%2e/%2e%2e/canary.txt",
            "/static/..%2fcanary.txt",
        ] {
            let (s, b) = t.get(uri).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
            assert!(!b.contains("CANARY"), "{uri} escaped the static dir: {b}");
        }
        // Legit files still serve.
        let (s, b) = t.get("/static/app.js").await;
        assert!(s == StatusCode::OK && b == "x", "{b}");
    }

    #[tokio::test]
    async fn public_brand_assets_shared_cached() {
        // /public/* serves the same dir as /static/* but for plain unhashed
        // feature images (og-image, thumbnails): bounded 1-day shared cache
        // (browser + Cloudflare HIT) instead of immutable; misses stay
        // no-store via serve_static so a missing file never poisons the edge.
        let mut t = testsupport::T::new(true);
        std::fs::write(std::path::Path::new(&t.state.public_dir).join("og-image.webp"), "x").unwrap();
        let (s, h, _) = t.get_full("/public/og-image.webp").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h.get("content-type").unwrap(), "image/webp");
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=86400");
        assert!(h.get("content-security-policy").is_none());
        assert!(h.get("set-cookie").is_none());
        let (s, h, _) = t.get_full("/public/does-not-exist.png").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(h.get("cache-control").unwrap(), "no-store");
    }

    #[tokio::test]
    async fn cache_contract_machine_vs_html() {
        let mut t = testsupport::T::new(true);
        // HTML pages: full CSP + private, no-store (personalized + CSRF forms).
        let (s, h, _) = t.get_full("/").await;
        assert_eq!(s, StatusCode::OK);
        assert!(h.get("content-security-policy").is_some(), "HTML must carry CSP");
        assert_eq!(h.get("cache-control").unwrap(), "private, no-store");
        // Machine endpoints: minimal headers, no cookies, no CSP.
        for uri in ["/healthz", "/.well-known/security.txt", "/static/app.js", "/favicon.ico"] {
            let (s, h, _) = t.get_full(uri).await;
            assert_eq!(s, StatusCode::OK, "{uri}");
            assert!(h.get("content-security-policy").is_none(), "{uri} must not carry CSP");
            assert!(h.get("set-cookie").is_none(), "{uri} must not set cookies");
        }
        // Truly static bytes may be shared-cached; health checks must not.
        let (_, h, _) = t.get_full("/.well-known/security.txt").await;
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=3600");
        let (_, h, _) = t.get_full("/healthz").await;
        assert!(h.get("cache-control").is_none(), "healthz must not declare cacheability");
        // Favicon: hashed bytes served immutable (mirrors Go's /favicon.ico).
        let (s, h, b) = t.get_full("/favicon.ico").await;
        assert_eq!(s, StatusCode::OK);
        assert!(b.contains("<svg"), "favicon body");
        assert_eq!(h.get("cache-control").unwrap(), "public, max-age=31536000, immutable");
    }

    #[test]
    fn mime_for_all() {
        assert_eq!(super::mime_for("a.css"), "text/css");
        assert_eq!(super::mime_for("a.js"), "application/javascript");
        assert_eq!(super::mime_for("a.svg"), "image/svg+xml");
        assert_eq!(super::mime_for("a.png"), "image/png");
        assert_eq!(super::mime_for("a.jpg"), "image/jpeg");
        assert_eq!(super::mime_for("a.jpeg"), "image/jpeg");
        assert_eq!(super::mime_for("a.webp"), "image/webp");
        assert_eq!(super::mime_for("a.ico"), "image/x-icon");
        assert_eq!(super::mime_for("a.woff2"), "font/woff2");
        assert_eq!(super::mime_for("a.woff"), "font/woff");
        assert_eq!(super::mime_for("a.bin"), "application/octet-stream");
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::{fmt_uptime, testsupport, wants_json};
    use axum::http::{HeaderMap, StatusCode};

    #[test]
    fn fmt_uptime_boundaries() {
        assert_eq!(fmt_uptime(0), "0s");
        assert_eq!(fmt_uptime(59), "59s");
        assert_eq!(fmt_uptime(61), "1m1s");
        assert_eq!(fmt_uptime(3599), "59m59s");
        assert_eq!(fmt_uptime(3600), "1h0m0s");
        assert_eq!(fmt_uptime(3661), "1h1m1s");
    }

    #[test]
    fn wants_json_matrix() {
        assert!(wants_json(Some("format=json"), &HeaderMap::new()));
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::ACCEPT, "application/json".parse().unwrap());
        assert!(wants_json(None, &h));
        assert!(!wants_json(None, &HeaderMap::new()));
        let mut h2 = HeaderMap::new();
        h2.insert(axum::http::header::ACCEPT, "text/html".parse().unwrap());
        assert!(!wants_json(None, &h2));
    }

    #[tokio::test]
    async fn healthz_broken_db_is_503() {
        let t0 = testsupport::T::new(true);
        let mut state = t0.state.clone();
        let manager =
            r2d2_sqlite::SqliteConnectionManager::file("/proc/definitely-not-here-12345/x.db");
        // min_idle(0): stay lazy so build succeeds; the first checkout fails instead.
        // connection_timeout tiny: r2d2 defaults to 30s of retrying a dead DB.
        state.pool = crate::db::Pool::from_raw(
            r2d2::Pool::builder()
                .max_size(1)
                .min_idle(Some(0))
                .connection_timeout(std::time::Duration::from_millis(100))
                .build(manager)
                .unwrap(),
        );
        let mut t = testsupport::T::anon(&state);
        let (s, b) = t.get("/healthz").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(b, "unhealthy");
        let (s, _, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert!(b.contains("db ping failed"), "{b}");
    }

    #[tokio::test]
    async fn health_json_without_jobs_table_has_no_queue_depth() {
        let t0 = testsupport::T::new(true);
        let pool = t0.state.pool.clone();
        crate::db::blocking(&pool, |c| c.execute_batch("DROP TABLE jobs")).await.unwrap();
        let mut t = testsupport::T::anon(&t0.state);
        let (s, b) = t.get_json("/healthz").await;
        assert_eq!(s, StatusCode::OK);
        assert!(!b.contains("queue_depth"), "{b}");
    }

    #[tokio::test]
    async fn healthz_started_at_uptime() {
        let t0 = testsupport::T::new(true);
        let mut state = t0.state.clone();
        state.started_at = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(90))
            .unwrap_or_else(std::time::Instant::now);
        let mut t = testsupport::T::anon(&state);
        let (s, h, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h.get("content-type").unwrap(), "application/json");
        assert!(b.contains("1m30s"), "{b}");
    }

    #[tokio::test]
    async fn favicon_missing_is_404() {
        let t0 = testsupport::T::new(true);
        let mut state = t0.state.clone();
        let empty = tempfile::tempdir().unwrap();
        state.static_dir = empty.path().to_str().unwrap().to_string();
        let mut t = testsupport::T::anon(&state);
        let (s, _) = t.get("/favicon.ico").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }



}
