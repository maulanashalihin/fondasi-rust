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
    let items = items_of(rows);
    if s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers) {
        return json(
            StatusCode::OK,
            serde_json::json!({"data": items, "page": page, "total_pages": total_pages(total), "total": total}),
        )
        .into_response();
    }
    let list = templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items });
    let body = templates::s(templates::TodosT { csrf: ctx.csrf.clone(), list, is_empty, page, total_pages: total_pages(total) });
    Html(templates::page(&templates::Ctx {
        title: "todos", desc: "Your todo list.", user: ctx.user.clone().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(), flash: ctx.flash,
    }, body)).into_response()
}

#[derive(Deserialize, Default)]
struct CreateForm {
    #[serde(default)]
    title: String,
}

async fn create(State(s): State<AppState>, ctx: Ctx, axum::Form(f): axum::Form<CreateForm>) -> impl IntoResponse {
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let errs = crate::validate::todo(&f.title);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title").to_string();
        if want_json {
            return json(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({"error": msg})).into_response();
        }
        // HTMX swaps only 2xx — return the fragment with 200, never a bare 4xx.
        if is_hx {
            return Html(templates::s(templates::ErrorFragmentT { msg })).into_response();
        }
        return (StatusCode::BAD_REQUEST, msg).into_response();
    }
    let title = f.title.clone();
    let pool = s.pool.clone();
    let id = match db::blocking(&pool, move |c| db::todos::create(c, u.id, &title)).await {
        Ok(id) => id,
        Err(_) => {
            if want_json {
                return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo create failed"})).into_response();
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, "todo create failed").into_response();
        }
    };
    if want_json {
        return json(StatusCode::CREATED, serde_json::json!({"data": {"id": id, "title": f.title}})).into_response();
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
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let pool = s.pool.clone();
    if db::blocking(&pool, move |c| db::todos::toggle(c, id, u.id)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo toggle failed"})).into_response();
        }
        return (StatusCode::INTERNAL_SERVER_ERROR, "todo toggle failed").into_response();
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "toggled": true}})).into_response();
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
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let pool = s.pool.clone();
    if db::blocking(&pool, move |c| db::todos::delete(c, id, u.id)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo delete failed"})).into_response();
        }
        return (StatusCode::INTERNAL_SERVER_ERROR, "todo delete failed").into_response();
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "deleted": true}})).into_response();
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
        // undo button appears (undo arrow icon, pressed state)
        let (s, b) = t.get("/todos").await;
        assert!(s == StatusCode::OK && b.contains("aria-pressed=\"true\""), "{b}");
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
        // HTMX validation: swappable 200 fragment, never a bare 4xx
        let (s, b) = t.hx_post("/todos", "title=").await;
        assert!(s == StatusCode::OK && b.contains("title required") && b.contains("role=\"alert\""), "{b}");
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

    #[tokio::test]
    async fn json_api_list_and_mutations() {
        let mut t = testsupport::T::login("json@t.id").await;
        t.enable_json_api();
        // HTML still renders without the Accept header
        let (s, _, _) = t.post("/todos", "title=json-todo").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // JSON list
        let (s, b) = t.get_json("/todos").await;
        assert_eq!(s, StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["data"].as_array().unwrap().len(), 1);
        assert_eq!(v["total"], 1);
        // JSON create -> 201
        let (s, b) = t.post_json("/todos", "title=j1").await;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        assert!(b.contains("j1"), "{b}");
        // JSON validation -> 422
        let (s, b) = t.post_json("/todos", "title=").await;
        assert!(s == StatusCode::UNPROCESSABLE_ENTITY && b.contains("title required"), "{s} {b}");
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
    async fn json_toggle_delete_and_all_500s() {
        let mut t = testsupport::T::login("cov-t@t.id").await;
        t.enable_json_api();
        let (s, b) = t.post_json("/todos", "title=j1").await;
        assert!(s == StatusCode::CREATED && b.contains("j1"), "{s} {b}");
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM todos WHERE title='j1'").await;
        let (s, b) = t.post_json(&format!("/todos/{id}/toggle"), "").await;
        assert!(s == StatusCode::OK && b.contains("toggled"), "{s} {b}");
        let (s, b) = t.post_json(&format!("/todos/{id}/delete"), "").await;
        assert!(s == StatusCode::OK && b.contains("deleted"), "{s} {b}");

        drop_table(&t, "DROP TABLE todos").await;
        let (s, _) = t.post_json("/todos", "title=x").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _) = t.post_json(&format!("/todos/{id}/toggle"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _) = t.post_json(&format!("/todos/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post("/todos", "title=x").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post(&format!("/todos/{id}/toggle"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
        let (s, _, _) = t.post(&format!("/todos/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);
    }
}
