//! Settings page for named personal API tokens (`/settings/api-keys`):
//! create (raw key shown exactly once), list (suffix only), revoke.
//! Device-flow approvals mint rows here too — this page is where the
//! user audits and cuts them off.

use axum::{
    Router,
    extract::{Form, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;

use super::{AppState, Ctx};
use crate::{auth, db, templates};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings/api-keys", get(page))
        .route("/settings/api-keys", post(create))
        .route("/settings/api-keys/{id}/revoke", post(revoke))
}

/// New raw API token: `fondasi_` + 24 random bytes as hex (48 chars).
pub(crate) fn new_raw_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    format!("fondasi_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

pub(crate) fn suffix_of(raw: &str) -> String {
    raw.chars().rev().take(4).collect::<String>().chars().rev().collect()
}

fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() { "Manual token".to_string() } else { cleaned }
}

fn items(rows: Vec<db::tokens::TokenRow>) -> Vec<templates::TokenItem> {
    rows.into_iter()
        .map(|t| templates::TokenItem {
            id: t.id,
            name: t.name,
            suffix: t.key_suffix.clone(),
            created_at: t.created_at,
            last_used_text: t.last_used_text,
        })
        .collect()
}

fn render(ctx: &Ctx, tokens: Vec<templates::TokenItem>, new_key: String, error: String) -> impl IntoResponse {
    let body = templates::s(templates::ApiKeysT { csrf: ctx.csrf.clone(), tokens, new_key, error });
    Html(templates::page(
        &templates::Ctx {
            title: "api-keys",
            desc: "Your personal API tokens.",
            user: ctx.user.clone().map(|u| templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
            csrf: ctx.csrf.clone(),
            flash: ctx.flash.clone(),
        },
        body,
    ))
    .into_response()
}

async fn list_items(s: &AppState, uid: i64) -> Vec<templates::TokenItem> {
    let pool = s.pool.clone();
    let rows = db::blocking(&pool, move |c| db::tokens::list_by_user(c, uid)).await.unwrap_or_default();
    items(rows)
}

async fn page(State(s): State<AppState>, ctx: Ctx) -> impl IntoResponse {
    let uid = ctx.user.clone().unwrap().id;
    render(&ctx, list_items(&s, uid).await, String::new(), String::new()).into_response()
}

#[derive(Deserialize, Default)]
struct CreateForm {
    #[serde(default)]
    name: String,
}

async fn create(State(s): State<AppState>, ctx: Ctx, Form(f): Form<CreateForm>) -> impl IntoResponse {
    let uid = ctx.user.clone().unwrap().id;
    let name = sanitize_name(&f.name);
    let raw = new_raw_token();
    let hash = auth::token::hash_token(&raw);
    let suffix = suffix_of(&raw);
    let pool = s.pool.clone();
    let name2 = name.clone();
    let wrote = db::write(&pool, move |c| db::tokens::create(c, uid, &name2, &hash, &suffix)).await;
    if wrote.is_err() {
        return render(&ctx, list_items(&s, uid).await, String::new(), "could not create the key — try again".to_string()).into_response();
    }
    render(&ctx, list_items(&s, uid).await, raw, String::new()).into_response()
}

async fn revoke(State(s): State<AppState>, ctx: Ctx, Path(id): Path<i64>) -> impl IntoResponse {
    let uid = ctx.user.clone().unwrap().id;
    let pool = s.pool.clone();
    let _ = db::write(&pool, move |c| db::tokens::revoke(c, id, uid)).await;
    let mut h = HeaderMap::new();
    crate::middleware::flash::set_flash(&mut h, "success", "API key revoked.");
    h.insert(header::LOCATION, "/settings/api-keys".parse().unwrap());
    (StatusCode::SEE_OTHER, h, String::new()).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn api_keys_page_lifecycle() {
        let mut t = testsupport::T::login("keys@t.id").await;
        // Anon is bounced to login (with return URL).
        let mut anon = testsupport::T::anon(&t.state);
        let (s, _) = anon.get("/settings/api-keys").await;
        assert_eq!(s, StatusCode::SEE_OTHER);

        // Empty state.
        let (s, b) = t.get("/settings/api-keys").await;
        assert!(s == StatusCode::OK && b.contains("no keys yet"), "{b}");

        // Create: raw key shown once in the response…
        let (s, _, b) = t.post("/settings/api-keys", "name=CI+runner").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let raw = {
            let start = b.find("fondasi_").expect("raw key in create response");
            b[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>()
        };
        assert!(raw.len() > 20, "{raw}");
        let suffix: String = raw.chars().rev().take(4).collect::<String>().chars().rev().collect();
        // …and never again: the list shows name + suffix only.
        let (s, b) = t.get("/settings/api-keys").await;
        assert!(s == StatusCode::OK && b.contains("CI runner") && b.contains(&suffix), "{b}");
        assert!(!b.contains(&raw), "raw key must not be re-rendered: {b}");

        // Revoke: gone from the list, flash confirms.
        let id: i64 = testsupport::q(&t.state, "SELECT id FROM api_tokens WHERE name='CI runner'").await;
        let (s, h, _) = t.post(&format!("/settings/api-keys/{id}/revoke"), "").await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(axum::http::header::LOCATION).unwrap(), "/settings/api-keys");
        let (s, b) = t.get("/settings/api-keys").await;
        assert!(s == StatusCode::OK && b.contains("API key revoked.") && b.contains("no keys yet"), "{b}");
    }
}
