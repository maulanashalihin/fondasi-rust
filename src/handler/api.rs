//! REST API v1 (Bearer-only, no session/CSRF — lives in the machine
//! group). Named personal tokens (`fondasi_…`, see `db::tokens`); the
//! device flow in `handler::device` mints them after browser approval.
//!
//! Resource surface is deliberately the boilerplate's own example
//! domains (todos, notes), owner-scoped: another user's row is a 404,
//! never a 403 (no existence leak). Create/update accept JSON,
//! multipart/form-data, or urlencoded forms — all three shape into the
//! same field map and the same validation path, so curl-only clients
//! (`curl -F title=… -H "Authorization: Bearer …"`) need no runtime.
//! Error shape: `{"success":false,"error":"…"}`; validation is 422.

use std::collections::HashMap;

use axum::{
    Router,
    extract::{FromRequest, Multipart, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::get,
};

use super::{AppState, now_secs};
use crate::{auth, db};

const MAX_BODY: usize = 3 * 1024 * 1024;
const LIST_CAP: i64 = 100;

pub fn v1_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/todos", get(todo_list).post(todo_create))
        .route("/api/v1/todos/{id}", get(todo_get).put(todo_update).delete(todo_delete))
        .route("/api/v1/notes", get(note_list).post(note_create))
        .route("/api/v1/notes/{id}", get(note_get).put(note_update).delete(note_delete))
        // Multipart clients stream whole text bodies; cap explicitly
        // instead of axum's 2 MB default.
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
}

fn json_err(status: StatusCode, msg: &str) -> impl IntoResponse {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    (status, h, format!("{{\"success\":false,\"error\":\"{msg}\"}}"))
}

fn json_ok(v: serde_json::Value) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], v.to_string())
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// User id for a personal API token (`fondasi_…`), or 401. Revoked
/// tokens fail here exactly like unknown ones (no oracle).
async fn api_user(s: &AppState, headers: &HeaderMap) -> Result<i64, impl IntoResponse> {
    let Some(raw) = bearer(headers) else {
        return Err(json_err(StatusCode::UNAUTHORIZED, "authentication required"));
    };
    if !raw.starts_with("fondasi_") {
        return Err(json_err(StatusCode::UNAUTHORIZED, "authentication required"));
    }
    let hash = auth::token::hash_token(&raw);
    let pool = s.pool.clone();
    let hash2 = hash.clone();
    let token = db::blocking(&pool, move |c| db::tokens::by_hash(c, &hash2)).await.unwrap_or(None);
    let Some(tok) = token else {
        return Err(json_err(StatusCode::UNAUTHORIZED, "authentication required"));
    };
    // Refresh last-used at most hourly — the hot path stays read-only
    // in the common case.
    if now_secs() - tok.last_used_at > 3600 {
        let pool = s.pool.clone();
        let _ = db::write(&pool, move |c| db::tokens::touch(c, tok.id, now_secs())).await;
    }
    Ok(tok.user_id)
}

type Fields = HashMap<String, String>;

/// Parse a create/update body (multipart | urlencoded | JSON) into one
/// field map. Multipart exists so a curl-only client can create rows
/// without escaping JSON by hand.
async fn parse_body(req: Request) -> Result<Fields, (StatusCode, String)> {
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, &())
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        let mut fields = Fields::new();
        while let Some(field) = mp.next_field().await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))? {
            let name = field.name().unwrap_or("").to_string();
            let bytes = field.bytes().await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            if bytes.len() > MAX_BODY {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "request body too large".into()));
            }
            if !name.is_empty() {
                fields.insert(name, String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        return Ok(fields);
    }
    let bytes = axum::body::to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if bytes.len() > MAX_BODY {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "request body too large".into()));
    }
    if ct.contains("application/x-www-form-urlencoded") {
        let text = String::from_utf8_lossy(&bytes);
        let mut fields = Fields::new();
        for pair in text.split('&') {
            if pair.is_empty() {
                continue;
            }
            let mut kv = pair.splitn(2, '=');
            let k = super::pct_decode(kv.next().unwrap_or(""));
            let v = super::pct_decode(kv.next().unwrap_or(""));
            if !k.is_empty() {
                fields.insert(k, v);
            }
        }
        return Ok(fields);
    }
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Fields::new());
    }
    let v: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid JSON body".to_string()))?;
    let mut fields = Fields::new();
    if let serde_json::Value::Object(map) = v {
        for (k, val) in map {
            let s = match val {
                serde_json::Value::String(s) => s,
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                _ => continue,
            };
            fields.insert(k, s);
        }
    }
    Ok(fields)
}

fn done_of(f: &Fields) -> Option<bool> {
    match f.get("done").map(String::as_str) {
        Some("true") | Some("1") => Some(true),
        Some("false") | Some("0") => Some(false),
        _ => None,
    }
}

fn first_err(errs: &crate::validate::Errors) -> String {
    for field in ["title", "body"] {
        let m = crate::validate::get(errs, field);
        if !m.is_empty() {
            return m.to_string();
        }
    }
    errs.values().next().cloned().unwrap_or_else(|| "invalid input".to_string())
}

fn todo_json(t: &db::todos::TodoRow) -> serde_json::Value {
    serde_json::json!({"id": t.id, "title": t.title, "done": t.done})
}

fn note_json(n: &db::notes::NoteRow) -> serde_json::Value {
    serde_json::json!({"id": n.id, "title": n.title, "body": n.body})
}

// --- todos ---

async fn todo_list(State(s): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let rows = db::blocking(&pool, move |c| db::todos::list_page(c, uid, LIST_CAP, 0)).await.unwrap_or_default();
    let todos: Vec<_> = rows.iter().map(todo_json).collect();
    let n = todos.len();
    json_ok(serde_json::json!({"success": true, "todos": todos, "count": n})).into_response()
}

async fn todo_create(State(s): State<AppState>, headers: HeaderMap, req: Request) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let f = match parse_body(req).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m).into_response(),
    };
    let title = f.get("title").cloned().unwrap_or_default();
    let errs = crate::validate::todo(&title);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs)).into_response();
    }
    let done = done_of(&f);
    let pool = s.pool.clone();
    let title2 = title.clone();
    let made = db::write(&pool, move |c| {
        let id = db::todos::create(c, uid, &title2)?;
        if let Some(d) = done {
            db::todos::set_done(c, id, uid, d)?;
        }
        Ok::<_, rusqlite::Error>(id)
    })
    .await;
    let id = match made {
        Ok(id) => id,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo create failed").into_response(),
    };
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::todos::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => (StatusCode::CREATED, json_ok(serde_json::json!({"success": true, "todo": todo_json(&r)}))).into_response(),
        None => json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo create failed").into_response(),
    }
}

async fn todo_get(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::todos::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "todo": todo_json(&r)})).into_response(),
        None => json_err(StatusCode::NOT_FOUND, "todo not found").into_response(),
    }
}

async fn todo_update(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, req: Request) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let f = match parse_body(req).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m).into_response(),
    };
    let pool = s.pool.clone();
    let current = db::blocking(&pool, move |c| db::todos::get(c, id, uid)).await.unwrap_or(None);
    let Some(cur) = current else {
        return json_err(StatusCode::NOT_FOUND, "todo not found").into_response();
    };
    let new_title = f.get("title").cloned().unwrap_or_else(|| cur.title.clone());
    let new_done = done_of(&f);
    if !f.contains_key("title") && new_done.is_none() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "nothing to update").into_response();
    }
    let errs = crate::validate::todo(&new_title);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs)).into_response();
    }
    let has_title = f.contains_key("title");
    let pool = s.pool.clone();
    let title2 = new_title.clone();
    let wrote = db::write(&pool, move |c| {
        if has_title {
            db::todos::update_title(c, id, uid, &title2)?;
        }
        if let Some(d) = new_done {
            db::todos::set_done(c, id, uid, d)?;
        }
        Ok::<_, rusqlite::Error>(())
    })
    .await;
    if wrote.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo update failed").into_response();
    }
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::todos::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "todo": todo_json(&r)})).into_response(),
        None => json_err(StatusCode::NOT_FOUND, "todo not found").into_response(),
    }
}

async fn todo_delete(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let exists = db::blocking(&pool, move |c| db::todos::get(c, id, uid)).await.unwrap_or(None).is_some();
    if !exists {
        return json_err(StatusCode::NOT_FOUND, "todo not found").into_response();
    }
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::todos::delete(c, id, uid)).await;
    json_ok(serde_json::json!({"success": true, "deleted": true, "id": id})).into_response()
}

// --- notes ---

async fn note_list(State(s): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let rows = db::blocking(&pool, move |c| db::notes::list_page(c, uid, LIST_CAP, 0)).await.unwrap_or_default();
    let notes: Vec<_> = rows.iter().map(note_json).collect();
    let n = notes.len();
    json_ok(serde_json::json!({"success": true, "notes": notes, "count": n})).into_response()
}

async fn note_create(State(s): State<AppState>, headers: HeaderMap, req: Request) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let f = match parse_body(req).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m).into_response(),
    };
    let title = f.get("title").cloned().unwrap_or_default();
    let body = f.get("body").cloned().unwrap_or_default();
    let errs = crate::validate::note(&title, &body);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs)).into_response();
    }
    let pool = s.pool.clone();
    let (t2, b2) = (title.clone(), body.clone());
    let made = db::write(&pool, move |c| db::notes::create(c, uid, &t2, &b2)).await;
    let id = match made {
        Ok(id) => id,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "note create failed").into_response(),
    };
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::notes::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => (StatusCode::CREATED, json_ok(serde_json::json!({"success": true, "note": note_json(&r)}))).into_response(),
        None => json_err(StatusCode::INTERNAL_SERVER_ERROR, "note create failed").into_response(),
    }
}

async fn note_get(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::notes::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "note": note_json(&r)})).into_response(),
        None => json_err(StatusCode::NOT_FOUND, "note not found").into_response(),
    }
}

async fn note_update(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, req: Request) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let f = match parse_body(req).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m).into_response(),
    };
    let pool = s.pool.clone();
    let current = db::blocking(&pool, move |c| db::notes::get(c, id, uid)).await.unwrap_or(None);
    let Some(cur) = current else {
        return json_err(StatusCode::NOT_FOUND, "note not found").into_response();
    };
    if !f.contains_key("title") && !f.contains_key("body") {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "nothing to update").into_response();
    }
    let title = f.get("title").cloned().unwrap_or_else(|| cur.title.clone());
    let body = f.get("body").cloned().unwrap_or_else(|| cur.body.clone());
    let errs = crate::validate::note(&title, &body);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs)).into_response();
    }
    let pool = s.pool.clone();
    let (t2, b2) = (title.clone(), body.clone());
    let _ = db::write(&pool, move |c| db::notes::update(c, id, uid, &t2, &b2)).await;
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::notes::get(c, id, uid)).await.unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "note": note_json(&r)})).into_response(),
        None => json_err(StatusCode::NOT_FOUND, "note not found").into_response(),
    }
}

async fn note_delete(State(s): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> impl IntoResponse {
    let Ok(uid) = api_user(&s, &headers).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required").into_response();
    };
    let pool = s.pool.clone();
    let exists = db::blocking(&pool, move |c| db::notes::get(c, id, uid)).await.unwrap_or(None).is_some();
    if !exists {
        return json_err(StatusCode::NOT_FOUND, "note not found").into_response();
    }
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::notes::delete(c, id, uid)).await;
    json_ok(serde_json::json!({"success": true, "deleted": true, "id": id})).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    /// Mint a token directly in the DB (user + token), bypassing HTTP.
    async fn mint(t: &testsupport::T, email: &str, raw: &str) -> i64 {
        let hash = crate::auth::token::hash_token(raw);
        let suffix: String = raw.chars().rev().take(4).collect::<String>().chars().rev().collect();
        let pool = t.state.pool.clone();
        let (email, hash) = (email.to_string(), hash);
        crate::db::write(&pool, move |c| {
            let uid = crate::db::users::create(c, &email, "", "h")?;
            crate::db::tokens::create(c, uid, "test", &hash, &suffix)?;
            Ok::<_, rusqlite::Error>(uid)
        })
        .await
        .unwrap()
    }

    async fn call(t: &testsupport::T, method: &str, uri: &str, key: Option<&str>, ct: Option<&str>, body: &str) -> (StatusCode, String) {
        use axum::body::Body;
        use tower::ServiceExt;
        let mut b = axum::http::Request::builder().uri(uri).method(method);
        if let Some(k) = key {
            b = b.header(axum::http::header::AUTHORIZATION, format!("Bearer {k}"));
        }
        if let Some(ct) = ct {
            b = b.header(axum::http::header::CONTENT_TYPE, ct);
        }
        let resp = t.app.clone().oneshot(b.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 512 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn v1_auth_and_todo_crud() {
        let t = testsupport::T::new(false);
        let raw = "fondasi_testtoken0123456789abcdef";
        let uid = mint(&t, "api@t.id", raw).await;
        let other_raw = "fondasi_othertoken0123456789abcde";
        mint(&t, "api2@t.id", other_raw).await;

        // No key / wrong prefix / garbage key all 401, same shape.
        for key in [None, Some("nope"), Some("fondasi_wrong"), Some("slugpost_x")] {
            let (s, b) = call(&t, "GET", "/api/v1/todos", key, None, "").await;
            assert!(s == StatusCode::UNAUTHORIZED && b.contains("authentication required"), "{key:?} {s} {b}");
        }

        // Create (JSON) -> 201 with done honored.
        let (s, b) = call(&t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), "{\"title\":\"ship it\",\"done\":true}").await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        let id = v["todo"]["id"].as_i64().unwrap();
        assert_eq!(v["todo"]["done"], true);

        // Validation: empty title and binary title both 422.
        let (s, b) = call(&t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), "{\"title\":\"\"}").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("title required"), "{s} {b}");
        let bin = "\u{1}".repeat(60);
        let bin_body = serde_json::json!({"title": bin}).to_string();
        let (s, b) = call(&t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), &bin_body).await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("binary"), "{s} {b}");

        // Owner isolation: the other token gets 404, not 403.
        let (s, _) = call(&t, "GET", &format!("/api/v1/todos/{id}"), Some(other_raw), None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, b) = call(&t, "GET", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("ship it"), "{s} {b}");

        // Partial PUT: flip done only, title preserved; empty PUT 422.
        let (s, b) = call(&t, "PUT", &format!("/api/v1/todos/{id}"), Some(raw), Some("application/json"), "{\"done\":false}").await;
        assert!(s == StatusCode::OK && b.contains("\"done\":false") && b.contains("ship it"), "{s} {b}");
        let (s, b) = call(&t, "PUT", &format!("/api/v1/todos/{id}"), Some(raw), Some("application/json"), "{}").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("nothing to update"), "{s} {b}");

        // List + touch (last_used stamped by the hourly touch).
        let (s, b) = call(&t, "GET", "/api/v1/todos", Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("\"count\":1"), "{s} {b}");
        let touched: i64 = testsupport::q(&t.state, &format!("SELECT COALESCE(last_used_at,0) FROM api_tokens WHERE user_id={uid}")).await;
        assert!(touched > 0, "last_used_at touched");

        // Delete, then 404s.
        let (s, _) = call(&t, "DELETE", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::OK);
        let (s, _) = call(&t, "GET", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = call(&t, "DELETE", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);

        // Revoked token is dead immediately.
        let pool = t.state.pool.clone();
        crate::db::write(&pool, move |c| {
            let id: i64 = c.query_row("SELECT id FROM api_tokens WHERE user_id=?", [uid], |r| r.get(0))?;
            crate::db::tokens::revoke(c, id, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _) = call(&t, "GET", "/api/v1/todos", Some(raw), None, "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn v1_notes_and_multipart_create() {
        let t = testsupport::T::new(false);
        let raw = "fondasi_multipart0123456789abcde";
        mint(&t, "mp@t.id", raw).await;

        // curl-only lane: multipart form create.
        let boundary = "----fondasi-test-boundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nmultipart note\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\nhello from curl\r\n\
             --{boundary}--\r\n"
        );
        let (s, b) = call(&t, "POST", "/api/v1/notes", Some(raw), Some(&format!("multipart/form-data; boundary={boundary}")), &body).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        let id = v["note"]["id"].as_i64().unwrap();
        assert_eq!(v["note"]["body"], "hello from curl");

        // Partial PUT keeps the untouched field.
        let (s, b) = call(&t, "PUT", &format!("/api/v1/notes/{id}"), Some(raw), Some("application/json"), "{\"body\":\"edited\"}").await;
        assert!(s == StatusCode::OK && b.contains("multipart note") && b.contains("edited"), "{s} {b}");

        // Urlencoded create works too (curl -d without -F).
        let (s, b) = call(&t, "POST", "/api/v1/notes", Some(raw), Some("application/x-www-form-urlencoded"), "title=form+note&body=hi+there").await;
        assert!(s == StatusCode::CREATED && b.contains("form note"), "{s} {b}");

        let (s, b) = call(&t, "GET", "/api/v1/notes", Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("\"count\":2"), "{s} {b}");
        let (s, _) = call(&t, "DELETE", &format!("/api/v1/notes/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::OK);
    }
}
