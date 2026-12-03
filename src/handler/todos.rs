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
        .route("/todos", get(page).post(create))
        .route("/todos/{id}/toggle", post(toggle))
        .route("/todos/{id}/delete", post(delete))
}

fn page_of(q: &HashMap<String, String>) -> i64 {
    q.get("page").and_then(|p| p.parse().ok()).filter(|&p| p >= 1).unwrap_or(1)
}

fn total_pages(total: i64) -> i64 {
    ((total + PER_PAGE - 1) / PER_PAGE).max(1)
}

fn items_of(rows: Vec<db::todos::TodoRow>) -> Vec<templates::TodoItem> {
    rows.into_iter().map(|t| templates::TodoItem { id: t.id, title: t.title, done: t.done }).collect()
}

async fn page(State(s): State<AppState>, ctx: Ctx, Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let page = page_of(&q);
    let pool = s.pool.clone();
    let (rows, total) = db::blocking(&pool, move |c| {
        let rows = db::todos::list_page(c, u.id, PER_PAGE, (page - 1) * PER_PAGE)?;
        let total = db::todos::count(c, u.id)?;
        Ok::<_, rusqlite::Error>((rows, total))
    })
    .await
    .unwrap_or((vec![], 0));
    let is_empty = rows.is_empty();
    let list = templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items: items_of(rows) });
    let body = templates::s(templates::TodosT { csrf: ctx.csrf.clone(), list, is_empty, page, total_pages: total_pages(total) });
    Html(templates::page(&templates::Ctx {
        title: "todos", desc: "Your todo list.", user: ctx.user.clone().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(), flash: ctx.flash,
    }, body))
}

#[derive(Deserialize, Default)]
struct CreateForm {
    #[serde(default)]
    title: String,
}

async fn create(State(s): State<AppState>, ctx: Ctx, axum::Form(f): axum::Form<CreateForm>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    if f.title.is_empty() {
        return (StatusCode::BAD_REQUEST, "title required").into_response();
    }
    let title = f.title.clone();
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::todos::create(c, u.id, &title)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "todo create failed").into_response();
    }
    if is_hx {
        let pool = s.pool.clone();
        let rows = db::blocking(&pool, move |c| db::todos::list_page(c, u.id, PER_PAGE, 0)).await.unwrap_or_default();
        return Html(templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items: items_of(rows) })).into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/todos".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

async fn toggle(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::todos::toggle(c, id, u.id)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "todo toggle failed").into_response();
    }
    if is_hx {
        let pool = s.pool.clone();
        let uid = ctx.user.clone().unwrap().id;
        let rows = db::blocking(&pool, move |c| db::todos::list_page(c, uid, PER_PAGE, 0)).await.unwrap_or_default();
        return Html(templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items: items_of(rows) })).into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/todos".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

async fn delete(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>) -> impl IntoResponse {
    let u = ctx.user.unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let pool = s.pool.clone();
    let wrote = db::blocking(&pool, move |c| db::todos::delete(c, id, u.id)).await;
    if wrote.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "todo delete failed").into_response();
    }
    if is_hx {
        return StatusCode::OK.into_response();
    }
    let mut h = HeaderMap::new();
    h.insert(header::LOCATION, "/todos".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn todos_ops() {
        let mut t = testsupport::T::login("ops@t.id").await;
        // create (non-HTMX -> 303)
        let (s, _, _) = t.post("/todos", "title=toggle-me").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM todos WHERE title='toggle-me'").await;
        // toggle flips
        let (s, _, _) = t.post(&format!("/todos/{id}/toggle"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(testsupport::q::<i64>(&t.state, &format!("SELECT done FROM todos WHERE id={id}")).await, 1);
        // undo button appears
        let (s, b) = t.get("/todos").await;
        assert!(s == StatusCode::OK && b.contains('↩'), "{b}");
        // HTMX toggle returns the partial with flipped state
        let (s, b) = t.hx_post(&format!("/todos/{id}/toggle"), "").await;
        assert!(s == StatusCode::OK && b.contains('✓') && !b.contains("<html"), "{b}");
        // HTMX delete
        let (s, _) = t.hx_post(&format!("/todos/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::OK);
        // pagination: 12 items
        for i in 0..12 {
            let (s, _, _) = t.post("/todos", &format!("title=item-{i:02}")).await;
            assert_eq!(s, StatusCode::SEE_OTHER);
        }
        let (s, b) = t.get("/todos").await;
        assert!(s == StatusCode::OK && b.contains("page 1 / 2"), "{b}");
        let (s, b) = t.get("/todos?page=2").await;
        assert!(s == StatusCode::OK && b.contains("item-00"), "{b}");
        // validation + anon guard
        let (s, _, _) = t.post("/todos", "title=").await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = testsupport::T::anon(&t.state).get("/todos").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }

    #[tokio::test]
    async fn hx_create_returns_partial() {
        let mut t = testsupport::T::login("hx-create@t.id").await;
        let (s, b) = t.hx_post("/todos", "title=hx-item").await;
        assert!(s == StatusCode::OK && b.contains("hx-item"), "{b}");
        let left: i64 = testsupport::q(&t.state, "SELECT COUNT(*) FROM todos WHERE title='hx-item'").await;
        assert_eq!(left, 1);
    }

    #[tokio::test]
    async fn plain_delete_redirects() {
        let mut t = testsupport::T::login("plain-del@t.id").await;
        let (s, _, _) = t.post("/todos", "title=bye-item").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM todos WHERE title='bye-item'").await;
        let (s, h, _) = t.post(&format!("/todos/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(axum::http::header::LOCATION).unwrap(), "/todos");
        let left: i64 = testsupport::q(&t.state, "SELECT COUNT(*) FROM todos WHERE title='bye-item'").await;
        assert_eq!(left, 0);
    }
}
