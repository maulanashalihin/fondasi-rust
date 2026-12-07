use std::collections::HashMap;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;

use super::{AppState, Ctx, json, wants_json};
use crate::{db, templates};

pub const PER_PAGE: i64 = 10;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notes", get(page).post(create))
        .route("/notes/new", get(new_page))
        .route("/notes/{id}/edit", get(edit_page))
        .route("/notes/{id}", post(update))
        .route("/notes/{id}/delete", post(delete))
}

fn page_of(q: &HashMap<String, String>) -> i64 {
    q.get("page").and_then(|p| p.parse().ok()).filter(|&p| p >= 1).unwrap_or(1)
}

fn total_pages(total: i64) -> i64 {
    ((total + PER_PAGE - 1) / PER_PAGE).max(1)
}

pub(super) fn items_of(rows: Vec<db::notes::NoteRow>) -> Vec<templates::NoteItem> {
    rows.into_iter().map(|n| templates::NoteItem { id: n.id, title: n.title, body: n.body }).collect()
}

fn base(q: &str) -> String {
    if q.is_empty() { "/notes?".to_string() } else { format!("/notes?q={q}&") }
}

#[derive(Deserialize, Default)]
struct NoteForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

async fn page(State(s): State<AppState>, ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let query = q.get("q").cloned().unwrap_or_default();
    let page = page_of(&q);
    let pool = s.pool.clone();
    let (rows, total) = if query.is_empty() {
        db::blocking(&pool, move |c| {
            let rows = db::notes::list_page(c, u.id, PER_PAGE, (page - 1) * PER_PAGE)?;
            let total = db::notes::count(c, u.id)?;
            Ok::<_, rusqlite::Error>((rows, total))
        })
        .await
        .unwrap_or_default()
    } else {
        let q2 = query.clone();
        let fq = db::notes::fts_query(&q2);
        db::blocking(&pool, move |c| {
            // FTS5 prefix match first (bm25 ranking); LIKE fallback when the
            // query has no usable tokens (symbols only) or FTS errors.
            if !fq.is_empty() {
                if let Ok(rows) = db::notes::search_page_fts(c, u.id, &fq, PER_PAGE, (page - 1) * PER_PAGE) {
                    let total = db::notes::count_search_fts(c, u.id, &fq).unwrap_or(0);
                    return Ok::<_, rusqlite::Error>((rows, total));
                }
            }
            let rows = db::notes::search_page(c, u.id, &q2, PER_PAGE, (page - 1) * PER_PAGE)?;
            let total = db::notes::count_search(c, u.id, &q2)?;
            Ok::<_, rusqlite::Error>((rows, total))
        })
        .await
        .unwrap_or_default()
    };
    let list = list_html(rows.clone(), &query, &ctx.csrf);
    // htmx live search (hx-get on the form + hx-push-url): swap only #list.
    // Direct visits and no-JS submits get the full page below.
    if ctx.headers.contains_key("hx-request") {
        return Html(list).into_response();
    }
    if s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers) {
        return json(
            StatusCode::OK,
            serde_json::json!({"data": items_of(rows), "q": query, "page": page, "total_pages": total_pages(total), "total": total}),
        )
        .into_response();
    }
    let body = templates::s(templates::NotesT {
        csrf: ctx.csrf.clone(), q: query.clone(), list,
        page, total_pages: total_pages(total), base: base(&query),
    });
    Html(render_page(&ctx, body)).into_response()
}

fn list_html(rows: Vec<db::notes::NoteRow>, q: &str, csrf: &str) -> String {
    let is_empty = rows.is_empty();
    templates::s(templates::NoteListT { csrf: csrf.to_string(), items: items_of(rows), q: q.to_string(), is_empty })
}

fn render_page(ctx: &Ctx, body: String) -> String {
    templates::page(&templates::Ctx {
        title: "notes", desc: "Your searchable notes.", user: ctx.user.clone().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(), flash: ctx.flash.clone(),
    }, body)
}

async fn create(State(s): State<AppState>, ctx: Ctx, axum::Form(f): axum::Form<NoteForm>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let errs = crate::validate::note(&f.title, &f.body);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title");
        let msg = if msg.is_empty() { crate::validate::get(&errs, "body") } else { msg }.to_string();
        if want_json {
            return json(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({"error": msg})).into_response();
        }
        if is_hx {
            return Html(templates::s(templates::ErrorFragmentT { msg })).into_response();
        }
        return (StatusCode::BAD_REQUEST, msg).into_response();
    }
    let (title, body) = (f.title.clone(), f.body.clone());
    let pool = s.pool.clone();
    let id = match db::write(&pool, move |c| db::notes::create(c, u.id, &title, &body)).await {
        Ok(id) => id,
        Err(_) => {
            if want_json {
                return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "note create failed"})).into_response();
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, "note create failed").into_response();
        }
    };
    if want_json {
        return json(
            StatusCode::CREATED,
            serde_json::json!({"data": {"id": id, "title": f.title, "body": f.body}}),
        )
        .into_response();
    }
    if is_hx {
        let pool = s.pool.clone();
        let rows = db::blocking(&pool, move |c| db::notes::list_page(c, u.id, PER_PAGE, 0)).await.unwrap_or_default();
        return Html(list_html(rows, "", &ctx.csrf)).into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/notes".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

async fn new_page(ctx: Ctx) -> impl IntoResponse {
    let body = templates::s(templates::NoteNewT { csrf: ctx.csrf.clone() });
    Html(render_page(&ctx, body)).into_response()
}

async fn edit_page(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>) -> impl IntoResponse {    let u = ctx.user.clone().unwrap();
    let pool = s.pool.clone();
    let row = db::blocking(&pool, move |c| db::notes::get(c, id, u.id)).await.unwrap_or(None);
    let n = match row {
        Some(n) => n,
        None => return (StatusCode::NOT_FOUND, "not found").into_response(),
    };
    let body = templates::s(templates::NoteEditT { csrf: ctx.csrf.clone(), id: n.id, title: n.title, body: n.body });
    Html(render_page(&ctx, body)).into_response()
}

async fn update(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>, axum::Form(f): axum::Form<NoteForm>) -> impl IntoResponse {
    let u = ctx.user.unwrap();
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let errs = crate::validate::note(&f.title, &f.body);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title");
        let msg = if msg.is_empty() { crate::validate::get(&errs, "body") } else { msg }.to_string();
        if want_json {
            return json(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({"error": msg})).into_response();
        }
        return (StatusCode::BAD_REQUEST, msg).into_response();
    }
    let (title, body) = (f.title.clone(), f.body.clone());
    let pool = s.pool.clone();
    if db::write(&pool, move |c| db::notes::update(c, id, u.id, &title, &body)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "note update failed"})).into_response();
        }
        return (StatusCode::INTERNAL_SERVER_ERROR, "note update failed").into_response();
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "updated": true}})).into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/notes".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

async fn delete(State(s): State<AppState>, ctx: Ctx, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>, Path(id): Path<i64>) -> impl IntoResponse {
    let u = ctx.user.unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let pool = s.pool.clone();
    if db::write(&pool, move |c| db::notes::delete(c, id, u.id)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "note delete failed"})).into_response();
        }
        return (StatusCode::INTERNAL_SERVER_ERROR, "note delete failed").into_response();
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "deleted": true}})).into_response();
    }
    if is_hx {
        return StatusCode::OK.into_response();
    }
    let back = match q.get("q") {
        Some(qq) if !qq.is_empty() => format!("/notes?q={qq}"),
        _ => "/notes".to_string(),
    };
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, back.parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn notes_ops() {
        let mut t = testsupport::T::login("notes@t.id").await;
        let (s, _, _) = t.post("/notes", "title=groceries&body=buy+coffee").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, _, _) = t.post("/notes", "title=meeting&body=discuss+roadmap").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, b) = t.get("/notes?q=groceries").await;
        assert!(s == StatusCode::OK && b.contains("buy coffee") && !b.contains("roadmap"), "{b}");
        let (s, b) = t.get("/notes?q=roadmap").await;
        assert!(s == StatusCode::OK && b.contains("meeting"), "{b}");
        // % literal, not a wildcard
        let (s, _, _) = t.post("/notes", "title=100%25&body=x").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, b) = t.get("/notes?q=100%25").await;
        assert!(s == StatusCode::OK && b.contains("100%"), "{b}");
        // edit page + update
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='meeting'").await;
        let (s, b) = t.get(&format!("/notes/{id}/edit")).await;
        assert!(s == StatusCode::OK && b.contains("roadmap"), "{b}");
        let (s, _, _) = t.post(&format!("/notes/{id}"), "title=big+meeting&body=discuss+roadmap").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, b) = t.get("/notes?q=big").await;
        assert!(s == StatusCode::OK && b.contains("big meeting"), "{b}");
        // non-HTMX delete from search -> back to the query
        let (s, h, _) = t.post(&format!("/notes/{id}/delete?q=big"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(axum::http::header::LOCATION).unwrap(), "/notes?q=big");
        // pagination search: 11 notes
        for i in 0..11 {
            let (s, _, _) = t.post("/notes", &format!("title=pageme-{i:02}")).await;
            assert_eq!(s, StatusCode::SEE_OTHER);
        }
        let (s, b) = t.get("/notes?q=pageme&page=2").await;
        assert!(s == StatusCode::OK && b.contains("q=pageme"), "{b}");
        let (s, b) = t.get("/notes").await;
        assert!(s == StatusCode::OK && b.contains("pageme-10"), "{b}");
        // HTMX create
        let (s, b) = t.hx_post("/notes", "title=hx-note").await;
        assert!(s == StatusCode::OK && b.contains("hx-note"), "{b}");
        // HTMX live search: partial only (no layout), with match / no-match
        let (s, b) = t.hx_get("/notes?q=groceries").await;
        assert!(s == StatusCode::OK && b.contains("buy coffee") && !b.contains("<html"), "{b}");
        // HTMX validation: swappable 200 fragment, never a bare 4xx
        let (s, b) = t.hx_post("/notes", "title=").await;
        assert!(s == StatusCode::OK && b.contains("title required") && b.contains("role=\"alert\""), "{b}");
        let (s, b) = t.hx_get("/notes?q=zzz-no-such-note").await;
        assert!(s == StatusCode::OK && b.contains("No notes match your search"), "{b}");
        let (s, b) = t.hx_get("/notes").await;
        assert!(s == StatusCode::OK && b.contains("hx-note") && !b.contains("<html"), "{b}");
        // validation + 404 + anon
        let (s, _, _) = t.post("/notes", "title=").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = t.get("/notes/999999/edit").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, _, _) = t.post("/notes/999999", "title=x").await;
        let _ = s;
        let (s, _) = testsupport::T::anon(&t.state).get("/notes").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }

    #[tokio::test]
    async fn new_page_and_modal_trigger() {
        let mut t = testsupport::T::login("notes-new@t.id").await;
        // fallback page: full render with a plain-POST form (no-JS path)
        let (s, b) = t.get("/notes/new").await;
        assert!(s == StatusCode::OK && b.contains("new note") && b.contains("action=\"/notes\""), "{b}");
        // the fallback shape creates via plain POST -> redirect
        let (s, _, _) = t.post("/notes", "title=from-new-page").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // notes page carries the modal trigger + dialog (progressive enhancement)
        let (s, b) = t.get("/notes").await;
        assert!(s == StatusCode::OK && b.contains("/notes/new") && b.contains("role=\"dialog\""), "{b}");
        // anon is bounced to login
        let (s, _) = testsupport::T::anon(&t.state).get("/notes/new").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }

    #[tokio::test]
    async fn update_requires_title() {
        let mut t = testsupport::T::login("notes-val@t.id").await;
        let (s, _, _) = t.post("/notes", "title=keep&body=x").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='keep'").await;
        let (s, _, _) = t.post(&format!("/notes/{id}"), "title=&body=x").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn delete_branches() {
        let mut t = testsupport::T::login("notes-del@t.id").await;
        // HTMX delete -> 200, row gone
        let (s, _, _) = t.post("/notes", "title=hx-gone").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='hx-gone'").await;
        let (s, _) = t.hx_post(&format!("/notes/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::OK);
        let left: i64 = testsupport::q(&t.state, "SELECT COUNT(*) FROM notes WHERE title='hx-gone'").await;
        assert_eq!(left, 0);
        // non-HTMX delete without a query -> back to /notes
        let (s, _, _) = t.post("/notes", "title=plain-gone").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='plain-gone'").await;
        let (s, h, _) = t.post(&format!("/notes/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(axum::http::header::LOCATION).unwrap(), "/notes");
    }

    #[tokio::test]
    async fn json_api_mutations() {
        let mut t = testsupport::T::login("jm@t.id").await;
        t.enable_json_api();
        // JSON note create -> 201
        let (s, b) = t.post_json("/notes", "title=n1&body=b").await;
        assert!(s == StatusCode::CREATED && b.contains("n1"), "{s} {b}");
        // JSON validation -> 422
        let (s, b) = t.post_json("/notes", "title=").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("title required"), "{s} {b}");
        // JSON list carries the query echo
        let (s, b) = t.get_json("/notes?q=n1").await;
        assert_eq!(s, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["q"], "n1");
        assert_eq!(v["data"].as_array().unwrap().len(), 1);
        // JSON update + delete
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='n1'").await;
        let (s, b) = t.post_json(&format!("/notes/{id}"), "title=n2&body=b").await;
        assert!(s == StatusCode::OK && b.contains("updated"), "{s} {b}");
        let (s, b) = t.post_json(&format!("/notes/{id}/delete"), "").await;
        assert!(s == StatusCode::OK && b.contains("deleted"), "{s} {b}");
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    async fn drop_table(t: &testsupport::T, sql: &str) {
        let pool = t.state.pool.clone();
        let sql = sql.to_string();
        crate::db::blocking(&pool, move |c| c.execute_batch(&sql).map_err(|e| e.to_string()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn fallback_search_matches_without_fts_tokens() {
        let mut t = testsupport::T::login("fallback@t.id").await;
        let (s, _, _) = t.post("/notes", "title=wow%21%21%21&body=x").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // "!!!" has no FTS tokens -> instr() fallback must still find it
        let (s, b) = t.get("/notes?q=%21%21%21").await;
        assert!(s == StatusCode::OK && b.contains("wow!!!"), "{b}");
    }

    #[tokio::test]
    async fn json_create_update_delete_and_all_500s() {
        let mut t = testsupport::T::login("cov-n@t.id").await;
        t.enable_json_api();
        let (s, b) = t.post_json("/notes", "title=n1&body=b").await;
        assert_eq!(s, StatusCode::CREATED);
        assert!(b.contains("n1"), "{b}");
        // JSON validation error carries the message, not the page
        let (s, b) = t.post_json("/notes", "title=").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("title required"), "{s} {b}");
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM notes WHERE title='n1'").await;
        // JSON update with an overlong body reports the body message
        let (s, b) = t.post_json(&format!("/notes/{id}"), &format!("title=ok&body={}", "b".repeat(6000))).await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("body too long"), "{s} {b}");
        let (s, b) = t.post_json(&format!("/notes/{id}"), "title=n2&body=b2").await;
        assert!(s == StatusCode::OK && b.contains("updated"), "{s} {b}");
        let (s, b) = t.post_json(&format!("/notes/{id}/delete"), "").await;
        assert!(s == StatusCode::OK && b.contains("deleted"), "{s} {b}");

        drop_table(&t, "DROP TABLE notes").await;
        let (s, _) = t.post_json("/notes", "title=x&body=y").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _) = t.post_json(&format!("/notes/{id}"), "title=x&body=y").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _) = t.post_json(&format!("/notes/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post("/notes", "title=x&body=y").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post(&format!("/notes/{id}"), "title=x&body=y").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post(&format!("/notes/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        // plain validation error on update selects the body message
        let mut t2 = testsupport::T::login("cov-n2@t.id").await;
        let (s, _, _) = t2.post("/notes", "title=zz&body=b").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let nid: i64 = testsupport::q(&t2.state, "SELECT id FROM notes WHERE title='zz'").await;
        let (s, b) = t2.hx_post(&format!("/notes/{nid}"), &format!("title=ok&body={}", "b".repeat(6000))).await;
        // HX update failures are plain 400s (no JSON negotiation on that path)
        assert!(s == StatusCode::BAD_REQUEST && b.contains("body too long"), "{s} {b}");
    }
}
