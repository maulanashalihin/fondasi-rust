pub mod admin;
pub mod api;
pub mod api_keys;
pub mod auth;
pub mod bench;
pub mod device;
pub mod errors;
pub mod notes;
pub mod profile;
pub mod todos;
#[cfg(test)]
pub mod testsupport;

use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use ntex::http::{header, HeaderMap, StatusCode};
use ntex::service::fn_service_st;
use ntex::web::{
    self, middleware::from_fn, App, DefaultError, HttpRequest, HttpResponse, WebError, WebRequest,
};

use crate::{config::Config, db, mail, middleware as mw, templates};

// ---------------------------------------------------------------------------
// State: Shared (process-wide, Arc) + WorkerState (per ntex worker thread,
// holding that worker's read connection). Deref makes `s.cfg`, `s.pool`
// etc. read exactly like the old axum AppState.
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Shared {
    pub pool: db::Pool,
    pub cfg: Arc<Config>,
    pub mail: Arc<dyn mail::Sender>,
    pub static_dir: String,
    /// Hand-placed images served as-is via /public (og-image, thumbnails).
    pub public_dir: String,
    /// Route rate limiters (auth 20/min, device 30/min).
    pub auth_rl: mw::ratelimit::RateLimit,
    pub device_rl: mw::ratelimit::RateLimit,
    /// Boot time for /healthz uptime. Zero-ish in tests (Instant::now at setup).
    pub started_at: std::time::Instant,
}

impl Shared {
    pub fn rate_limiters(
        trust_proxy: bool,
    ) -> (mw::ratelimit::RateLimit, mw::ratelimit::RateLimit) {
        (
            mw::ratelimit::RateLimit::new(20).with_trust_proxy(trust_proxy),
            mw::ratelimit::RateLimit::new(30).with_trust_proxy(trust_proxy),
        )
    }
}

/// Per-worker state handed to every handler/filter/middleware service.
/// `read` is this worker's own SQLite read connection (`query_only`);
/// `Rc` is sound because ntex state never leaves its worker thread.
#[derive(Clone)]
pub struct WorkerState {
    pub shared: Arc<Shared>,
    read: Option<Rc<rusqlite::Connection>>,
}

impl Deref for WorkerState {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.shared
    }
}

impl web::State for WorkerState {
    type Error = DefaultError;
}

impl WorkerState {
    pub fn new(shared: Arc<Shared>) -> Self {
        let read = shared.pool.read_conn().ok().map(Rc::new);
        Self { shared, read }
    }

    /// This worker's read connection, when the DB is reachable.
    pub fn read_conn(&self) -> Option<&rusqlite::Connection> {
        self.read.as_deref()
    }

    /// Inline read on this worker's connection (slow-query logged).
    /// Replaces the old `db::blocking(pool, ..).await` spawn_blocking hop.
    pub fn read<T, E>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, E>,
    ) -> Result<T, String>
    where
        E: std::fmt::Display,
    {
        match &self.read {
            Some(conn) => db::query(conn, f),
            None => Err("db unavailable".to_string()),
        }
    }
}

#[cfg(test)]
impl Shared {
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
        let (auth_rl, device_rl) = Self::rate_limiters(cfg.trust_proxy);
        (
            Self {
                pool,
                cfg: Arc::new(cfg),
                mail,
                static_dir: tmp_static.to_str().unwrap().to_string(),
                public_dir: tmp_public.to_str().unwrap().to_string(),
                auth_rl,
                device_rl,
                started_at: std::time::Instant::now(),
            },
            dir,
        )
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
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn display_user(req: &HttpRequest) -> Option<crate::templates::DisplayUser> {
    req.extensions()
        .get::<mw::session::User>()
        .map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin()))
}

/// Ctx: per-request summary for handlers (no body — safe to combine with
/// Form). User/CSRF/flash come from filters (request extensions);
/// headers are for cookies + TLS detection. `query` is the raw query
/// string (for `?format=json` detection).
pub struct Ctx {
    pub user: Option<mw::session::User>,
    pub csrf: String,
    pub flash: Option<mw::flash::Flash>,
    pub headers: HeaderMap,
    pub query: Option<String>,
}

impl Ctx {
    pub fn from_request(req: &HttpRequest) -> Self {
        let qs = req.query_string();
        Self {
            user: req.extensions().get::<mw::session::User>().cloned(),
            csrf: mw::csrf::current(req),
            flash: req.extensions().get::<mw::flash::Flash>().cloned(),
            headers: req.headers().clone(),
            query: if qs.is_empty() {
                None
            } else {
                Some(qs.to_string())
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Response helpers (the axum IntoResponse tuple vocabulary, ntex edition)
// ---------------------------------------------------------------------------

pub fn html<B: Into<ntex::http::body::Body>>(body: B) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(body)
}

pub fn text_status<B: Into<ntex::http::body::Body>>(
    status: StatusCode,
    body: B,
) -> HttpResponse {
    HttpResponse::Ok().status(status).body(body)
}

pub fn redirect_to(status: StatusCode, location: &str) -> HttpResponse {
    HttpResponse::Ok()
        .status(status)
        .header(header::LOCATION, location)
        .body(ntex::util::Bytes::new())
}

/// Build a response from an accumulated HeaderMap (Set-Cookie appends,
/// everything else inserts) — the old axum `(status, headers, body)`
/// tuple shape, for handlers that accumulate cookies/flash dynamically.
pub fn with_headers(status: StatusCode, headers: HeaderMap, body: String) -> HttpResponse {
    let mut r = HttpResponse::Ok().status(status).body(body);
    for (k, v) in headers.iter() {
        if *k == header::SET_COOKIE {
            r.headers_mut().append(k.clone(), v.clone());
        } else {
            r.headers_mut().insert(k.clone(), v.clone());
        }
    }
    r
}

/// Machine-group path predicate (mirrors the axum `machine` Router):
/// /healthz, /events, REST API v1 (+ device), bench harness, static/
/// public, security.txt, favicon. Everything else is the HTML group
/// (session, flash, CSRF, full CSP).
pub fn is_machine_path(path: &str) -> bool {
    path == "/healthz"
        || path == "/events"
        || path == "/favicon.ico"
        || path == "/.well-known/security.txt"
        || path.starts_with("/api/v1/")
        || path.starts_with("/static/")
        || path.starts_with("/public/")
        || path.starts_with("/bench/")
}

/// Auth-route path set carrying the 20/min rate limit (auth group).
fn is_auth_path(path: &str) -> bool {
    matches!(
        path,
        "/register" | "/login" | "/logout" | "/forgot" | "/reset" | "/verify" | "/verify-resend"
    ) || path == "/auth/google"
        || path.starts_with("/auth/google/")
}

/// HTML paths behind require_auth (mirrors the axum route_layers).
fn is_authed_path(path: &str) -> bool {
    matches!(
        path,
        "/admin" | "/device" | "/device/approve" | "/device/deny" | "/profile"
            | "/profile/password"
    ) || path.starts_with("/todos/")
        || path == "/todos"
        || path.starts_with("/notes/")
        || path == "/notes"
        || path.starts_with("/settings/api-keys")
}

// ---------------------------------------------------------------------------
// Filter-chain errors (https / csrf / guards), rendered as responses.
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum FlowError {
    /// (status, location)
    Redirect(StatusCode, String),
    Forbidden,
    TooManyRequests,
    CsrfFail,
}

impl std::fmt::Display for FlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for FlowError {}

impl web::WebResponseError<WorkerState, DefaultError> for FlowError {
    fn error_response(&self, _st: &WorkerState) -> HttpResponse {
        match self {
            FlowError::Redirect(status, loc) => redirect_to(*status, loc),
            FlowError::Forbidden => text_status(StatusCode::FORBIDDEN, "forbidden"),
            FlowError::TooManyRequests => HttpResponse::Ok()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("Retry-After", "60")
                .body("too many requests"),
            FlowError::CsrfFail => text_status(StatusCode::BAD_REQUEST, "csrf fail"),
        }
    }
}

// ---------------------------------------------------------------------------
// Filters (inbound, registration order): https -> session -> flash ->
// csrf -> guards. All keep request state `()`; data travels in extensions.
// ---------------------------------------------------------------------------

async fn https_filter(
    st: &WorkerState,
    req: WebRequest<()>,
) -> Result<WebRequest<()>, WebError<WorkerState, DefaultError>> {
    if is_machine_path(req.path()) {
        return Ok(req);
    }
    let enabled = st.cfg.base_url.starts_with("https://");
    let pq = match req.query_string() {
        q if !q.is_empty() => format!("{}?{}", req.path(), q),
        _ => req.path().to_string(),
    };
    let uri_host = req.uri().host().map(str::to_string);
    match mw::https::redirect_target(enabled, req.headers(), uri_host.as_deref(), &pq) {
        Some(url) => Err(WebError::from_err(FlowError::Redirect(
            StatusCode::TEMPORARY_REDIRECT,
            url,
        ))),
        None => Ok(req),
    }
}

async fn session_filter(
    st: &WorkerState,
    req: WebRequest<()>,
) -> Result<WebRequest<()>, WebError<WorkerState, DefaultError>> {
    if is_machine_path(req.path()) {
        return Ok(req);
    }
    let Some(read) = st.read_conn() else {
        return Ok(req);
    };
    let out = mw::session::load(read, req.headers());
    if let Some(u) = out.user {
        req.extensions_mut().insert(u);
    }
    if let Some(hash) = out.expired_hash {
        let pool = st.pool.clone();
        let _ = db::write(&pool, move |c| db::sessions::delete(c, &hash)).await;
    }
    Ok(req)
}

async fn flash_filter(
    _st: &WorkerState,
    req: WebRequest<()>,
) -> Result<WebRequest<()>, WebError<WorkerState, DefaultError>> {
    if is_machine_path(req.path()) {
        return Ok(req);
    }
    if let Some(f) = mw::flash::parse(req.headers()) {
        req.extensions_mut().insert(f);
    }
    Ok(req)
}

const CSRF_BODY_LIMIT: usize = 1024 * 1024;

async fn csrf_filter(
    st: &WorkerState,
    mut req: WebRequest<()>,
) -> Result<WebRequest<()>, WebError<WorkerState, DefaultError>> {
    if is_machine_path(req.path()) {
        return Ok(req);
    }
    // The cookies middleware runs before filters and mints a token into
    // request extensions when the request carried no cookie, so a token
    // is always present here on the HTML group. Fallbacks keep
    // extensions sane if the middleware is ever bypassed (unit tests).
    let token = req
        .extensions()
        .get::<mw::csrf::CsrfToken>()
        .map(|t| t.0.clone())
        .or_else(|| mw::csrf::token_from(req.headers()))
        .unwrap_or_else(mw::csrf::mint);
    req.extensions_mut()
        .insert(mw::csrf::CsrfToken(token.clone()));

    // CSRF: on by default (fail closed). Only env=dev disables it for
    // local curl/HTMX convenience — any other value (prod, staging,
    // typo) gets enforcement.
    let enforce = st.cfg.env != "dev";
    let mutating = matches!(
        *req.method(),
        ntex::http::Method::POST
            | ntex::http::Method::PUT
            | ntex::http::Method::PATCH
            | ntex::http::Method::DELETE
    );
    if enforce && mutating && !mw::csrf::header_ok(req.headers(), &token) {
        // Read the body to check the form field, then restore it intact.
        let mut payload = req.take_payload();
        let mut bytes = ntex::util::BytesMut::new();
        let mut overflow = false;
        while let Some(chunk) = payload.recv().await {
            let chunk = chunk.map_err(|_| WebError::from_err(FlowError::CsrfFail))?;
            if bytes.len() + chunk.len() > CSRF_BODY_LIMIT {
                overflow = true;
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        if overflow {
            return Err(WebError::from_err(FlowError::CsrfFail));
        }
        let ok = mw::csrf::body_ok(&bytes, &token);
        req.set_payload(ntex::http::Payload::from_stream(
            futures_util::stream::iter(std::iter::once(Ok::<
                ntex::util::Bytes,
                ntex::http::error::PayloadError,
            >(bytes.freeze()))),
        ));
        if !ok {
            return Err(WebError::from_err(FlowError::CsrfFail));
        }
    }
    Ok(req)
}

async fn guards_filter(
    st: &WorkerState,
    req: WebRequest<()>,
) -> Result<WebRequest<()>, WebError<WorkerState, DefaultError>> {
    let path = req.path().to_string();
    let peer = req.peer_addr();

    // require_auth / require_role (admin paths get the role check too).
    if is_authed_path(&path) {
        let user = req.extensions().get::<mw::session::User>().cloned();
        match user {
            None => {
                let target = match req.query_string() {
                    q if !q.is_empty() => format!("{path}?{q}"),
                    _ => path.clone(),
                };
                return Err(WebError::from_err(FlowError::Redirect(
                    StatusCode::SEE_OTHER,
                    login_url_with_next(&target),
                )));
            }
            Some(u) if path.starts_with("/admin") && !u.is_admin() => {
                return Err(WebError::from_err(FlowError::Forbidden))
            }
            _ => {}
        }
    }

    // Route rate limits (same buckets as the axum route_layers).
    let over = if is_auth_path(&path) {
        !st.auth_rl.check(req.headers(), peer)
    } else if path.starts_with("/api/v1/device/") {
        !st.device_rl.check(req.headers(), peer)
    } else {
        false
    };
    if over {
        return Err(WebError::from_err(FlowError::TooManyRequests));
    }
    Ok(req)
}

// ---------------------------------------------------------------------------
// App assembly: middleware (outermost first) + filters + routes.
// ---------------------------------------------------------------------------

pub fn app(
    shared: Shared,
) -> impl ntex::ServiceFactory<
    WorkerState,
    ntex::http::Request,
    Res = ntex::http::Response,
    Error = WebError<WorkerState, DefaultError>,
    InitError = ntex::error::Failure,
> {
    let access_cfg = mw::requestid::AccessLog {
        mode: shared.cfg.access_log,
        trust_proxy: shared.cfg.trust_proxy,
    };
    let app = App::new()
        .filter(fn_service_st(https_filter))
        .filter(fn_service_st(session_filter))
        .filter(fn_service_st(flash_filter))
        .filter(fn_service_st(csrf_filter))
        .filter(fn_service_st(guards_filter))
        // Access log (outermost, mirrors main's axum layer stack).
        .middleware(from_fn(async move |req: WebRequest<()>, next| {
            if access_cfg.mode == mw::requestid::AccessLogMode::Off {
                return next.call(req).await;
            }
            let start = std::time::Instant::now();
            let method = req.method().clone();
            let path = req.path().to_string();
            let peer = req.peer_addr();
            let ip = mw::ip::real_ip(req.headers(), peer, access_cfg.trust_proxy);
            let id = req
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let res = next.call(req).await?;
            let status = res.status().as_u16();
            if mw::requestid::should_log(access_cfg.mode, status) {
                let elapsed_ms = start.elapsed().as_millis() as u64;
                if status >= 500 {
                    if tracing::enabled!(tracing::Level::ERROR) {
                        tracing::error!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms, "request");
                    }
                } else if status >= 400 {
                    if tracing::enabled!(tracing::Level::WARN) {
                        tracing::warn!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms, "request");
                    }
                } else if tracing::enabled!(tracing::Level::INFO) {
                    tracing::info!(request_id = %id, client_ip = %ip, method = %method, path = %path, status, elapsed_ms, "request");
                }
            }
            Ok(res)
        }))
        // Request id: echo or generate.
        .middleware(from_fn(async |req: WebRequest<()>, next| {
            let incoming = req
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let id = mw::requestid::resolve_id(incoming.as_deref());
            let mut res = next.call(req).await?;
            if let Ok(v) = ntex::http::header::HeaderValue::from_str(&id) {
                res.headers_mut()
                    .insert(ntex::http::header::HeaderName::from_static("x-request-id"), v);
            }
            Ok(res)
        }))
        // Cookies (HTML group only): mint CSRF token when the request
        // carried no cookie (it travels in request extensions — ntex
        // request headers cannot be mutated through the pipeline);
        // echo Set-Cookie only when just minted. Also clears a consumed
        // flash cookie on the way out.
        .middleware(from_fn(async |req: WebRequest<()>, next| {
            if is_machine_path(req.path()) {
                return next.call(req).await;
            }
            let cookieless = mw::csrf::token_from(req.headers()).is_none();
            let minted: Option<String> = if cookieless {
                let tok = mw::csrf::mint();
                req.extensions_mut().insert(mw::csrf::CsrfToken(tok.clone()));
                Some(tok)
            } else {
                None
            };
            let flash_present =
                crate::cookies::get(req.headers(), mw::flash::FLASH_COOKIE).is_some();
            let mut res = next.call(req).await?;
            if let Some(t) = &minted {
                if let Ok(v) =
                    ntex::http::header::HeaderValue::from_str(&mw::csrf::cookie_header_value(t))
                {
                    res.headers_mut().append(header::SET_COOKIE, v);
                }
            }
            if flash_present {
                if let Ok(v) =
                    ntex::http::header::HeaderValue::from_str(&mw::flash::clear_header_value())
                {
                    res.headers_mut().append(header::SET_COOKIE, v);
                }
            }
            Ok(res)
        }))
        // Security headers: minimal on machine paths, full CSP stack on HTML.
        .middleware(from_fn(async |req: WebRequest<()>, next| {
            let machine = is_machine_path(req.path());
            let tls = mw::https::is_tls(req.headers());
            let mut res = next.call(req).await?;
            if machine {
                mw::security::apply_minimal(res.headers_mut());
            } else {
                mw::security::apply_full(res.headers_mut(), tls);
            }
            Ok(res)
        }));

    // All routes register through ONE configure() (it transitions
    // App -> AppServices, after which .configure is unavailable).
    let app = app.configure(|cfg: &mut web::ServiceConfig<WorkerState, ()>| {
        cfg.service(web::resource("/healthz").route(web::get().to_with_state(healthz)));
        cfg.service(web::resource("/events").route(web::get().to_with_state(events)));
        cfg.service(web::resource("/favicon.ico").route(web::get().to_with_state(favicon)));
        cfg.service(
            web::resource("/.well-known/security.txt").route(web::get().to(errors::security_txt)),
        );
        cfg.service(
            web::resource("/public/{path}*").route(web::get().to_with_state(serve_public)),
        );
        cfg.service(
            web::resource("/static/{path}*").route(web::get().to_with_state(serve_static)),
        );
        cfg.service(web::resource("/").route(web::get().to_with_state(home)));
        api::register_machine(cfg);
        device::register_machine(cfg);
        // Bench harness (ENABLE_BENCH=true only): unauthenticated JSON
        // list/create on the machine group. Off by default.
        if std::env::var("ENABLE_BENCH").as_deref() == Ok("true") {
            bench::register(cfg);
        }
        auth::register(cfg);
        admin::register(cfg);
        todos::register(cfg);
        notes::register(cfg);
        profile::register(cfg);
        api_keys::register(cfg);
        device::register(cfg);
    });

    app.default_service(web::to(errors::not_found)).build()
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

async fn serve_static(
    s: &WorkerState,
    _: (),
    path: web::types::Path<String>,
) -> HttpResponse {
    let raw = path.into_inner();
    let mut r = serve_file(&s.static_dir, raw.clone()).await;
    mw::security::apply_cache_static(r.headers_mut(), &raw);
    r
}

async fn serve_public(
    s: &WorkerState,
    _: (),
    path: web::types::Path<String>,
) -> HttpResponse {
    let mut r = serve_file(&s.public_dir, path.into_inner()).await;
    mw::security::apply_cache_public(r.headers_mut());
    r
}

/// Percent-decode a captured tail path (ntex leaves `{path}*` captures
/// percent-encoded; axum decoded before matching, so `%2e%2e` arrived as
/// `..`). Decoding here restores the traversal check's view of the path.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn serve_file(dir: &str, raw_path: String) -> HttpResponse {
    let path = percent_decode(&raw_path);
    // Block path traversal (CWE-22): reject any `..` segment plus
    // absolute and Windows-style paths before touching the filesystem.
    // Legit asset names are bare filenames, so this never false-positives.
    let not_found = || {
        // Explicit no-store: the cache_static layer keys off the URL hash
        // alone, so without this a hashed-looking miss would be served
        // `immutable` — permanently poisoning edge caches with a 404.
        HttpResponse::Ok()
            .status(StatusCode::NOT_FOUND)
            .header(header::CACHE_CONTROL, "no-store")
            .body("not found")
    };
    let traversal = path.starts_with('/')
        || path.contains('\\')
        || path.split('/').any(|seg| seg == "..");
    if traversal {
        return not_found();
    }
    let name = crate::assets::file(&path);
    let full = format!("{}/{}", dir.trim_end_matches('/'), name);
    match tokio::fs::read(&full).await {
        Ok(b) => HttpResponse::Ok()
            .content_type(mime_for(&full))
            .body(b),
        // Same poison-404 guard as the traversal branch (hashed URL, missing file).
        Err(_) => not_found(),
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
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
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

// Browsers request /favicon.ico unprompted on every fresh visit. Serve the
// hashed favicon (immutable, like Go) instead of a full-stack 404 page.
// Fixed filename — no user input, so no traversal check needed.
async fn favicon(s: &WorkerState, _: ()) -> HttpResponse {
    let full = format!(
        "{}/{}",
        s.static_dir.trim_end_matches('/'),
        crate::assets::file("favicon.svg")
    );
    match tokio::fs::read(&full).await {
        Ok(b) => HttpResponse::Ok()
            .content_type("image/svg+xml")
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(b),
        // Same poison-404 guard as serve_static (hashed URL, missing file).
        Err(_) => HttpResponse::Ok()
            .status(StatusCode::NOT_FOUND)
            .header(header::CACHE_CONTROL, "no-store")
            .body("not found"),
    }
}

async fn home(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let (todo_count, note_count) = match &ctx.user {
        Some(u) => {
            let uid = u.id;
            s.read(move |c| {
                let todos = db::todos::count(c, uid)?;
                let notes = db::notes::count(c, uid)?;
                Ok::<_, rusqlite::Error>((todos, notes))
            })
            .unwrap_or((0, 0))
        }
        None => (0, 0),
    };
    let user = display_user(&req);
    let tctx = templates::Ctx {
        title: "home",
        desc: "Rust starter: ntex, SQLite, askama.",
        user: user.clone(),
        csrf: ctx.csrf.clone(),
        flash: ctx.flash.clone(),
    };
    let body = templates::HomeT {
        user,
        todo_count,
        note_count,
    }
    .to_string();
    html(templates::page(&tctx, body))
}

async fn healthz(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let ping_ok = match s.read_conn() {
        Some(conn) => db::ping_conn(conn).is_ok(),
        None => false,
    };
    if !ping_ok {
        if wants_json(Some(req.query_string()), req.headers()) {
            return HttpResponse::Ok()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .content_type("application/json")
                .body("{\"status\":\"unhealthy\",\"error\":\"db ping failed\"}");
        }
        return text_status(StatusCode::SERVICE_UNAVAILABLE, "unhealthy");
    }
    if wants_json(Some(req.query_string()), req.headers()) {
        let mut body = format!(
            "{{\"status\":\"ok\",\"env\":{:?},\"uptime\":{:?}",
            s.cfg.env,
            uptime(s)
        );
        if let Ok(n) = s.read(db::jobs::count) {
            body.push_str(&format!(",\"queue_depth\":{n}"));
        }
        body.push('}');
        return HttpResponse::Ok()
            .content_type("application/json")
            .body(body);
    }
    text_status(StatusCode::OK, "ok")
}

/// JSON when `?format=json` or `Accept: application/json` (mirrors Go wantsJSON).
pub(crate) fn wants_json(query: Option<&str>, headers: &HeaderMap) -> bool {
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
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|part| part.trim().split(';').next().unwrap_or("").trim() == "application/json")
}

/// JSON envelope (mirrors Go writeJSON): status + application/json body.
pub(crate) fn json(status: StatusCode, v: serde_json::Value) -> HttpResponse {
    HttpResponse::Ok()
        .status(status)
        .content_type("application/json")
        .body(v.to_string())
}

/// Truncated-second uptime like Go (`1m2s`, never sub-second noise).
fn uptime(s: &Shared) -> String {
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
fn health_payload(s: &Shared) -> String {
    let depth = s
        .pool
        .read_conn()
        .ok()
        .and_then(|c| db::query(&c, db::jobs::count).ok())
        .unwrap_or(-1);
    format!("{{\"uptime\":{:?},\"queue_depth\":{depth}}}", uptime(s))
}

/// Lightweight stats stream: first event immediate, then every 5s
/// (mirrors Go Events). Plain EventSource, no HTMX extension needed.
/// The 420s write timeout in `main` bounds a dead peer; clients
/// reconnect cheaply.
async fn events(s: &WorkerState, _: ()) -> HttpResponse {
    let shared = s.shared.clone();
    let stream = futures_util::stream::unfold((true, shared), |(first, shared)| {
        Box::pin(async move {
            if !first {
                ntex::time::sleep(ntex::time::Millis(5_000)).await;
            }
            let payload = health_payload(&shared);
            Some((
                Ok::<ntex::util::Bytes, ntex::http::error::PayloadError>(
                    format!("event: health\ndata: {payload}\n\n").into(),
                ),
                (false, shared),
            ))
        })
    });
    HttpResponse::Ok()
        .content_type("text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-accel-buffering", "no")
        .streaming(stream)
}

#[cfg(test)]
mod tests {
    use super::testsupport;
    use ntex::http::StatusCode;

    #[ntex::test]
    async fn home_anon() {
        let mut t = testsupport::T::new(true).await;
        let (s, b) = t.get("/").await;
        assert!(s == StatusCode::OK && b.contains("Ship your first"), "{b}");
        assert!(b.contains("/login"), "{b}");
    }

    #[ntex::test]
    async fn home_logged_in() {
        let mut t = testsupport::T::login("home@t.id").await;
        let (s, b) = t.get("/").await;
        assert!(
            s == StatusCode::OK && b.contains("you are signed in as") && b.contains("home@t.id"),
            "{b}"
        );
    }

    #[ntex::test]
    async fn healthz_ok() {
        let mut t = testsupport::T::new(true).await;
        let (s, b) = t.get("/healthz").await;
        assert!(s == StatusCode::OK && b == "ok", "{b}");
    }

    #[ntex::test]
    async fn health_json_has_queue_depth() {
        let mut t = testsupport::T::new(true).await;
        // ?format=json
        let (s, h, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h.get("content-type").unwrap(), "application/json");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["status"], "ok");
        assert!(v.get("queue_depth").is_some(), "health must include queue_depth, got {b}");
        // Accept: application/json (raw request with header)
        let (s, h, b) = t
            .get_with_headers(
                "/healthz",
                &[("accept", "application/json; charset=utf-8")],
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(h.get("content-type").unwrap(), "application/json");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert!(v.get("queue_depth").is_some(), "accept json must include queue_depth");
    }

    #[ntex::test]
    async fn health_payload_carries_stats() {
        let t = testsupport::T::new(true).await;
        let p = super::health_payload(&t.state);
        assert!(p.contains("queue_depth"), "{p}");
        assert!(p.contains("uptime"), "{p}");
    }

    #[ntex::test]
    async fn events_stream_first_event() {
        // Real socket (the in-memory test pipeline would hang collecting
        // an infinite stream): first SSE frame must arrive immediately.
        let t = testsupport::T::new(true).await;
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let shared = std::sync::Arc::new(t.state.clone());
        let shared2 = shared.clone();
        let server = ntex::web::server_with_config(
            async move || Ok(super::WorkerState::new(shared.clone())),
            async move |_: &super::WorkerState| super::app((*shared2).clone()),
        )
        .workers(1)
        .bind(format!("127.0.0.1:{port}"), ntex::SharedCfg::new("fondasi-test"))
        .unwrap();
        ntex::rt::spawn(server.run());
        // Async client: the test runtime is current-thread, so a blocking
        // std::net read would starve the spawned server of its only thread.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = {
            let mut s = None;
            for _ in 0..40 {
                match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                    Ok(c) => {
                        s = Some(c);
                        break;
                    }
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                }
            }
            s.expect("connect to spawned events server")
        };
        stream
            .write_all(b"GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut got = String::new();
        let mut buf = [0u8; 4096];
        let read_first = async {
            while !got.contains("event: health") {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0, "stream closed before first event: {got}");
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), read_first)
            .await
            .expect("first SSE event must be immediate");
        assert!(got.contains("queue_depth"), "{got}");
        assert!(got.contains("text/event-stream"), "{got}");
    }

    #[ntex::test]
    async fn theme_toggle_present() {
        let mut t = testsupport::T::new(true).await;
        let (s, b) = t.get("/").await;
        assert_eq!(s, StatusCode::OK);
        for want in ["theme.js", "id=\"theme-toggle\"", "aria-label=\"toggle dark mode\""] {
            assert!(b.contains(want), "home must contain {want}");
        }
    }

    #[ntex::test]
    async fn forms_use_novalidate() {
        // Native browser bubbles would shadow our designed server-side
        // per-field errors — forms must opt out (novalidate).
        let mut t = testsupport::T::new(true).await;
        for uri in ["/register", "/login", "/forgot", "/reset?token=x", "/verify-resend"] {
            let (s, b) = t.get(uri).await;
            assert!(s == StatusCode::OK && b.contains("novalidate"), "{uri}: {b}");
        }
    }

    #[ntex::test]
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

    #[ntex::test]
    async fn static_hit_and_miss() {
        let mut t = testsupport::T::new(true).await;
        let (s, b) = t.get("/static/app.js").await;
        assert!(s == StatusCode::OK && b == "x", "{b}");
        let (s, b) = t.get("/static/does-not-exist.css").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert!(b.contains("not found"), "{b}");
        // Misses are never cacheable — even hashed-looking ones, or the
        // edge would store the 404 for a year (poison-404 regression).
        let (_, h, _) = t.get_full("/static/does-not-exist.abc12345.css").await;
        assert_eq!(h.get("cache-control").unwrap(), "no-store");
        // Nested files must match the {path}* tail route (regression:
        // axum-style {path:.*} only matched single segments in ntex).
        let sub = std::path::Path::new(&t.state.static_dir).join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("nested.css"), "x").unwrap();
        let (s, b) = t.get("/static/sub/nested.css").await;
        assert!(s == StatusCode::OK && b == "x", "{b}");
    }

    #[ntex::test]
    async fn static_traversal_blocked() {
        // CWE-22: encoded `..` must not escape the static dir (regression:
        // /static/%2e%2e/Cargo.toml once returned 200 with file contents).
        // canary.txt lives ONLY in the parent of the static dir.
        let mut t = testsupport::T::new(true).await;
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

    #[ntex::test]
    async fn public_brand_assets_shared_cached() {
        // /public/* serves the same dir as /static/* but for plain unhashed
        // feature images (og-image, thumbnails): bounded 1-day shared cache
        // (browser + Cloudflare HIT) instead of immutable; misses stay
        // no-store via serve_static so a missing file never poisons the edge.
        let mut t = testsupport::T::new(true).await;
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

    #[ntex::test]
    async fn cache_contract_machine_vs_html() {
        let mut t = testsupport::T::new(true).await;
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
    use ntex::http::{HeaderMap, StatusCode};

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
        h.insert(ntex::http::header::ACCEPT, "application/json".parse().unwrap());
        assert!(wants_json(None, &h));
        assert!(!wants_json(None, &HeaderMap::new()));
        let mut h2 = HeaderMap::new();
        h2.insert(ntex::http::header::ACCEPT, "text/html".parse().unwrap());
        assert!(!wants_json(None, &h2));
    }

    #[ntex::test]
    async fn healthz_broken_db_is_503() {
        let t0 = testsupport::T::new(true).await;
        let mut state = t0.state.clone();
        state.pool = crate::db::broken_for_test("/proc/definitely-not-here-12345/x.db");
        let mut t = testsupport::T::anon(&state).await;
        let (s, b) = t.get("/healthz").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(b, "unhealthy");
        let (s, _, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
        assert!(b.contains("db ping failed"), "{b}");
    }

    #[ntex::test]
    async fn health_json_without_jobs_table_has_no_queue_depth() {
        let t0 = testsupport::T::new(true).await;
        let pool = t0.state.pool.clone();
        crate::db::write(&pool, |c| c.execute_batch("DROP TABLE jobs")).await.unwrap();
        let mut t = testsupport::T::anon(&t0.state).await;
        let (s, b) = t.get_json("/healthz").await;
        assert_eq!(s, StatusCode::OK);
        assert!(!b.contains("queue_depth"), "{b}");
    }

    #[ntex::test]
    async fn healthz_started_at_uptime() {
        let t0 = testsupport::T::new(true).await;
        let mut state = t0.state.clone();
        state.started_at = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(90))
            .unwrap_or_else(std::time::Instant::now);
        let mut t = testsupport::T::anon(&state).await;
        let (s, h, b) = t.get_full("/healthz?format=json").await;
        assert_eq!(s, StatusCode::OK);
        assert!(b.contains("1m30s"), "{b}");
        let _ = h;
    }

    #[ntex::test]
    async fn favicon_missing_is_404() {
        let t0 = testsupport::T::new(true).await;
        let mut state = t0.state.clone();
        let empty = tempfile::tempdir().unwrap();
        state.static_dir = empty.path().to_str().unwrap().to_string();
        let mut t = testsupport::T::anon(&state).await;
        let (s, _) = t.get("/favicon.ico").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
}
