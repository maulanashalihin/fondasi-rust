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

use futures_util::TryStreamExt;
use ntex::http::{HeaderMap, StatusCode, header};
use ntex::web::{self, HttpRequest, HttpResponse};

use super::{WorkerState, now_secs};
use crate::{auth, db};

const MAX_BODY: usize = 3 * 1024 * 1024;
const LIST_CAP: i64 = 100;

pub fn register_machine(cfg: &mut web::ServiceConfig<WorkerState, ()>) {
    cfg.service(
        web::resource("/api/v1/todos")
            .route(web::get().to_with_state(todo_list))
            .route(web::post().to_with_state(todo_create)),
    );
    cfg.service(
        web::resource("/api/v1/todos/{id}")
            .route(web::get().to_with_state(todo_get))
            .route(web::put().to_with_state(todo_update))
            .route(web::delete().to_with_state(todo_delete)),
    );
    cfg.service(
        web::resource("/api/v1/notes")
            .route(web::get().to_with_state(note_list))
            .route(web::post().to_with_state(note_create)),
    );
    cfg.service(
        web::resource("/api/v1/notes/{id}")
            .route(web::get().to_with_state(note_get))
            .route(web::put().to_with_state(note_update))
            .route(web::delete().to_with_state(note_delete)),
    );
}

fn json_err(status: StatusCode, msg: &str) -> HttpResponse {
    HttpResponse::Ok()
        .status(status)
        .content_type("application/json")
        .body(format!("{{\"success\":false,\"error\":\"{msg}\"}}"))
}

fn json_ok(v: serde_json::Value) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json")
        .body(v.to_string())
}

fn json_status(status: StatusCode, v: serde_json::Value) -> HttpResponse {
    HttpResponse::Ok()
        .status(status)
        .content_type("application/json")
        .body(v.to_string())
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
async fn api_user(s: &WorkerState, headers: &HeaderMap) -> Result<i64, HttpResponse> {
    let Some(raw) = bearer(headers) else {
        return Err(json_err(StatusCode::UNAUTHORIZED, "authentication required"));
    };
    if !raw.starts_with("fondasi_") {
        return Err(json_err(StatusCode::UNAUTHORIZED, "authentication required"));
    }
    let hash = auth::token::hash_token(&raw);
    let token = s.read(|c| db::tokens::by_hash(c, &hash)).unwrap_or(None);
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
async fn parse_body(
    headers: &HeaderMap,
    mut payload: web::types::Payload,
) -> Result<Fields, (StatusCode, String)> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("multipart/form-data") {
        // Multipart clients stream whole text bodies; cap explicitly.
        let mut mp = ntex_multipart::Multipart::new(headers, payload.into_inner());
        let mut fields = Fields::new();
        let mut total = 0usize;
        while let Some(mut field) = mp
            .try_next()
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        {
            let name = field.name().unwrap_or("").to_string();
            let mut bytes = Vec::new();
            while let Some(chunk) = field
                .try_next()
                .await
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
            {
                total += chunk.len();
                if total > MAX_BODY {
                    return Err((StatusCode::PAYLOAD_TOO_LARGE, "request body too large".into()));
                }
                bytes.extend_from_slice(&chunk);
            }
            if !name.is_empty() {
                fields.insert(name, String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        return Ok(fields);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = payload.recv().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(_) => return Err((StatusCode::PAYLOAD_TOO_LARGE, "request body too large".into())),
        };
        if bytes.len() + chunk.len() > MAX_BODY {
            return Err((StatusCode::PAYLOAD_TOO_LARGE, "request body too large".into()));
        }
        bytes.extend_from_slice(&chunk);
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

async fn todo_list(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let rows = s.read(|c| db::todos::list_page(c, uid, LIST_CAP, 0)).unwrap_or_default();
    let todos: Vec<_> = rows.iter().map(todo_json).collect();
    let n = todos.len();
    json_ok(serde_json::json!({"success": true, "todos": todos, "count": n}))
}

async fn todo_create(s: &WorkerState, _: (), req: HttpRequest, payload: web::types::Payload) -> HttpResponse {
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let f = match parse_body(req.headers(), payload).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m),
    };
    let title = f.get("title").cloned().unwrap_or_default();
    let errs = crate::validate::todo(&title);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs));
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
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo create failed"),
    };
    let row = s.read(|c| db::todos::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_status(StatusCode::CREATED, serde_json::json!({"success": true, "todo": todo_json(&r)})),
        None => json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo create failed"),
    }
}

async fn todo_get(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let row = s.read(|c| db::todos::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "todo": todo_json(&r)})),
        None => json_err(StatusCode::NOT_FOUND, "todo not found"),
    }
}

async fn todo_update(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>, payload: web::types::Payload) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let f = match parse_body(req.headers(), payload).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m),
    };
    let current = s.read(|c| db::todos::get(c, id, uid)).unwrap_or(None);
    let Some(cur) = current else {
        return json_err(StatusCode::NOT_FOUND, "todo not found");
    };
    let new_title = f.get("title").cloned().unwrap_or_else(|| cur.title.clone());
    let new_done = done_of(&f);
    if !f.contains_key("title") && new_done.is_none() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "nothing to update");
    }
    let errs = crate::validate::todo(&new_title);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs));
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
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "todo update failed");
    }
    let row = s.read(|c| db::todos::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "todo": todo_json(&r)})),
        None => json_err(StatusCode::NOT_FOUND, "todo not found"),
    }
}

async fn todo_delete(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let exists = s.read(|c| db::todos::get(c, id, uid)).unwrap_or(None).is_some();
    if !exists {
        return json_err(StatusCode::NOT_FOUND, "todo not found");
    }
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::todos::delete(c, id, uid)).await;
    json_ok(serde_json::json!({"success": true, "deleted": true, "id": id}))
}

// --- notes ---

async fn note_list(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let rows = s.read(|c| db::notes::list_page(c, uid, LIST_CAP, 0)).unwrap_or_default();
    let notes: Vec<_> = rows.iter().map(note_json).collect();
    let n = notes.len();
    json_ok(serde_json::json!({"success": true, "notes": notes, "count": n}))
}

async fn note_create(s: &WorkerState, _: (), req: HttpRequest, payload: web::types::Payload) -> HttpResponse {
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let f = match parse_body(req.headers(), payload).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m),
    };
    let title = f.get("title").cloned().unwrap_or_default();
    let body = f.get("body").cloned().unwrap_or_default();
    let errs = crate::validate::note(&title, &body);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs));
    }
    let pool = s.pool.clone();
    let (t2, b2) = (title.clone(), body.clone());
    let made = db::write(&pool, move |c| db::notes::create(c, uid, &t2, &b2)).await;
    let id = match made {
        Ok(id) => id,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "note create failed"),
    };
    let row = s.read(|c| db::notes::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_status(StatusCode::CREATED, serde_json::json!({"success": true, "note": note_json(&r)})),
        None => json_err(StatusCode::INTERNAL_SERVER_ERROR, "note create failed"),
    }
}

async fn note_get(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let row = s.read(|c| db::notes::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "note": note_json(&r)})),
        None => json_err(StatusCode::NOT_FOUND, "note not found"),
    }
}

async fn note_update(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>, payload: web::types::Payload) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let f = match parse_body(req.headers(), payload).await {
        Ok(f) => f,
        Err((st, m)) => return json_err(st, &m),
    };
    let current = s.read(|c| db::notes::get(c, id, uid)).unwrap_or(None);
    let Some(cur) = current else {
        return json_err(StatusCode::NOT_FOUND, "note not found");
    };
    if !f.contains_key("title") && !f.contains_key("body") {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, "nothing to update");
    }
    let title = f.get("title").cloned().unwrap_or_else(|| cur.title.clone());
    let body = f.get("body").cloned().unwrap_or_else(|| cur.body.clone());
    let errs = crate::validate::note(&title, &body);
    if !errs.is_empty() {
        return json_err(StatusCode::UNPROCESSABLE_ENTITY, &first_err(&errs));
    }
    let pool = s.pool.clone();
    let (t2, b2) = (title.clone(), body.clone());
    let _ = db::write(&pool, move |c| db::notes::update(c, id, uid, &t2, &b2)).await;
    let row = s.read(|c| db::notes::get(c, id, uid)).unwrap_or(None);
    match row {
        Some(r) => json_ok(serde_json::json!({"success": true, "note": note_json(&r)})),
        None => json_err(StatusCode::NOT_FOUND, "note not found"),
    }
}

async fn note_delete(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let id = id.into_inner();
    let Ok(uid) = api_user(s, req.headers()).await else {
        return json_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let exists = s.read(|c| db::notes::get(c, id, uid)).unwrap_or(None).is_some();
    if !exists {
        return json_err(StatusCode::NOT_FOUND, "note not found");
    }
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::notes::delete(c, id, uid)).await;
    json_ok(serde_json::json!({"success": true, "deleted": true, "id": id}))
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use ntex::http::StatusCode;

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

    async fn call(t: &mut testsupport::T, method: &str, uri: &str, key: Option<&str>, ct: Option<&str>, body: &str) -> (StatusCode, String) {
        let mut extra: Vec<(&str, String)> = Vec::new();
        if let Some(k) = key {
            extra.push(("authorization", format!("Bearer {k}")));
        }
        let body_opt = if body.is_empty() && ct.is_none() {
            None
        } else {
            Some((ct.unwrap_or("application/json"), body.as_bytes()))
        };
        let (s, _, b) = t.request_with(method, uri, body_opt, &extra).await;
        (s, b)
    }

    #[ntex::test]
    async fn v1_auth_and_todo_crud() {
        let mut t = testsupport::T::new(false).await;
        let raw = "fondasi_testtoken0123456789abcdef";
        let uid = mint(&t, "api@t.id", raw).await;
        let other_raw = "fondasi_othertoken0123456789abcde";
        mint(&t, "api2@t.id", other_raw).await;

        // No key / wrong prefix / garbage key all 401, same shape.
        for key in [None, Some("nope"), Some("fondasi_wrong"), Some("slugpost_x")] {
            let (s, b) = call(&mut t, "GET", "/api/v1/todos", key, None, "").await;
            assert!(s == StatusCode::UNAUTHORIZED && b.contains("authentication required"), "{key:?} {s} {b}");
        }

        // Create (JSON) -> 201 with done honored.
        let (s, b) = call(&mut t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), "{\"title\":\"ship it\",\"done\":true}").await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        let id = v["todo"]["id"].as_i64().unwrap();
        assert_eq!(v["todo"]["done"], true);

        // Validation: empty title and binary title both 422.
        let (s, b) = call(&mut t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), "{\"title\":\"\"}").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("title required"), "{s} {b}");
        let bin = "\u{1}".repeat(60);
        let bin_body = serde_json::json!({"title": bin}).to_string();
        let (s, b) = call(&mut t, "POST", "/api/v1/todos", Some(raw), Some("application/json"), &bin_body).await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("binary"), "{s} {b}");

        // Owner isolation: the other token gets 404, not 403.
        let (s, _) = call(&mut t, "GET", &format!("/api/v1/todos/{id}"), Some(other_raw), None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, b) = call(&mut t, "GET", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("ship it"), "{s} {b}");

        // Partial PUT: flip done only, title preserved; empty PUT 422.
        let (s, b) = call(&mut t, "PUT", &format!("/api/v1/todos/{id}"), Some(raw), Some("application/json"), "{\"done\":false}").await;
        assert!(s == StatusCode::OK && b.contains("\"done\":false") && b.contains("ship it"), "{s} {b}");
        let (s, b) = call(&mut t, "PUT", &format!("/api/v1/todos/{id}"), Some(raw), Some("application/json"), "{}").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("nothing to update"), "{s} {b}");

        // List + touch (last_used stamped by the hourly touch).
        let (s, b) = call(&mut t, "GET", "/api/v1/todos", Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("\"count\":1"), "{s} {b}");
        let touched: i64 = testsupport::q(&t.state, &format!("SELECT COALESCE(last_used_at,0) FROM api_tokens WHERE user_id={uid}")).await;
        assert!(touched > 0, "last_used_at touched");

        // Delete, then 404s.
        let (s, _) = call(&mut t, "DELETE", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::OK);
        let (s, _) = call(&mut t, "GET", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _) = call(&mut t, "DELETE", &format!("/api/v1/todos/{id}"), Some(raw), None, "").await;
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
        let (s, _) = call(&mut t, "GET", "/api/v1/todos", Some(raw), None, "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    #[ntex::test]
    async fn v1_notes_and_multipart_create() {
        let mut t = testsupport::T::new(false).await;
        let raw = "fondasi_multipart0123456789abcde";
        mint(&t, "mp@t.id", raw).await;

        // curl-only lane: multipart form create.
        let boundary = "----fondasi-test-boundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nmultipart note\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\nhello from curl\r\n\
             --{boundary}--\r\n"
        );
        let (s, b) = call(&mut t, "POST", "/api/v1/notes", Some(raw), Some(&format!("multipart/form-data; boundary={boundary}")), &body).await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        let id = v["note"]["id"].as_i64().unwrap();
        assert_eq!(v["note"]["body"], "hello from curl");

        // Partial PUT keeps the untouched field.
        let (s, b) = call(&mut t, "PUT", &format!("/api/v1/notes/{id}"), Some(raw), Some("application/json"), "{\"body\":\"edited\"}").await;
        assert!(s == StatusCode::OK && b.contains("multipart note") && b.contains("edited"), "{s} {b}");

        // Urlencoded create works too (curl -d without -F).
        let (s, b) = call(&mut t, "POST", "/api/v1/notes", Some(raw), Some("application/x-www-form-urlencoded"), "title=form+note&body=hi+there").await;
        assert!(s == StatusCode::CREATED && b.contains("form note"), "{s} {b}");

        let (s, b) = call(&mut t, "GET", "/api/v1/notes", Some(raw), None, "").await;
        assert!(s == StatusCode::OK && b.contains("\"count\":2"), "{s} {b}");
        let (s, _) = call(&mut t, "DELETE", &format!("/api/v1/notes/{id}"), Some(raw), None, "").await;
        assert_eq!(s, StatusCode::OK);
    }
}
