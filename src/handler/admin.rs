use ntex::web::{self, HttpRequest, HttpResponse};

use super::{Ctx, WorkerState, html};
use crate::{db, templates};

pub fn register(cfg: &mut web::ServiceConfig<WorkerState, ()>) {
    cfg.service(web::resource("/admin").route(web::get().to_with_state(page)));
}

pub async fn page(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let _u = ctx.user.clone().unwrap();
    let (users, total, depth) = s.read(|c| {
        let rows = db::users::list_recent(c, 100)?;
        let total = db::users::count_all(c)?;
        let depth = db::jobs::count(c)?;
        Ok::<_, rusqlite::Error>((rows, total, depth))
    })
    .unwrap_or_default();
    let items = users
        .into_iter()
        .map(|x| templates::AdminUser { email: x.email, role: x.role, verified: x.verified })
        .collect();
    let body = templates::s(templates::AdminT { users: items, total_users: total, queue_depth: depth });
    html(templates::page(
        &templates::Ctx {
            title: "admin",
            desc: "Admin overview.",
            user: ctx.user.clone().map(|uu| {
                crate::templates::DisplayUser::new(uu.display(), uu.email.clone(), uu.is_admin())
            }),
            csrf: ctx.csrf.clone(),
            flash: ctx.flash.clone(),
        },
        body,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use ntex::http::{StatusCode, header};

    async fn promote(state: &super::super::Shared, email: &str) {
        let pool = state.pool.clone();
        let email = email.to_string();
        crate::db::write(&pool, move |c| {
            c.execute("UPDATE users SET role='admin' WHERE email=?", [email])?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
    }

    #[ntex::test]
    async fn admin_page_forbidden_then_allowed() {
        let mut t = testsupport::T::login("adm@t.id").await;
        // non-admin: 403
        let (s, _) = t.get("/admin").await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        // promote + re-login (role is read at login)
        promote(&t.state, "adm@t.id").await;
        let (s, h, _) = t.post("/login", "email=adm@t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/todos");
        let (s, b) = t.get("/admin").await;
        assert!(s == StatusCode::OK && b.contains("queue depth") && b.contains("adm@t.id"), "{b}");
    }

    #[ntex::test]
    async fn admin_requires_login() {
        let t = testsupport::T::new(true).await;
        let (s, h, _) = testsupport::T::anon(&t.state).await.get_full("/admin").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/login?next=/admin");
    }

    #[ntex::test]
    async fn remember_me_extends_session() {
        let mut t = testsupport::T::new(true).await;
        let (s, _, _) = t.post("/register", "email=rem@t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // verify directly (skip the helper: we need two separate logins)
        let pool = t.state.pool.clone();
        let (raw, hash) = crate::auth::token::new_token();
        crate::db::write(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='rem@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _) = t.get(&format!("/verify?token={raw}")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        // short session (no remember)
        let (s, _, _) = t.post("/login", "email=rem@t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let short: i64 = testsupport::q(&t.state, "SELECT expires_at FROM sessions ORDER BY rowid DESC LIMIT 1").await;
        // long session (remember=1) — compare DB expiry directly
        let (s, _, _) = t.post("/login", "email=rem@t.id&password=password123&remember=1").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let long: i64 = testsupport::q(&t.state, "SELECT expires_at FROM sessions ORDER BY rowid DESC LIMIT 1").await;
        assert!(long > short, "remember must extend expiry: short={short} long={long}");
        assert!(long - short > 30 * 24 * 3600, "remember adds ~89 days: short={short} long={long}");
    }

    #[ntex::test]
    async fn login_sets_max_age_from_expiry() {
        let mut t = testsupport::T::new(true).await;
        let (s, _, _) = t.post("/register", "email=ma@t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let pool = t.state.pool.clone();
        let (raw, hash) = crate::auth::token::new_token();
        crate::db::write(&pool, move |c| {
            let uid: i64 = c.query_row("SELECT id FROM users WHERE email='ma@t.id'", [], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _) = t.get(&format!("/verify?token={raw}")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, h, _) = t.post("/login", "email=ma@t.id&password=password123&remember=1").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let set: String = h
            .get_all(header::SET_COOKIE)
            .map(|v| v.to_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join("; ");
        assert!(set.contains("Max-Age=7776") || set.contains("Max-Age=7775"), "90d cookie: {set}");
    }
}
