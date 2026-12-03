pub mod auth;
pub mod errors;
pub mod todos;
pub mod notes;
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
        cfg.email_driver = "log".into();
        cfg.require_email_verification = verify;
        let mail: Arc<dyn mail::Sender> = new_log_sender();
        let tmp_static = dir.path().join("static");
        std::fs::create_dir_all(&tmp_static).unwrap();
        std::fs::write(tmp_static.join("app.js"), "x").unwrap();
        std::fs::write(tmp_static.join("favicon.svg"), "<svg/>").unwrap();
        (Self { pool, cfg: Arc::new(cfg), mail, static_dir: tmp_static.to_str().unwrap().to_string() }, dir)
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

pub fn display_user(req: &Request) -> Option<crate::templates::DisplayUser> {
    mw::session::current(req).map(|u| crate::templates::DisplayUser::new(u.display()))
}

/// Ctx: per-request summary for handlers (no body — safe to combine with Form).
/// User/CSRF/flash come from middleware; headers are for cookies + TLS detection.
pub struct Ctx {
    pub user: Option<mw::session::User>,
    pub csrf: String,
    pub flash: Option<mw::flash::Flash>,
    pub headers: axum::http::HeaderMap,
}

impl Ctx {
    pub fn from_request(req: &Request) -> Self {
        Self {
            user: mw::session::current(req),
            csrf: mw::csrf::current(req),
            flash: mw::flash::current(req),
            headers: req.headers().clone(),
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
        })
    }
}

/// Single router (mirrors fondasi routes.go): used by main + tests.
/// Two groups: `machine` (health/static/well-known — no HTML, no forms,
/// no session, minimal security headers) and `html` (everything else,
/// full stack: flash + session + CSRF + full CSP).
pub fn router(state: AppState) -> Router {
    let enforce_csrf = state.cfg.env == "prod";
    let rl = mw::ratelimit::RateLimit::new(20).with_trust_proxy(state.cfg.trust_proxy);
    let machine = Router::new()
        .route("/healthz", get(healthz))
        .route(
            "/static/{*path}",
            get(serve_static).route_layer(middleware::from_fn(mw::security::cache_static)),
        )
        .route("/.well-known/security.txt", get(errors::security_txt))
        .route("/favicon.ico", get(favicon))
        .layer(middleware::from_fn(mw::security::security_minimal));
    let html = Router::new()
        .route("/", get(home))
        .merge(auth::routes().route_layer(middleware::from_fn_with_state(
            rl,
            auth_limit,
        )))
        .merge(errors::routes())
        .merge(todos::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(notes::routes().route_layer(middleware::from_fn(require_auth)))
        .layer(middleware::from_fn(mw::flash::load_flash))
        .layer(middleware::from_fn_with_state(state.pool.clone(), mw::session::load_user))
        .layer(middleware::from_fn_with_state(enforce_csrf, mw::csrf::csrf))
        .layer(middleware::from_fn(mw::security::security));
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
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    }
}

async fn serve_static(State(s): State<AppState>, Path(path): Path<String>) -> impl IntoResponse {
    // Block path traversal (CWE-22): axum percent-decodes before matching,
    // so `%2e%2e` arrives here as `..`. Reject any `..` segment plus
    // absolute and Windows-style paths before touching the filesystem.
    // Legit asset names are bare filenames, so this never false-positives.
    let traversal = path.starts_with('/') || path.contains('\\') || path.split('/').any(|seg| seg == "..");
    if traversal {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let name = crate::assets::file(&path);
    let full = format!("{}/{}", s.static_dir.trim_end_matches('/'), name);
    match tokio::fs::read(&full).await {
        Ok(b) => ([(header::CONTENT_TYPE, mime_for(&full))], b).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn require_auth(req: Request, next: middleware::Next) -> impl IntoResponse {
    if req.extensions().get::<mw::session::User>().is_some() {
        next.run(req).await
    } else {
        (StatusCode::SEE_OTHER, [(axum::http::header::LOCATION, "/login")], String::new()).into_response()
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
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn home(req: Request) -> impl IntoResponse {
    let ctx = templates::Ctx {
        title: "home",
        desc: "Rust starter: axum, SQLite, askama.",
        user: display_user(&req),
        csrf: mw::csrf::current(&req),
        flash: mw::flash::current(&req),
    };
    let body = templates::HomeT { user: ctx.user.clone(), csrf: ctx.csrf.clone() }.to_string();
    Html(templates::page(&ctx, body))
}

async fn healthz(axum::extract::State(s): axum::extract::State<AppState>) -> impl IntoResponse {
    match db::ping(&s.pool).await {
        Ok(()) => (StatusCode::OK, "ok").into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "unhealthy").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn home_anon() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/").await;
        assert!(s == StatusCode::OK && b.contains("fondasi starter"), "{b}");
        assert!(b.contains("/login"), "{b}");
    }

    #[tokio::test]
    async fn home_logged_in() {
        let mut t = testsupport::T::login("home@t.id").await;
        let (s, b) = t.get("/").await;
        assert!(s == StatusCode::OK && b.contains("Logged in as") && b.contains("home@t.id"), "{b}");
    }

    #[tokio::test]
    async fn healthz_ok() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/healthz").await;
        assert!(s == StatusCode::OK && b == "ok", "{b}");
    }

    #[tokio::test]
    async fn static_hit_and_miss() {
        let mut t = testsupport::T::new(true);
        let (s, b) = t.get("/static/app.js").await;
        assert!(s == StatusCode::OK && b == "x", "{b}");
        let (s, b) = t.get("/static/does-not-exist.css").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(b.contains("not found"), "{b}");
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
        assert_eq!(super::mime_for("a.ico"), "image/x-icon");
        assert_eq!(super::mime_for("a.woff2"), "font/woff2");
        assert_eq!(super::mime_for("a.woff"), "font/woff");
        assert_eq!(super::mime_for("a.bin"), "application/octet-stream");
    }
}
