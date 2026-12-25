use std::collections::HashMap;

use ntex::http::StatusCode;
use ntex::web::{self, HttpRequest, HttpResponse};
use serde::Deserialize;

use super::{Ctx, WorkerState, html, json, redirect_to, text_status, wants_json};
use crate::{db, templates};

pub const PER_PAGE: i64 = 10;

pub fn register(cfg: &mut web::ServiceConfig<WorkerState, ()>) {
    cfg.service(
        web::resource("/todos")
            .route(web::get().to_with_state(page))
            .route(web::post().to_with_state(create)),
    );
    cfg.service(web::resource("/todos/{id}/toggle").route(web::post().to_with_state(toggle)));
    cfg.service(web::resource("/todos/{id}/delete").route(web::post().to_with_state(delete)));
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

async fn page(s: &WorkerState, _: (), req: HttpRequest, q: web::types::Query<HashMap<String, String>>) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let q = q.into_inner();
    let u = ctx.user.clone().unwrap();
    let page = page_of(&q);
    let (rows, total) = s.read(|c| {
        let rows = db::todos::list_page(c, u.id, PER_PAGE, (page - 1) * PER_PAGE)?;
        let total = db::todos::count(c, u.id)?;
        Ok::<_, rusqlite::Error>((rows, total))
    })
    .unwrap_or((vec![], 0));
    let is_empty = rows.is_empty();
    let items = items_of(rows);
    if s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers) {
        return json(
            StatusCode::OK,
            serde_json::json!({"data": items, "page": page, "total_pages": total_pages(total), "total": total}),
        )
        ;
    }
    let list = templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items });
    let body = templates::s(templates::TodosT { csrf: ctx.csrf.clone(), list, is_empty, page, total_pages: total_pages(total) });
    html(templates::page(&templates::Ctx {
        title: "todos", desc: "Your todo list.", user: ctx.user.clone().map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
        csrf: ctx.csrf.clone(), flash: ctx.flash,
    }, body))
}

#[derive(Deserialize, Default)]
struct CreateForm {
    #[serde(default)]
    title: String,
}

async fn create(s: &WorkerState, _: (), req: HttpRequest, f: web::types::Form<CreateForm>) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let f = f.into_inner();
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let errs = crate::validate::todo(&f.title);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title").to_string();
        if want_json {
            return json(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({"error": msg}));
        }
        // HTMX swaps only 2xx — return the fragment with 200, never a bare 4xx.
        if is_hx {
            return html(templates::s(templates::ErrorFragmentT { msg }));
        }
        return text_status(StatusCode::BAD_REQUEST, msg);
    }
    let title = f.title.clone();
    let pool = s.pool.clone();
    let id = match db::write(&pool, move |c| db::todos::create(c, u.id, &title)).await {
        Ok(id) => id,
        Err(_) => {
            if want_json {
                return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo create failed"}));
            }
            return text_status(StatusCode::INTERNAL_SERVER_ERROR, "todo create failed");
        }
    };
    if want_json {
        return json(StatusCode::CREATED, serde_json::json!({"data": {"id": id, "title": f.title}}));
    }
    if is_hx {
        let rows = s.read(|c| db::todos::list_page(c, u.id, PER_PAGE, 0)).unwrap_or_default();
        return html(templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items: items_of(rows) }));
    }
    redirect_to(StatusCode::SEE_OTHER, "/todos")
}

async fn toggle(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let id = id.into_inner();
    let u = ctx.user.clone().unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let pool = s.pool.clone();
    if db::write(&pool, move |c| db::todos::toggle(c, id, u.id)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo toggle failed"}));
        }
        return text_status(StatusCode::INTERNAL_SERVER_ERROR, "todo toggle failed");
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "toggled": true}}));
    }
    if is_hx {
        let uid = ctx.user.clone().unwrap().id;
        let rows = s.read(|c| db::todos::list_page(c, uid, PER_PAGE, 0)).unwrap_or_default();
        return html(templates::s(templates::TodoListT { csrf: ctx.csrf.clone(), items: items_of(rows) }));
    }
    redirect_to(StatusCode::SEE_OTHER, "/todos")
}

async fn delete(s: &WorkerState, _: (), req: HttpRequest, id: web::types::Path<i64>) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let id = id.into_inner();
    let u = ctx.user.unwrap();
    let is_hx = ctx.headers.contains_key("hx-request");
    let want_json = s.cfg.enable_json_api && wants_json(ctx.query.as_deref(), &ctx.headers);
    let pool = s.pool.clone();
    if db::write(&pool, move |c| db::todos::delete(c, id, u.id)).await.is_err() {
        if want_json {
            return json(StatusCode::INTERNAL_SERVER_ERROR, serde_json::json!({"error": "todo delete failed"}));
        }
        return text_status(StatusCode::INTERNAL_SERVER_ERROR, "todo delete failed");
    }
    if want_json {
        return json(StatusCode::OK, serde_json::json!({"data": {"id": id, "deleted": true}}));
    }
    if is_hx {
        return text_status(StatusCode::OK, "");
    }
    redirect_to(StatusCode::SEE_OTHER, "/todos")
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use ntex::http::StatusCode;

    #[ntex::test]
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
        let (s, _) = testsupport::T::anon(&t.state).await.get("/todos").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }

    #[ntex::test]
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

    #[ntex::test]
    async fn plain_delete_redirects() {
        let mut t = testsupport::T::login("plain-del@t.id").await;
        let (s, _, _) = t.post("/todos", "title=bye-item").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM todos WHERE title='bye-item'").await;
        let (s, h, _) = t.post(&format!("/todos/{id}/delete"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(ntex::http::header::LOCATION).unwrap(), "/todos");
        let left: i64 = testsupport::q(&t.state, "SELECT COUNT(*) FROM todos WHERE title='bye-item'").await;
        assert_eq!(left, 0);
    }

    #[ntex::test]
    async fn json_api_list_and_mutations() {
        let mut t = testsupport::T::login("json@t.id").await;
        t.enable_json_api().await;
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
    use ntex::http::StatusCode;

    async fn drop_table(t: &testsupport::T, sql: &str) {
        let pool = t.state.pool.clone();
        let sql = sql.to_string();
        crate::db::write(&pool, move |c| c.execute_batch(&sql)).await
            .unwrap();
    }

    #[ntex::test]
    async fn json_toggle_delete_and_all_500s() {
        let mut t = testsupport::T::login("cov-t@t.id").await;
        t.enable_json_api().await;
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
