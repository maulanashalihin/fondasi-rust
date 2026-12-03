use std::collections::HashMap;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;

use super::{AppState, Ctx};
use crate::{db, templates};

pub const PER_PAGE: i64 = 10;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notes", get(page).post(create))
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

fn items_of(rows: Vec<db::notes::NoteRow>) -> Vec<templates::NoteItem> {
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
    let list = list_html(rows, &query, &ctx.csrf);
    // htmx live search (hx-get on the form + hx-push-url): swap only #list.
    // Direct visits and no-JS submits get the full page below.
    if ctx.headers.contains_key("hx-request") {
        return Html(list);
    }
    let body = templates::s(templates::NotesT {
        csrf: ctx.csrf.clone(), q: query.clone(), list,
        page, total_pages: total_pages(total), base: base(&query),
    });
    Html(render_page(&ctx, body))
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
    if f.title.is_empty() {
        return (StatusCode::BAD_REQUEST, "title required").into_response();
    }
    let (title, body) = (f.title.clone(), f.body.clone());
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::notes::create(c, u.id, &title, &body)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "note create failed").into_response();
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

async fn edit_page(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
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
    if f.title.is_empty() {
        return (StatusCode::BAD_REQUEST, "title required").into_response();
    }
    let (title, body) = (f.title.clone(), f.body.clone());
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::notes::update(c, id, u.id, &title, &body)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "note update failed").into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/notes".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

async fn delete(State(s): State<AppState>, ctx: Ctx, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>, Path(id): Path<i64>) -> impl IntoResponse {
    let u = ctx.user.unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::notes::delete(c, id, u.id)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "note delete failed").into_response();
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
}
