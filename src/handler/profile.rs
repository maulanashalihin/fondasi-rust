use ntex::http::{HeaderMap, StatusCode, header};
use ntex::web::{self, HttpRequest, HttpResponse};
use serde::Deserialize;

use super::{Ctx, WorkerState, html, text_status};
use crate::{auth, db, templates, validate};

pub fn register(cfg: &mut web::ServiceConfig<WorkerState, ()>) {
    cfg.service(
        web::resource("/profile")
            .route(web::get().to_with_state(page))
            .route(web::post().to_with_state(update_name)),
    );
    cfg.service(web::resource("/profile/password").route(web::post().to_with_state(update_password)));
}

#[derive(Deserialize, Default)]
struct NameForm {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize, Default)]
struct PasswordForm {
    #[serde(default)]
    current_password: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    password_confirm: String,
}

fn load_row(s: &WorkerState, email: &str) -> Option<crate::db::models::UserRow> {
    let email = email.to_string();
    s.read(|c| db::users::by_email(c, &email).map_err(|e| e.to_string()))
        .ok()
        .flatten()
}

struct RenderArgs {
    row: Option<crate::db::models::UserRow>,
    name_value: String,
    name_err: String,
    current_err: String,
    password_err: String,
    confirm_err: String,
}

fn render(ctx: &Ctx, args: RenderArgs) -> String {
    let RenderArgs { row, name_value, name_err, current_err, password_err, confirm_err } = args;
    let u = ctx.user.clone().unwrap();
    let (name, role, verified, has_password) = match row {
        Some(r) => (
            r.name.clone(),
            r.role.clone(),
            r.verified,
            !r.password_hash.is_empty(),
        ),
        None => (u.display(), "user".to_string(), false, true),
    };
    let summary_name = if name.is_empty() { u.email.clone() } else { name.clone() };
    let initial = templates::DisplayUser::new(summary_name.clone(), u.email.clone(), u.is_admin()).initial;
    let body = templates::s(templates::ProfileT {
        csrf: ctx.csrf.clone(),
        email: u.email.clone(),
        name: summary_name,
        initial,
        role,
        verified,
        has_password,
        name_value,
        name_err,
        current_err,
        password_err,
        confirm_err,
    });
    templates::page(
        &templates::Ctx {
            title: "profile",
            desc: "Your account settings.",
            user: Some(templates::DisplayUser::new(
                u.display(),
                u.email.clone(),
                u.is_admin(),
            )),
            csrf: ctx.csrf.clone(),
            flash: ctx.flash.clone(),
        },
        body,
    )
}

fn redirect_profile(mut headers: HeaderMap, kind: &str, msg: &str) -> HttpResponse {
    crate::middleware::flash::set_flash(&mut headers, kind, msg);
    headers.insert(header::LOCATION, "/profile".parse().unwrap());
    super::with_headers(StatusCode::SEE_OTHER, headers, String::new())
}

async fn page(s: &WorkerState, _: (), req: HttpRequest) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let u = ctx.user.clone().unwrap();
    let row = load_row(s, &u.email);
    let name_value = row.as_ref().map(|r| r.name.clone()).unwrap_or_default();
    html(render(&ctx, RenderArgs { row, name_value, name_err: String::new(), current_err: String::new(), password_err: String::new(), confirm_err: String::new() }))
}

async fn update_name(s: &WorkerState, _: (), req: HttpRequest, f: web::types::Form<NameForm>) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let f = f.into_inner();
    let u = ctx.user.clone().unwrap();
    let name = f.name.trim().to_string();
    if !validate::max_len(&name, 60) {
        let row = load_row(s, &u.email);
        return html(render(
            &ctx,
            RenderArgs {
                row,
                name_value: name,
                name_err: "name too long (max 60)".to_string(),
                current_err: String::new(),
                password_err: String::new(),
                confirm_err: String::new(),
            },
        ));
    }
    let pool = s.pool.clone();
    let uid = u.id;
    let name2 = name.clone();
    if db::write(&pool, move |c| db::users::update_name(c, uid, &name2))
        .await
        .is_err()
    {
        return text_status(StatusCode::INTERNAL_SERVER_ERROR, "profile update failed");
    }
    redirect_profile(HeaderMap::new(), "success", "Profile updated.")
}

async fn update_password(
    s: &WorkerState,
    _: (),
    req: HttpRequest,
    f: web::types::Form<PasswordForm>,
) -> HttpResponse {
    let ctx = Ctx::from_request(&req);
    let f = f.into_inner();
    let u = ctx.user.clone().unwrap();
    let row = match load_row(s, &u.email) {
        Some(r) => r,
        None => return text_status(StatusCode::INTERNAL_SERVER_ERROR, "profile load failed"),
    };
    let has_password = !row.password_hash.is_empty();

    let mut current_err = String::new();
    if has_password {
        if !validate::required(&f.current_password) {
            current_err = "current password required".to_string();
        } else if !auth::password::verify(&row.password_hash, &f.current_password) {
            current_err = "current password wrong".to_string();
        }
    }
    // Reuse the reset-password shape rules (min 8 / max 200) verbatim.
    let pw_errs = validate::password_change("setup", &f.password);
    let password_err = validate::get(&pw_errs, "password").to_string();
    let confirm_err = if !validate::required(&f.password_confirm) {
        "password confirm required".to_string()
    } else if f.password_confirm != f.password {
        "passwords do not match".to_string()
    } else {
        String::new()
    };

    if !current_err.is_empty() || !password_err.is_empty() || !confirm_err.is_empty() {
        let name_value = row.name.clone();
        let row_opt = Some(row);
        return html(render(&ctx, RenderArgs { row: row_opt, name_value, name_err: String::new(), current_err, password_err, confirm_err }));
    }

    let password = f.password.clone();
    let hash = match auth::password::hash(&password) {
        Ok(h) => h,
        Err(_) => return text_status(StatusCode::INTERNAL_SERVER_ERROR, "hash fail"),
    };
    let current_hash = crate::cookies::get(&ctx.headers, auth::token::SESSION_COOKIE)
        .map(|raw| auth::token::hash_token(&raw))
        .unwrap_or_default();
    let uid = u.id;
    let pool = s.pool.clone();
    let wrote = db::write(&pool, move |c| {
        db::users::update_password(c, uid, &hash)?;
        if current_hash.is_empty() {
            db::sessions::delete_user(c, uid)
        } else {
            db::sessions::delete_other(c, uid, &current_hash)
        }
    })
    .await;
    if wrote.is_err() {
        return text_status(StatusCode::INTERNAL_SERVER_ERROR, "password update failed");
    }
    redirect_profile(HeaderMap::new(), "success", "Password updated.")
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use ntex::http::StatusCode;

    #[ntex::test]
    async fn profile_ops() {
        let mut t = testsupport::T::login("prof@t.id").await;

        // profile page renders summary + forms; anon redirects to login
        let (s, b) = t.get("/profile").await;
        assert!(s == StatusCode::OK && b.contains("prof@t.id") && b.contains("/profile/password"), "{b}");
        let mut anon = testsupport::T::anon(&t.state).await;
        let (s, _) = anon.get("/profile").await;
        assert_eq!(s, StatusCode::SEE_OTHER);

        // name update persists + flashes
        let uid: i64 = testsupport::q(&t.state, "SELECT id FROM users WHERE email='prof@t.id'").await;
        let (s, _, _) = t.post("/profile", "name=New+Name").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let name: String = testsupport::q(&t.state, &format!("SELECT name FROM users WHERE id={uid}")).await;
        assert_eq!(name, "New Name");
        let (s, b) = t.get("/profile").await;
        assert!(s == StatusCode::OK && b.contains("New Name") && b.contains("Profile updated."), "{b}");

        // second session (must be revoked by the password change)
        let mut t2 = testsupport::T::anon(&t.state).await;
        let (s, _, _) = t2.post("/login", "email=prof@t.id&password=password123").await;
        assert_eq!(s, StatusCode::SEE_OTHER);

        // wrong current + mismatched confirm: errors, password unchanged
        let hash_before: String =
            testsupport::q(&t.state, &format!("SELECT password_hash FROM users WHERE id={uid}")).await;
        let (s, _, b) = t
            .post("/profile/password", "current_password=wrong-pass&password=newpassword456&password_confirm=newpassword456")
            .await;
        assert!(s == StatusCode::OK && b.contains("current password wrong"), "{b}");
        let (s, _, b) = t
            .post("/profile/password", "current_password=password123&password=newpassword456&password_confirm=nope-nope-nope")
            .await;
        assert!(s == StatusCode::OK && b.contains("passwords do not match"), "{b}");
        let hash_mid: String =
            testsupport::q(&t.state, &format!("SELECT password_hash FROM users WHERE id={uid}")).await;
        assert_eq!(hash_mid, hash_before);

        // correct change: hash rotates, current session survives, other dies
        let (s, _, _) = t
            .post("/profile/password", "current_password=password123&password=newpassword456&password_confirm=newpassword456")
            .await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let hash_after: String =
            testsupport::q(&t.state, &format!("SELECT password_hash FROM users WHERE id={uid}")).await;
        assert!(!hash_after.is_empty() && hash_after != hash_before);
        let (s, _) = t.get("/profile").await;
        assert_eq!(s, StatusCode::OK);
        let (s, _) = t2.get("/todos").await;
        assert_eq!(s, StatusCode::SEE_OTHER);

        // old password rejected, new one works
        let mut t3 = testsupport::T::anon(&t.state).await;
        let (s, _, b) = t3.post("/login", "email=prof@t.id&password=password123").await;
        assert!(s == StatusCode::OK && b.contains("wrong email or password"), "{b}");
        let (s, _, _) = t3.post("/login", "email=prof@t.id&password=newpassword456").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
    }
}
