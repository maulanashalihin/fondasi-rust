use std::collections::HashMap;

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;

use super::{AppState, Ctx};
use crate::{auth, db, middleware as mw, templates};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/register", get(register_page).post(register_post))
        .route("/login", get(login_page).post(login_post))
        .route("/logout", post(logout))
        .route("/forgot", get(forgot_page).post(forgot_post))
        .route("/reset", get(reset_page).post(reset_post))
        .route("/verify", get(verify))
        .route("/verify-resend", get(verify_resend_page).post(verify_resend_post))
}

type Resp = (StatusCode, HeaderMap, Html<String>);

fn redirect(loc: &str, mut headers: HeaderMap) -> Resp {
    headers.insert(header::LOCATION, loc.parse().unwrap());
    (StatusCode::SEE_OTHER, headers, Html(String::new()))
}

fn page(title: &'static str, desc: &'static str, ctx: &Ctx, body: String) -> axum::response::Response {
    let ctx = templates::Ctx {
        title,
        desc,
        user: ctx.user.as_ref().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(),
        flash: ctx.flash.clone(),
    };
    Html(templates::page(&ctx, body)).into_response()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn set_session(headers: &mut HeaderMap, raw: &str, expires_at: i64, cfg: &crate::config::Config, req_headers: &HeaderMap) {
    // Secure only on prod + real TLS (direct or via the
    // X-Forwarded-Proto proxy header) — a Secure cookie over plain HTTP never comes back.
    let secure = cfg.env == "prod"
        && req_headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    // Cookie expiry follows DB expiry (remember-me extends both).
    let max_age = (expires_at - now_secs()).max(0);
    let mut c = format!("{SESSION_COOKIE}={raw}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}");
    if secure {
        c.push_str("; Secure");
    }
    headers.append(header::SET_COOKIE, c.parse().unwrap());
}

use crate::auth::token::SESSION_COOKIE;

fn clear_session(headers: &mut HeaderMap) {
    headers.append(
        header::SET_COOKIE,
        format!("{SESSION_COOKIE}=; Path=/; Max-Age=0").parse().unwrap(),
    );
}

fn logged_in(ctx: &Ctx) -> bool {
    ctx.user.is_some()
}

// --- register ---
async fn register_page(req: Request) -> axum::response::Response {
    let ctx = Ctx::from_request(&req);
    if logged_in(&ctx) {
        let h = HeaderMap::new();
        return redirect("/todos", h).into_response();
    }
    page("register", "", &ctx, templates::s(templates::RegisterT {
        csrf: ctx.csrf.clone(), email: String::new(),
        email_err: String::new(), password_err: String::new(), top: String::new(),
    }))
}

#[derive(Deserialize, Default)]
struct RegisterForm {
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    password: String,
}

async fn register_post(
    State(s): State<AppState>,
    ctx: Ctx,
    axum::Form(f): axum::Form<RegisterForm>,
) -> Resp {
    let mut headers = HeaderMap::new();
    let errs = crate::validate::register(&f.email, &f.password);
    if !errs.is_empty() {
        let b = templates::s(templates::RegisterT {
            csrf: ctx.csrf.clone(), email: f.email.clone(),
            email_err: crate::validate::get(&errs, "email").to_string(),
            password_err: crate::validate::get(&errs, "password").to_string(),
            top: String::new(),
        });
        return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "register", ""), b)));
    }
    let hash = match auth::password::hash(&f.password) {
        Ok(h) => h,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("hash fail".to_string())),
    };
    let pool = s.pool.clone();
    let email = f.email.clone();
    let mut name = f.name.trim().to_string();
    name.truncate(60);
    let created: Result<i64, String> =
        db::blocking(&pool, move |c| db::users::create(c, &email, &name, &hash).map_err(|e| e.to_string())).await;
    let uid = match created {
        Ok(id) => id,
        Err(_) => {
            let b = templates::s(templates::RegisterT {
                csrf: ctx.csrf.clone(), email: f.email.clone(),
                email_err: "email already taken".into(),
                password_err: String::new(), top: String::new(),
            });
            return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "register", ""), b)));
        }
    };
    if !s.cfg.require_email_verification {
        let (raw, hash_tok) = auth::token::new_token();
        let exp = db::sessions::expiry_secs(auth::token::SESSION_TTL_SECS);
        let pool2 = s.pool.clone();
        let wrote = db::blocking(&pool2, move |c| db::sessions::create(c, &hash_tok, uid, exp)).await;
        if wrote.is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, HeaderMap::new(), Html("registration failed".to_string()));
        }
        set_session(&mut headers, &raw, exp, &s.cfg, &ctx.headers);
        mw::flash::set_flash(&mut headers, "success", "Welcome, you are registered!");
        return redirect("/todos", headers);
    }
    let (raw, hash_tok) = auth::token::new_token();
    let pool2 = s.pool.clone();
    let wrote = db::blocking(&pool2, move |c| db::verifications::create_verification(c, &hash_tok, uid)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("registration failed".to_string()));
    }
    let link = format!("{}/verify?token={raw}", s.cfg.base_url);
    let html = format!("<p>Click the link below to verify your email (valid for 24 hours):</p><p><a href=\"{link}\">{link}</a></p>");
    crate::jobs::send_mail(&s.pool, &s.mail, &f.email, "Verify your fondasi account", &html, &link).await;
    mw::flash::set_flash(&mut headers, "info", "Account created — check your email to verify it.");
    redirect("/login", headers)
}

fn ctx_of(ctx: &Ctx, title: &'static str, desc: &'static str) -> templates::Ctx {
    templates::Ctx {
        title,
        desc,
        user: ctx.user.as_ref().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(),
        flash: ctx.flash.clone(),
    }
}

// --- login ---
async fn login_page(req: Request) -> axum::response::Response {
    let ctx = Ctx::from_request(&req);
    if logged_in(&ctx) {
        let h = HeaderMap::new();
        return redirect("/todos", h).into_response();
    }
    page("login", "", &ctx, templates::s(templates::LoginT {
        csrf: ctx.csrf.clone(), email: String::new(),
        email_err: String::new(), password_err: String::new(), top: String::new(),
    }))
}

#[derive(Deserialize, Default)]
struct LoginForm {
    #[serde(default)]
    email: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    remember: String,
}

async fn login_post(
    State(s): State<AppState>,
    ctx: Ctx,
    axum::Form(f): axum::Form<LoginForm>,
) -> Resp {
    let mut headers = HeaderMap::new();
    // Shape errors stay per-field; auth failures stay top-level (Go: TopError).
    let shape = crate::validate::login_format(&f.email, &f.password);
    if !shape.is_empty() {
        let b = templates::s(templates::LoginT {
            csrf: ctx.csrf.clone(), email: f.email.clone(),
            email_err: crate::validate::get(&shape, "email").to_string(),
            password_err: crate::validate::get(&shape, "password").to_string(),
            top: String::new(),
        });
        return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "login", ""), b)));
    }
    let top = |c: &Ctx, msg: &str| {
        let b = templates::s(templates::LoginT {
            csrf: ctx.csrf.clone(), email: f.email.clone(),
            email_err: String::new(), password_err: String::new(), top: msg.into(),
        });
        (StatusCode::OK, HeaderMap::new(), Html(templates::page(&ctx_of(c, "login", ""), b)))
    };
    let pool = s.pool.clone();
    let email = f.email.clone();
    let row = db::blocking(&pool, move |c| {
        db::users::by_email(c, &email).map_err(|e| e.to_string())
    })
    .await;
    let u = match row {
        Ok(Some(u)) if auth::password::verify(&u.password_hash, &f.password) => u,
        _ => return top(&ctx, "wrong email or password"),
    };
    if s.cfg.require_email_verification && !u.verified {
        return top(&ctx, "please verify your email first — check your inbox (dev: see server log)");
    }
    let (raw, hash_tok) = auth::token::new_token();
    // remember me: 90 days vs 24h session. Cookie expiry follows DB expiry.
    let ttl = if f.remember == "1" { auth::token::REMEMBER_TTL_SECS } else { auth::token::LOGIN_TTL_SECS };
    let exp = db::sessions::expiry_secs(ttl);
    let pool2 = s.pool.clone();
    let wrote = db::blocking(&pool2, move |c| db::sessions::create(c, &hash_tok, u.id, exp)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("login failed".to_string()));
    }
    set_session(&mut headers, &raw, exp, &s.cfg, &ctx.headers);
    redirect("/todos", headers)
}

async fn logout(State(s): State<AppState>, req: Request) -> Resp {
    let mut headers = HeaderMap::new();
    if let Some(raw) = crate::cookies::get(req.headers(), SESSION_COOKIE) {
        let hash = auth::token::hash_token(&raw);
        let pool = s.pool.clone();
        let _ = db::blocking(&pool, move |c| db::sessions::delete(c, &hash)).await;
    }
    clear_session(&mut headers);
    mw::flash::set_flash(&mut headers, "info", "Logged out.");
    redirect("/", headers)
}
// --- forgot / reset ---
async fn forgot_page(req: Request) -> axum::response::Response {
    let ctx = Ctx::from_request(&req);
    if logged_in(&ctx) {
        return redirect("/todos", HeaderMap::new()).into_response();
    }
    page("forgot", "", &ctx, templates::s(templates::ForgotT {
        sent: false, csrf: ctx.csrf.clone(), email: String::new(), email_err: String::new(),
    }))
}

#[derive(Deserialize, Default)]
struct ForgotForm {
    #[serde(default)]
    email: String,
}

async fn forgot_post(
    State(s): State<AppState>,
    ctx: Ctx,
    axum::Form(f): axum::Form<ForgotForm>,
) -> Resp {
    let headers = HeaderMap::new();
    if !crate::validate::required(&f.email) || !crate::validate::is_email(&f.email) {
        let b = templates::s(templates::ForgotT {
            sent: false, csrf: ctx.csrf.clone(), email: f.email.clone(), email_err: "email invalid".into(),
        });
        return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "forgot", ""), b)));
    }
    let pool = s.pool.clone();
    let email = f.email.clone();
    if let Ok(Some(u)) = db::blocking(&pool, move |c| {
        db::users::by_email(c, &email).map_err(|e| e.to_string())
    })
    .await
    {
        let (raw, hash_tok) = auth::token::new_token();
        let uid = u.id;
        let pool2 = s.pool.clone();
        let wrote = db::blocking(&pool2, move |c| db::resets::create_reset(c, &hash_tok, uid)).await;
        if wrote.is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, HeaderMap::new(), Html("request failed".to_string()));
        }
        let link = format!("{}/reset?token={raw}", s.cfg.base_url);
        let html = format!("<p>Click the link below to reset your password (valid for 1 hour):</p><p><a href=\"{link}\">{link}</a></p>");
        crate::jobs::send_mail(&s.pool, &s.mail, &f.email, "Reset your fondasi password", &html, &link).await;
    }
    let b = templates::s(templates::ForgotT {
        sent: true, csrf: ctx.csrf.clone(), email: String::new(), email_err: String::new(),
    });
    (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "forgot", ""), b)))
}

async fn reset_page(axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>, req: Request) -> axum::response::Response {
    let token = q.get("token").cloned().unwrap_or_default();
    let ctx = Ctx::from_request(&req);
    page("reset", "", &ctx, templates::s(templates::ResetT {
        csrf: ctx.csrf.clone(), token, password_err: String::new(), top: String::new(),
    }))
}

#[derive(Deserialize, Default)]
struct ResetForm {
    #[serde(default)]
    token: String,
    #[serde(default)]
    password: String,
}

async fn reset_post(
    State(s): State<AppState>,
    ctx: Ctx,
    axum::Form(f): axum::Form<ResetForm>,
) -> Resp {
    let mut headers = HeaderMap::new();
    let shape = crate::validate::password_change(&f.token, &f.password);
    if !shape.is_empty() {
        // Token problems are top-level; password problems stay per-field.
        let top = if !shape.contains_key("token") { "" } else { crate::validate::get(&shape, "token") };
        let b = templates::s(templates::ResetT {
            csrf: ctx.csrf.clone(), token: f.token.clone(),
            password_err: crate::validate::get(&shape, "password").to_string(),
            top: top.to_string(),
        });
        return (StatusCode::OK, HeaderMap::new(), Html(templates::page(&ctx_of(&ctx, "reset", ""), b)));
    }
    let bad = |c: &Ctx, msg: &str| {
        let b = templates::s(templates::ResetT {
            csrf: ctx.csrf.clone(), token: f.token.clone(),
            password_err: String::new(), top: msg.into(),
        });
        (StatusCode::OK, HeaderMap::new(), Html(templates::page(&ctx_of(c, "reset", ""), b)))
    };
    let pool = s.pool.clone();
    let h = auth::token::hash_token(&f.token);
    let row = db::blocking(&pool, move |c| db::resets::get_reset(c, &h).map_err(|e| e.to_string())).await;
    let uid = match db::resets::valid(row.unwrap_or(None)) {
        Some(uid) => uid,
        None => return bad(&ctx, "token expired or already used"),
    };
    let hash = match auth::password::hash(&f.password) {
        Ok(h) => h,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("hash fail".to_string())),
    };
    let pool2 = s.pool.clone();
    let h2 = auth::token::hash_token(&f.token);
    let wrote = db::blocking(&pool2, move |c| {
        // One transaction: a crash between statements must not leave a
        // half-applied reset (new password + reusable token).
        let tx = c.transaction()?;
        db::users::update_password(&tx, uid, &hash)?;
        db::resets::mark_reset_used(&tx, &h2)?;
        db::sessions::delete_user(&tx, uid)?;
        tx.commit()?;
        Ok::<_, rusqlite::Error>(())
    })
    .await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("reset failed".to_string()));
    }
    mw::flash::set_flash(&mut headers, "success", "Password updated, please log in.");
    redirect("/login", headers)
}

// --- email verification ---
async fn verify(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
    req: Request,
) -> Resp {
    let ctx = Ctx::from_request(&req);
    let mut headers = HeaderMap::new();
    if !s.cfg.require_email_verification {
        return redirect("/login", headers);
    }
    let raw = q.get("token").cloned().unwrap_or_default();
    let bad = |_req: &Request| {
        let b = templates::s(templates::VerifyT { err: "link expired or already used — request a new one below".into(), csrf: ctx.csrf.clone() });
        (StatusCode::OK, HeaderMap::new(), Html(templates::page(&ctx_of(&ctx, "verify", ""), b)))
    };
    if raw.is_empty() {
        let b = templates::s(templates::VerifyT { err: "missing token".into(), csrf: ctx.csrf.clone() });
        return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "verify", ""), b)));
    }
    let pool = s.pool.clone();
    let h = auth::token::hash_token(&raw);
    let hq = h.clone();
    let row = db::blocking(&pool, move |c| db::verifications::get_verification(c, &hq).map_err(|e| e.to_string())).await;
    let uid = match db::resets::valid(row.unwrap_or(None)) {
        Some(uid) => uid,
        None => return bad(&req),
    };
    let pool2 = s.pool.clone();
    let h2 = h.clone();
    let wrote = db::blocking(&pool2, move |c| {
        let tx = c.transaction()?;
        db::users::mark_verified(&tx, uid)?;
        db::verifications::mark_verification_used(&tx, &h2)?;
        tx.commit()?;
        Ok::<_, rusqlite::Error>(())
    })
    .await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, headers, Html("verification failed".to_string()));
    }
    mw::flash::set_flash(&mut headers, "success", "Email verified, please log in.");
    redirect("/login", headers)
}

async fn verify_resend_page(State(s): State<AppState>, req: Request) -> axum::response::Response {
    let ctx = Ctx::from_request(&req);
    if !s.cfg.require_email_verification {
        return redirect("/register", HeaderMap::new()).into_response();
    }
    if logged_in(&ctx) {
        return redirect("/todos", HeaderMap::new()).into_response();
    }
    page("verify", "", &ctx, templates::s(templates::VerifyT { err: String::new(), csrf: ctx.csrf.clone() }))
}

async fn verify_resend_post(
    State(s): State<AppState>,
    ctx: Ctx,
    axum::Form(f): axum::Form<ForgotForm>,
) -> Resp {
    let headers = HeaderMap::new();
    if !s.cfg.require_email_verification {
        return redirect("/", headers);
    }
    if !crate::validate::required(&f.email) || !crate::validate::is_email(&f.email) {
        let b = templates::s(templates::ForgotT {
            sent: false, csrf: ctx.csrf.clone(), email: f.email.clone(), email_err: "email invalid".into(),
        });
        return (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "verify", ""), b)));
    }
    let pool = s.pool.clone();
    let email = f.email.clone();
    if let Ok(Some(u)) = db::blocking(&pool, move |c| {
        db::users::by_email(c, &email).map_err(|e| e.to_string())
    })
    .await
    {
        if !u.verified {
            let (raw, hash_tok) = auth::token::new_token();
            let uid = u.id;
            let pool2 = s.pool.clone();
            let wrote = db::blocking(&pool2, move |c| db::verifications::create_verification(c, &hash_tok, uid)).await;
            if wrote.is_err() {
                return (StatusCode::INTERNAL_SERVER_ERROR, HeaderMap::new(), Html("request failed".to_string()));
            }
            let link = format!("{}/verify?token={raw}", s.cfg.base_url);
            let html = format!("<p>Click the link below to verify your email (valid for 24 hours):</p><p><a href=\"{link}\">{link}</a></p>");
            crate::jobs::send_mail(&s.pool, &s.mail, &f.email, "Verify your fondasi account", &html, &link).await;
        }
    }
    let b = templates::s(templates::ForgotT {
        sent: true, csrf: ctx.csrf.clone(), email: String::new(), email_err: String::new(),
    });
    (StatusCode::OK, headers, Html(templates::page(&ctx_of(&ctx, "verify", ""), b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use std::collections::HashMap;
    use tower::ServiceExt;

    struct Jar(HashMap<String, String>);

    impl Jar {
        fn cookies(&self) -> String {
            self.0.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
        }
        fn store(&mut self, headers: &HeaderMap) {
            for v in headers.get_all(header::SET_COOKIE) {
                if let Ok(s) = v.to_str() {
                    let kv = s.split(';').next().unwrap_or("");
                    if let Some((k, val)) = kv.split_once('=') {
                        if s.contains("Max-Age=0") {
                            self.0.remove(k);
                        } else {
                            self.0.insert(k.to_string(), val.to_string());
                        }
                    }
                }
            }
        }
    }

    async fn req(app: &Router, method: &str, uri: &str, jar: &mut Jar, form: Option<&str>) -> (StatusCode, HeaderMap, String) {
        let mut b = Request::builder().uri(uri).method(method);
        if !jar.0.is_empty() {
            b = b.header(header::COOKIE, jar.cookies());
        }
        let body = if let Some(f) = form {
            b = b.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(f.to_string())
        } else {
            Body::empty()
        };
        let resp = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        jar.store(&headers);
        let bytes = axum::body::to_bytes(resp.into_body(), 256 * 1024).await.unwrap();
        (status, headers, String::from_utf8_lossy(&bytes).to_string())
    }

    fn test_app(verify: bool) -> (Router, AppState, tempfile::TempDir) {
        let (state, tmp) = AppState::test_with(verify);
        let app = super::super::router(state.clone());
        (app, state, tmp)
    }

    #[tokio::test]
    async fn auth_flow() {
        let (app, state, _tmp) = test_app(true);
        let mut jar = Jar(HashMap::new());
        // register -> unverified
        let (s, h, _) = req(&app, "POST", "/register", &mut jar, Some("email=a%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/login");
        // login blocked before verification
        let (s, _, b) = req(&app, "POST", "/login", &mut jar, Some("email=a%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::OK);
        assert!(b.contains("verify your email"), "{b}");
        // verify -> login ok (self-made token + direct insert)
        let (raw2, hash2) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='a@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash2, uid)?;
            Ok::<_, rusqlite::Error>(())
        }).await.unwrap();
        let (s, _, _) = req(&app, "GET", &format!("/verify?token={raw2}"), &mut jar, None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, h, _) = req(&app, "POST", "/login", &mut jar, Some("email=a%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/todos");
        // wrong password
        let (s, _, b) = req(&app, "POST", "/login", &mut Jar(HashMap::new()), Some("email=a%40t.id&password=wrongpass")).await;
        assert!(s == StatusCode::OK && b.contains("wrong email"), "{b}");
        // forgot always succeeds (including unknown emails)
        let (s, _, _) = req(&app, "POST", "/forgot", &mut jar, Some("email=ghost%40t.id")).await;
        assert_eq!(s, StatusCode::OK);
        // reset invalid
        let (s, _, b) = req(&app, "POST", "/reset", &mut jar, Some("token=nope&password=newpass456")).await;
        assert!(s == StatusCode::OK && b.contains("expired"), "{b}");
        // valid reset -> login with the new password
        let (raw3, hash3) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='a@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_reset(c, &hash3, uid)?;
            Ok::<_, rusqlite::Error>(())
        }).await.unwrap();
        let (s, _, _) = req(&app, "POST", "/reset", &mut jar, Some(&format!("token={raw3}&password=newpass123"))).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, _) = req(&app, "POST", "/login", &mut Jar(HashMap::new()), Some("email=a%40t.id&password=newpass123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // validation
        let (s, _, b) = req(&app, "POST", "/register", &mut Jar(HashMap::new()), Some("email=&password=short")).await;
        assert!(s == StatusCode::OK && b.contains("email required"), "{b}");
        // logout without a cookie still 303
        let (s, _, _) = req(&app, "POST", "/logout", &mut Jar(HashMap::new()), None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // verify without a token
        let (s, _, b) = req(&app, "GET", "/verify", &mut Jar(HashMap::new()), None).await;
        assert!(s == StatusCode::OK && b.contains("missing token"), "{b}");
    }

    #[tokio::test]
    async fn verify_disabled_auto_login() {
        let (app, _state, _tmp) = test_app(false);
        let mut jar = Jar(HashMap::new());
        let (s, h, _) = req(&app, "POST", "/register", &mut jar, Some("email=p%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/todos");
        assert!(jar.0.contains_key("fondasi_session"));
        let (s, _, _) = req(&app, "GET", "/verify?token=x", &mut Jar(HashMap::new()), None).await;
        assert!(s == StatusCode::SEE_OTHER || s == StatusCode::FOUND);
    }

    #[tokio::test]
    async fn prod_csrf() {
        let (mut state, _tmp) = AppState::test_with(true);
        let _keep = _tmp;
        state.cfg = std::sync::Arc::new(crate::config::Config { env: "prod".into(), email_driver: "smtp".into(), ..(*state.cfg).clone() });
        let app = super::super::router(state);
        // without a token -> 400
        let (s, _, _) = req(&app, "POST", "/login", &mut Jar(HashMap::new()), Some("email=a@b.c&password=password123")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn prod_csrf_header_token() {
        use axum::body::Body;
        use tower::ServiceExt;
        let (mut state, _tmp) = AppState::test_with(true);
        let _keep = _tmp;
        state.cfg = std::sync::Arc::new(crate::config::Config { env: "prod".into(), email_driver: "smtp".into(), ..(*state.cfg).clone() });
        let app = super::super::router(state);
        // mint the csrf cookie
        let r = Request::builder().uri("/login").body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(r).await.unwrap();
        let tok = resp
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .find_map(|v| v.to_str().ok()?.strip_prefix("fondasi_csrf=")?.split(';').next().map(str::to_string))
            .expect("csrf cookie must be set");
        // header token (what app.js sends for bare hx-post) passes CSRF;
        // wrong password then re-renders login (200), not 400
        let r = Request::builder()
            .uri("/login")
            .method("POST")
            .header("x-csrf-token", &tok)
            .header(axum::http::header::COOKIE, format!("fondasi_csrf={tok}"))
            .header(axum::http::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("email=a%40b.c&password=password123"))
            .unwrap();
        let resp = app.oneshot(r).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn secure_cookie_follows_scheme() {
        use crate::config::Config;
        let mut h = HeaderMap::new();
        let dev = Config { env: "dev".into(), ..Config::load() };
        let mut rh = HeaderMap::new();
        let exp = now_secs() + 3600;
        set_session(&mut h, "raw", exp, &dev, &rh);
        assert!(!h.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Secure"));
        let prod = Config { env: "prod".into(), ..Config::load() };
        let mut h2 = HeaderMap::new();
        set_session(&mut h2, "raw", exp, &prod, &rh);
        assert!(!h2.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Secure"));
        rh.insert("x-forwarded-proto", "https".parse().unwrap());
        let mut h3 = HeaderMap::new();
        set_session(&mut h3, "raw", exp, &prod, &rh);
        assert!(h3.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Secure"));
    }

    async fn register_verify_login(app: &Router, state: &AppState, jar: &mut Jar, email: &str, tag: &str) {
        let form = format!("email={email}&password=password123");
        let (s, _, _) = req(app, "POST", "/register", jar, Some(&form)).await;
        assert_eq!(s, StatusCode::SEE_OTHER, "{tag}");
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        let lookup = email.replace("%40", "@");
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email=?", [lookup], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _, _) = req(app, "GET", &format!("/verify?token={raw}"), jar, None).await;
        assert_eq!(s, StatusCode::SEE_OTHER, "{tag}");
        let (s, _, _) = req(app, "POST", "/login", jar, Some(&form)).await;
        assert_eq!(s, StatusCode::SEE_OTHER, "{tag}");
    }

    #[tokio::test]
    async fn pages_anon() {
        let (app, _state, _tmp) = test_app(true);
        let mut jar = Jar(HashMap::new());
        for (uri, needle) in [
            ("/register", "register"),
            ("/login", "login"),
            ("/forgot", "forgot password"),
            ("/reset?token=abc123", "abc123"),
            ("/verify-resend", "verify email"),
        ] {
            let (s, _, b) = req(&app, "GET", uri, &mut jar, None).await;
            assert!(s == StatusCode::OK && b.contains(needle), "{uri}: {b}");
        }
    }

    #[tokio::test]
    async fn pages_redirect_when_logged_in() {
        let (app, state, _tmp) = test_app(true);
        let mut jar = Jar(HashMap::new());
        register_verify_login(&app, &state, &mut jar, "logged%40t.id", "setup").await;
        for uri in ["/register", "/login", "/forgot", "/verify-resend"] {
            let (s, h, _) = req(&app, "GET", uri, &mut jar, None).await;
            assert_eq!(s, StatusCode::SEE_OTHER, "{uri}");
            assert_eq!(h.get(header::LOCATION).unwrap(), "/todos", "{uri}");
        }
    }

    #[tokio::test]
    async fn register_validation_and_taken() {
        let (app, _state, _tmp) = test_app(true);
        let (s, _, b) = req(&app, "POST", "/register", &mut Jar(HashMap::new()), Some("email=&password=password123")).await;
        assert!(s == StatusCode::OK && b.contains("email required"), "{b}");
        let (s, _, b) = req(&app, "POST", "/register", &mut Jar(HashMap::new()), Some("email=v%40t.id&password=short")).await;
        assert!(s == StatusCode::OK && b.contains("password min 8"), "{b}");
        let (s, _, _) =
            req(&app, "POST", "/register", &mut Jar(HashMap::new()), Some("email=dup%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, b) =
            req(&app, "POST", "/register", &mut Jar(HashMap::new()), Some("email=dup%40t.id&password=password123")).await;
        assert!(s == StatusCode::OK && b.contains("already taken"), "{b}");
    }

    #[tokio::test]
    async fn display_name_shown_or_email_fallback() {
        let (app, state, _tmp) = test_app(true);
        // with name: nav shows the name
        let mut jar = Jar(HashMap::new());
        let form = "email=named%40t.id&password=password123&name=Ada+Lovelace";
        let (s, _, _) = req(&app, "POST", "/register", &mut jar, Some(form)).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email=?", ["named@t.id"], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _, _) = req(&app, "GET", &format!("/verify?token={raw}"), &mut jar, None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, _) = req(&app, "POST", "/login", &mut jar, Some("email=named%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, b) = req(&app, "GET", "/", &mut jar, None).await;
        assert!(s == StatusCode::OK && b.contains("Ada Lovelace"), "{b}");
        // without name: nav falls back to email
        let mut jar2 = Jar(HashMap::new());
        register_verify_login(&app, &state, &mut jar2, "plain%40t.id", "plain").await;
        let (s, _, b) = req(&app, "GET", "/", &mut jar2, None).await;
        assert!(s == StatusCode::OK && b.contains("plain@t.id"), "{b}");
    }

    #[tokio::test]
    async fn logout_clears_session() {
        let (app, state, _tmp) = test_app(true);
        let mut jar = Jar(HashMap::new());
        register_verify_login(&app, &state, &mut jar, "lo%40t.id", "setup").await;
        assert!(jar.0.contains_key("fondasi_session"));
        let (s, h, _) = req(&app, "POST", "/logout", &mut jar, None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/");
        assert!(!jar.0.contains_key("fondasi_session"));
        // session is gone server-side: protected pages bounce to login
        let (s, h, _) = req(&app, "GET", "/todos", &mut jar, None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/login");
    }

    #[tokio::test]
    async fn forgot_known_and_unknown() {
        let (app, _state, _tmp) = test_app(true);
        let mut setup = Jar(HashMap::new());
        let (s, _, _) =
            req(&app, "POST", "/register", &mut setup, Some("email=k%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, b) = req(&app, "POST", "/forgot", &mut Jar(HashMap::new()), Some("email=k%40t.id")).await;
        assert!(s == StatusCode::OK && b.contains("reset link is on its way"), "{b}");
        let (s, _, b) = req(&app, "POST", "/forgot", &mut Jar(HashMap::new()), Some("email=nobody%40t.id")).await;
        assert!(s == StatusCode::OK && b.contains("reset link is on its way"), "{b}");
    }

    #[tokio::test]
    async fn reset_post_validation() {
        let (app, state, _tmp) = test_app(true);
        let (s, _, b) = req(&app, "POST", "/reset", &mut Jar(HashMap::new()), Some("token=&password=newpass123")).await;
        assert!(s == StatusCode::OK && b.contains("invalid token/password"), "{b}");
        // short password is rejected even with an otherwise valid token
        let mut setup = Jar(HashMap::new());
        let (s, _, _) =
            req(&app, "POST", "/register", &mut setup, Some("email=rp%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='rp@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_reset(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _, b) =
            req(&app, "POST", "/reset", &mut Jar(HashMap::new()), Some(&format!("token={raw}&password=short"))).await;
        assert!(s == StatusCode::OK && b.contains("password min 8"), "{b}");
    }

    #[tokio::test]
    async fn verify_expired_and_bogus() {
        let (app, state, _tmp) = test_app(true);
        let mut setup = Jar(HashMap::new());
        let (s, _, _) =
            req(&app, "POST", "/register", &mut setup, Some("email=x%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='x@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let h = crate::auth::token::hash_token(&raw);
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            c.execute("UPDATE email_verifications SET expires_at=strftime('%s','now')-10 WHERE token_hash=?", [h])?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _, b) = req(&app, "GET", &format!("/verify?token={raw}"), &mut Jar(HashMap::new()), None).await;
        assert!(s == StatusCode::OK && b.contains("expired or already used"), "{b}");
        let (s, _, b) = req(&app, "GET", "/verify?token=bogus", &mut Jar(HashMap::new()), None).await;
        assert!(s == StatusCode::OK && b.contains("expired or already used"), "{b}");
    }

    #[tokio::test]
    async fn verify_success_sets_flash() {
        let (app, state, _tmp) = test_app(true);
        let mut setup = Jar(HashMap::new());
        let (s, _, _) =
            req(&app, "POST", "/register", &mut setup, Some("email=vf%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='vf@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, h, _) = req(&app, "GET", &format!("/verify?token={raw}"), &mut Jar(HashMap::new()), None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/login");
        let flash = h.get_all(header::SET_COOKIE).iter().any(|v| v.to_str().unwrap().contains("fondasi_flash"));
        assert!(flash, "verify success must set a flash cookie");
    }

    #[tokio::test]
    async fn verify_resend_posts() {
        let (app, state, _tmp) = test_app(true);
        // unknown email: same sent page, no enumeration
        let (s, _, b) =
            req(&app, "POST", "/verify-resend", &mut Jar(HashMap::new()), Some("email=ghost%40t.id")).await;
        assert!(s == StatusCode::OK && b.contains("on its way"), "{b}");
        // unverified user: resend renders the sent page
        let mut setup = Jar(HashMap::new());
        let (s, _, _) =
            req(&app, "POST", "/register", &mut setup, Some("email=u%40t.id&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, b) = req(&app, "POST", "/verify-resend", &mut Jar(HashMap::new()), Some("email=u%40t.id")).await;
        assert!(s == StatusCode::OK && b.contains("on its way"), "{b}");
        // already-verified user: same sent page, no error
        let (raw, hash) = crate::auth::token::new_token();
        let pool = state.pool.clone();
        db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='u@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _, _) = req(&app, "GET", &format!("/verify?token={raw}"), &mut Jar(HashMap::new()), None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, b) = req(&app, "POST", "/verify-resend", &mut Jar(HashMap::new()), Some("email=u%40t.id")).await;
        assert!(s == StatusCode::OK && b.contains("on its way"), "{b}");
    }

    #[tokio::test]
    async fn verify_resend_disabled() {
        let (app, _state, _tmp) = test_app(false);
        let (s, h, _) = req(&app, "GET", "/verify-resend", &mut Jar(HashMap::new()), None).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/register");
        let (s, h, _) =
            req(&app, "POST", "/verify-resend", &mut Jar(HashMap::new()), Some("email=a%40t.id")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/");
    }
}



#[cfg(test)]
mod coverage_tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    async fn drop_table(t: &testsupport::T, sql: &str) {
        let pool = t.state.pool.clone();
        let sql = sql.to_string();
        crate::db::blocking(&pool, move |c| {
            c.execute_batch(&sql).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    }

    async fn make_reset_token(t: &testsupport::T, email: &str) -> String {
        let pool = t.state.pool.clone();
        let (raw, hash) = crate::auth::token::new_token();
        let email = email.to_string();
        crate::db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email=?", [&email], |r| r.get(0)).map_err(|e: rusqlite::Error| e.to_string())?;
            crate::db::resets::create_reset(c, &hash, uid).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        raw
    }

    async fn make_verify_token(t: &testsupport::T, email: &str) -> String {
        let pool = t.state.pool.clone();
        let (raw, hash) = crate::auth::token::new_token();
        let email = email.to_string();
        crate::db::blocking(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email=?", [&email], |r| r.get(0)).map_err(|e: rusqlite::Error| e.to_string())?;
            crate::db::verifications::create_verification(c, &hash, uid).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        raw
    }

    #[tokio::test]
    async fn shape_errors_stay_per_field() {
        let mut t = testsupport::T::new(true);
        let (s, _, b) = t.post("/login", "email=bad&password=x").await;
        assert!(s == StatusCode::OK && b.contains("email invalid"), "{s} {b}");
        let (s, _, b) = t.post("/forgot", "email=bad").await;
        assert!(s == StatusCode::OK && b.contains("email invalid"), "{s} {b}");
        let (s, _, b) = t.post("/verify-resend", "email=bad").await;
        assert!(s == StatusCode::OK && b.contains("email invalid"), "{s} {b}");
    }

    #[tokio::test]
    async fn broken_table_500s() {
        // register sessions-create failure (no-verify instant login)
        let mut t = testsupport::T::new(false);
        drop_table(&t, "DROP TABLE sessions").await;
        let (s, _, _) = t.post("/register", "email=a%40t.id&password=password123").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

        // register verification-create failure
        let mut t = testsupport::T::new(true);
        drop_table(&t, "DROP TABLE email_verifications").await;
        let (s, _, _) = t.post("/register", "email=b%40t.id&password=password123").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

        // login sessions-create failure
        let mut t = testsupport::T::login("sessfail@t.id").await;
        drop_table(&t, "DROP TABLE sessions").await;
        let (s, _, _) = t.post("/login", "email=sessfail%40t.id&password=password123").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

        // forgot create-reset failure
        let mut t = testsupport::T::login("rstfail@t.id").await;
        drop_table(&t, "DROP TABLE password_resets").await;
        let (s, _, _) = t.post("/forgot", "email=rstfail%40t.id").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

        // resend create-verification failure (unverified user)
        let mut t = testsupport::T::new(true);
        let (s, _, _) = t.post("/register", "email=rs%40t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        drop_table(&t, "DROP TABLE email_verifications").await;
        let (s, _, _) = t.post("/verify-resend", "email=rs%40t.id").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn trigger_abort_500s_and_rolls_back() {
        // reset: abort the UPDATE on users -> whole tx fails
        let mut t = testsupport::T::login("rstw@t.id").await;
        let raw = make_reset_token(&t, "rstw@t.id").await;
        drop_table(&t, "CREATE TRIGGER no_upd BEFORE UPDATE ON users BEGIN SELECT RAISE(ABORT, 'nope'); END").await;
        let (s, _, _) = t.post("/reset", &format!("token={raw}&password=newpassword123")).await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

        // verify: abort the UPDATE on users -> whole tx fails
        let mut t = testsupport::T::new(true);
        let (s, _, _) = t.post("/register", "email=meu%40t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let raw = make_verify_token(&t, "meu@t.id").await;
        drop_table(&t, "CREATE TRIGGER no_vupd BEFORE UPDATE ON users BEGIN SELECT RAISE(ABORT, 'nope'); END").await;
        let (s, _) = t.get(&format!("/verify?token={raw}")).await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    }
}
