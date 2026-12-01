pub mod auth;
pub mod todos;
pub mod notes;
#[cfg(test)]
pub mod testsupport;

use std::convert::Infallible;
use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRequestParts, Request},
    http::{StatusCode, request::Parts},
    middleware,
    response::{Html, IntoResponse},
    routing::get,
};

use crate::{config::Config, db, mail, middleware as mw, templates};

#[derive(Clone)]
pub struct AppState {
    pub pool: db::Pool,
    pub cfg: Arc<Config>,
    pub mail: Arc<dyn mail::Sender>,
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
        (Self { pool, cfg: Arc::new(cfg), mail }, dir)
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

pub fn user_email(req: &Request) -> Option<String> {
    mw::session::current(req).map(|u| u.email)
}

/// Ctx: ringkasan request untuk handler (tanpa body — aman digabung Form).
/// User/CSRF/flash diisi middleware; headers untuk cookie + TLS detection.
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

/// Router tunggal (mirror fondasi routes.go): dipakai main + test.
pub fn router(state: AppState) -> Router {
    let enforce_csrf = state.cfg.env == "prod";
    Router::new()
        .route("/healthz", get(healthz))
        .route("/", get(home))
        .merge(auth::routes())
        .merge(todos::routes().route_layer(middleware::from_fn(require_auth)))
        .merge(notes::routes().route_layer(middleware::from_fn(require_auth)))
        .layer(middleware::from_fn(mw::flash::load_flash))
        .layer(middleware::from_fn_with_state(state.pool.clone(), mw::session::load_user))
        .layer(middleware::from_fn_with_state(enforce_csrf, mw::csrf::csrf))
        .with_state(state)
}

async fn require_auth(req: Request, next: middleware::Next) -> impl IntoResponse {
    if req.extensions().get::<mw::session::User>().is_some() {
        next.run(req).await
    } else {
        (StatusCode::SEE_OTHER, [(axum::http::header::LOCATION, "/login")], String::new()).into_response()
    }
}

async fn home(req: Request) -> impl IntoResponse {
    let ctx = templates::Ctx {
        title: "home",
        desc: "Rust starter: axum, SQLite, askama.",
        user: user_email(&req),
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
