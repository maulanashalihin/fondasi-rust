//! Device authorization flow (RFC 8628): an agent/CLI creates a pending
//! code, the signed-in user approves it on `/device`, and the agent polls
//! once to receive its named API token. The raw key is never shown in a
//! browser — approval only parks it for the single successful poll.

use std::collections::HashMap;

use axum::{
    Router,
    extract::{Form, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;

use super::{AppState, Ctx, now_secs};
use crate::{auth, db, middleware as mw, templates};

pub const DEVICE_TTL_SECS: i64 = 600;
pub const POLL_INTERVAL_SECS: i64 = 5;

pub fn machine_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/device/start", post(start))
        .route("/api/v1/device/token", post(token_poll))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/device", get(page))
        .route("/device/approve", post(approve))
        .route("/device/deny", post(deny))
}

fn json_err(status: StatusCode, msg: &str) -> impl IntoResponse {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    (status, h, format!("{{\"success\":false,\"error\":\"{msg}\"}}"))
}

fn json_ok(v: serde_json::Value) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], v.to_string())
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn gen_user_code() -> String {
    use rand::Rng;
    // Unambiguous alphabet (no 0/O, 1/I/L) so codes survive being read aloud.
    const ABC: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    let raw: String = (0..8).map(|_| ABC[rng.gen_range(0..ABC.len())] as char).collect();
    format!("{}-{}", &raw[..4], &raw[4..])
}

/// Accept codes with/without the dash, any case (agent prints, user types).
fn normalize_user_code(s: &str) -> String {
    let clean: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>().to_uppercase();
    if clean.len() == 8 {
        format!("{}-{}", &clean[..4], &clean[4..])
    } else {
        clean
    }
}

fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() { "Unnamed device".to_string() } else { cleaned }
}

#[derive(Deserialize, Default)]
struct StartBody {
    #[serde(default)]
    client_name: String,
}

async fn start(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Option<axum::Json<StartBody>>,
) -> impl IntoResponse {
    let name = sanitize_name(body.map(|b| b.0.client_name).unwrap_or_default().as_str());
    let ip = mw::ip::real_ip(&headers, None, s.cfg.trust_proxy);
    let ua: String = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect();
    let now = now_secs();
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::device::purge_expired(c, now)).await;
    let base = s.cfg.base_url.trim_end_matches('/').to_string();
    for _ in 0..5 {
        let raw_code = random_hex(24);
        let device_hash = auth::token::hash_token(&raw_code);
        let user_code = gen_user_code();
        let (n2, ip2, ua2, uc2) = (name.clone(), ip.clone(), ua.clone(), user_code.clone());
        let pool = s.pool.clone();
        let created = db::write(&pool, move |c| {
            db::device::create(c, &device_hash, &uc2, &n2, &ip2, &ua2, now + DEVICE_TTL_SECS, now)
        })
        .await;
        if created.is_ok() {
            return json_ok(serde_json::json!({
                "success": true,
                "device_code": raw_code,
                "user_code": user_code,
                "verification_url": format!("{base}/device?code={user_code}"),
                "expires_in": DEVICE_TTL_SECS,
                "interval": POLL_INTERVAL_SECS,
            }))
            .into_response();
        }
    }
    json_err(StatusCode::INTERNAL_SERVER_ERROR, "could not start device flow").into_response()
}

#[derive(Deserialize, Default)]
struct TokenBody {
    #[serde(default)]
    device_code: String,
}

async fn token_poll(State(s): State<AppState>, axum::Json(b): axum::Json<TokenBody>) -> impl IntoResponse {
    if b.device_code.trim().is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "invalid device_code").into_response();
    }
    let now = now_secs();
    let hash = auth::token::hash_token(b.device_code.trim());
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::device::by_hash(c, &hash)).await.unwrap_or(None);
    let Some(d) = row else {
        return json_err(StatusCode::BAD_REQUEST, "expired_token").into_response();
    };
    if now > d.expires_at {
        let pool = s.pool.clone();
        let _ = db::write(&pool, move |c| db::device::purge_expired(c, now)).await;
        return json_err(StatusCode::BAD_REQUEST, "expired_token").into_response();
    }
    match d.status.as_str() {
        "pending" => {
            let slow = d.last_polled_at > 0 && now - d.last_polled_at < POLL_INTERVAL_SECS;
            let pool = s.pool.clone();
            let id = d.id;
            let _ = db::write(&pool, move |c| db::device::mark_polled(c, id, now)).await;
            if slow {
                json_err(StatusCode::TOO_MANY_REQUESTS, "slow_down").into_response()
            } else {
                json_err(StatusCode::PRECONDITION_REQUIRED, "authorization_pending").into_response()
            }
        }
        "denied" => {
            let pool = s.pool.clone();
            let id = d.id;
            let _ = db::write(&pool, move |c| db::device::delete(c, id)).await;
            json_err(StatusCode::BAD_REQUEST, "access_denied").into_response()
        }
        "approved" => {
            let pool = s.pool.clone();
            let id = d.id;
            match db::write(&pool, move |c| db::device::consume(c, id)).await.unwrap_or(None) {
                Some(raw) => json_ok(serde_json::json!({
                    "success": true,
                    "access_token": raw,
                    "api_key": raw,
                    "token_type": "Bearer",
                }))
                .into_response(),
                None => json_err(StatusCode::BAD_REQUEST, "expired_token").into_response(),
            }
        }
        _ => json_err(StatusCode::BAD_REQUEST, "expired_token").into_response(),
    }
}

// --- approval page (html group, require_auth applied by the router) ---

#[derive(Deserialize, Default)]
struct CodeForm {
    #[serde(default)]
    user_code: String,
}

fn render_device(ctx: &Ctx, state: &str, row: Option<&db::device::DeviceRow>, code: &str) -> impl IntoResponse {
    let now = now_secs();
    let (client_name, client_ip, user_agent, requested_ago, expires_in_min) = match row {
        Some(d) => {
            let ago = now - d.created_at.min(now);
            let ago_s = if ago < 60 {
                "just now".to_string()
            } else if ago < 3600 {
                format!("{} min ago", ago / 60)
            } else {
                format!("{} h ago", ago / 3600)
            };
            (
                d.client_name.clone(),
                d.client_ip.clone(),
                d.user_agent.clone(),
                ago_s,
                ((d.expires_at - now + 59) / 60).max(0),
            )
        }
        None => (String::new(), String::new(), String::new(), String::new(), 0),
    };
    let body = templates::s(templates::DeviceT {
        state: state.to_string(),
        user_code: row.map(|d| d.user_code.clone()).unwrap_or_else(|| code.to_string()),
        client_name,
        client_ip,
        user_agent,
        requested_ago,
        expires_in_min,
        csrf: ctx.csrf.clone(),
    });
    Html(templates::page(
        &templates::Ctx {
            title: "device",
            desc: "Approve a device sign-in for your agent or CLI.",
            user: ctx.user.clone().map(|u| templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
            csrf: ctx.csrf.clone(),
            flash: ctx.flash.clone(),
        },
        body,
    ))
    .into_response()
}

fn state_for(d: &db::device::DeviceRow, now: i64) -> &'static str {
    if now > d.expires_at {
        "invalid"
    } else {
        match d.status.as_str() {
            "pending" => "pending",
            "approved" => "approved",
            "denied" => "denied",
            _ => "invalid",
        }
    }
}

async fn lookup(s: &AppState, code: &str) -> Option<db::device::DeviceRow> {
    let pool = s.pool.clone();
    let code = code.to_string();
    db::blocking(&pool, move |c| db::device::by_user_code(c, &code)).await.unwrap_or(None)
}

async fn page(State(s): State<AppState>, ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let code = normalize_user_code(q.get("code").map(String::as_str).unwrap_or(""));
    let row = lookup(&s, &code).await;
    let state = row.as_ref().map(|d| state_for(d, now_secs())).unwrap_or("invalid");
    render_device(&ctx, state, row.as_ref(), &code).into_response()
}

async fn approve(State(s): State<AppState>, ctx: Ctx, Form(f): Form<CodeForm>) -> impl IntoResponse {
    let code = normalize_user_code(&f.user_code);
    let Some(uid) = ctx.user.as_ref().map(|u| u.id) else {
        return (StatusCode::SEE_OTHER, [(header::LOCATION, "/login")], String::new()).into_response();
    };
    let now = now_secs();
    let row = lookup(&s, &code).await;
    let Some(d) = row.clone() else {
        return render_device(&ctx, "invalid", None, &code).into_response();
    };
    if state_for(&d, now) != "pending" {
        let st = state_for(&d, now);
        return render_device(&ctx, st, row.as_ref(), &code).into_response();
    }
    // Mint the token and park the raw key for one poll, in one transaction:
    // either both land or neither does.
    let raw = super::api_keys::new_raw_token();
    let hash = auth::token::hash_token(&raw);
    let suffix = super::api_keys::suffix_of(&raw);
    let (did, name) = (d.id, d.client_name.clone());
    let pool = s.pool.clone();
    let made = db::write(&pool, move |c| {
        let tx = c.transaction()?;
        db::tokens::create(&tx, uid, &name, &hash, &suffix)?;
        if !db::device::approve(&tx, did, uid, &raw, now)? {
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.commit()?;
        Ok::<_, rusqlite::Error>(())
    })
    .await;
    if made.is_err() {
        return render_device(&ctx, "invalid", row.as_ref(), &code).into_response();
    }
    let row = lookup(&s, &code).await;
    render_device(&ctx, "approved", row.as_ref(), &code).into_response()
}

async fn deny(State(s): State<AppState>, ctx: Ctx, Form(f): Form<CodeForm>) -> impl IntoResponse {
    let code = normalize_user_code(&f.user_code);
    let row = lookup(&s, &code).await;
    if let Some(d) = &row {
        if state_for(d, now_secs()) == "pending" {
            let pool = s.pool.clone();
            let id = d.id;
            let _ = db::write(&pool, move |c| db::device::deny(c, id)).await;
        }
    }
    let row = lookup(&s, &code).await;
    let state = row.as_ref().map(|d| state_for(d, now_secs())).unwrap_or("invalid");
    render_device(&ctx, state, row.as_ref(), &code).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    async fn call(t: &mut testsupport::T, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
        use axum::body::Body;
        use tower::ServiceExt;
        let req = axum::http::Request::builder()
            .uri(uri)
            .method(method)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.unwrap_or("").to_string()))
            .unwrap();
        let resp = t.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 512 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Register + verify + login on the SAME state (T::login owns a fresh
    /// DB, which would not contain the device row under test).
    async fn login_same_state(t: &mut testsupport::T, email: &str) {
        let (s, _, _) = t.post("/register", &format!("email={email}&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = t.state.pool.clone();
        let email2 = email.to_string();
        crate::db::write(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email=?", [email2], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _) = t.get(&format!("/verify?token={raw}")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, _) = t.post("/login", &format!("email={email}&password=password123")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }

    fn code_of(start_body: &str) -> (String, String) {
        let v: serde_json::Value = serde_json::from_str(start_body).unwrap();
        (
            v["device_code"].as_str().unwrap().to_string(),
            v["verification_url"].as_str().unwrap().to_string(),
        )
    }

    #[tokio::test]
    async fn device_flow_happy_path() {
        let mut t = testsupport::T::new(true);
        let (s, b) = call(&mut t, "POST", "/api/v1/device/start", Some("{\"client_name\":\"OpenCode test\"}")).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let (device_code, verify_url) = code_of(&b);
        let user_code = verify_url.rsplit("code=").next().unwrap().to_string();
        assert_eq!(user_code.len(), 9, "{user_code}");
        // Poll before approval: pending, then slow_down on an immediate repoll.
        let body = format!("{{\"device_code\":\"{device_code}\"}}");
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body)).await;
        assert!(s == StatusCode::PRECONDITION_REQUIRED && b.contains("authorization_pending"), "{s} {b}");
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body)).await;
        assert!(s == StatusCode::TOO_MANY_REQUESTS && b.contains("slow_down"), "{s} {b}");
        // Approval requires login (and bounces back with a return URL).
        let mut anon = testsupport::T::anon(&t.state);
        let (s, h, _) = anon.post("/device/approve", &format!("user_code={user_code}")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert!(h.get("location").unwrap().to_str().unwrap().starts_with("/login?next="), "{h:?}");
        // Logged-in approval page + approve.
        login_same_state(&mut t, "devflow@t.id").await;
        let (s, b) = t.get(&format!("/device?code={user_code}")).await;
        assert!(s == StatusCode::OK && b.contains("OpenCode test") && b.contains("approve this device"), "{body}: {b}");
        let (s, _, b) = t.post("/device/approve", &format!("user_code={user_code}")).await;
        assert!(s == StatusCode::OK && b.contains("approved"), "{s} {b}");
        // Poll collects the key exactly once; it then works for real.
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body)).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        let key = v["api_key"].as_str().unwrap().to_string();
        assert!(key.starts_with("fondasi_"), "{key}");
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body)).await;
        assert!(s == StatusCode::BAD_REQUEST && b.contains("expired_token"), "{s} {b}");
        {
            use axum::body::Body;
            use tower::ServiceExt;
            let req = axum::http::Request::builder()
                .uri("/api/v1/todos")
                .method("POST")
                .header(axum::http::header::AUTHORIZATION, format!("Bearer {key}"))
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from("{\"title\":\"From device flow\"}"))
                .unwrap();
            let resp = t.app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
        }
        // The minted token is listed (named) on the API keys page.
        let (s, b) = t.get("/settings/api-keys").await;
        assert!(s == StatusCode::OK && b.contains("OpenCode test"), "{b}");
    }

    #[tokio::test]
    async fn device_deny_and_expiry() {
        let mut t = testsupport::T::new(true);
        let (s, b) = call(&mut t, "POST", "/api/v1/device/start", Some("{\"client_name\":\"Deny Me\"}")).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let (device_code, verify_url) = code_of(&b);
        let user_code = verify_url.rsplit("code=").next().unwrap().to_string();
        login_same_state(&mut t, "devdeny@t.id").await;
        let (s, _, b) = t.post("/device/deny", &format!("user_code={user_code}")).await;
        assert!(s == StatusCode::OK && b.contains("denied"), "{s} {b}");
        let body = format!("{{\"device_code\":\"{device_code}\"}}");
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body)).await;
        assert!(s == StatusCode::BAD_REQUEST && b.contains("access_denied"), "{s} {b}");
        // Expired codes read as invalid everywhere.
        let (s, b) = call(&mut t, "POST", "/api/v1/device/start", Some("{}")).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let (device_code2, verify_url2) = code_of(&b);
        let user_code2 = verify_url2.rsplit("code=").next().unwrap().to_string();
        let pool = t.state.pool.clone();
        let uc2 = user_code2.clone();
        crate::db::write(&pool, move |c| {
            c.execute("UPDATE device_codes SET expires_at=1 WHERE user_code=?", [&uc2])?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let body2 = format!("{{\"device_code\":\"{device_code2}\"}}");
        let (s, b) = call(&mut t, "POST", "/api/v1/device/token", Some(&body2)).await;
        assert!(s == StatusCode::BAD_REQUEST && b.contains("expired_token"), "{s} {b}");
        let (s, b) = t.get(&format!("/device?code={user_code2}")).await;
        assert!(s == StatusCode::OK && b.contains("code not valid"), "{b}");
    }
}
