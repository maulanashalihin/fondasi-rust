//! Benchmark harness (ENABLE_BENCH=true). Regression tool for the app's own
//! HTTP+DB stack: best-raw-sqlite benchmarks the raw drivers, this measures
//! what the app actually serves (middleware, validation, JSON, pool + writer
//! thread). Use it to A/B performance changes before committing them.
//!
//! Off by default. Enable locally, then hit it with wrk:
//!
//! ```sh
//! ENABLE_BENCH=true PORT=8099 ./target/release/fondasi-rust
//! wrk -t4 -c100 -d20s http://127.0.0.1:8099/bench/notes               # read
//! wrk -t4 -c100 -d20s -s post.lua http://127.0.0.1:8099/bench/notes    # write
//! ```
//!
//! where `post.lua` sends a JSON body:
//!
//! ```lua
//! wrk.method = "POST"
//! wrk.body = '{"title":"bench note","body":"lorem ipsum"}'
//! wrk.headers["Content-Type"] = "application/json"
//! ```
//!
//! Seed a user first (id 1, e.g. via /register): `notes.user_id` references
//! `users(id)`. Registered on the machine router (no session/flash/CSRF) —
//! same isolation as /healthz, so numbers reflect the DB path, not the HTML
//! stack. Postgres comparisons live in best-raw-sqlite, not here.
use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};

use super::{AppState, json};
use crate::db;

const BENCH_USER_ID: i64 = 1;
const BENCH_LIMIT: i64 = 10;

pub fn routes() -> Router<AppState> {
    Router::new().route("/bench/notes", get(list).post(create))
}

async fn list(State(s): State<AppState>) -> impl IntoResponse {
    let pool = s.pool.clone();
    let rows = db::blocking(&pool, move |c| {
        db::notes::list_page(c, BENCH_USER_ID, BENCH_LIMIT, 0)
    })
    .await
    .unwrap_or_default();
    json(
        StatusCode::OK,
        serde_json::json!({"data": super::notes::items_of(rows)}),
    )
    .into_response()
}

#[derive(serde::Deserialize, Default)]
struct BenchForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

async fn create(
    State(s): State<AppState>,
    axum::Json(f): axum::Json<BenchForm>,
) -> impl IntoResponse {
    let errs = crate::validate::note(&f.title, &f.body);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title");
        let msg = if msg.is_empty() {
            crate::validate::get(&errs, "body")
        } else {
            msg
        }
        .to_string();
        return json(StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({"error": msg}))
            .into_response();
    }
    let pool = s.pool.clone();
    let (title, body) = (f.title.clone(), f.body.clone());
    let id = db::write(&pool, move |c| {
        db::notes::create(c, BENCH_USER_ID, &title, &body)
    })
    .await;
    match id {
        Ok(id) => json(StatusCode::CREATED, serde_json::json!({"data": {"id": id}})).into_response(),
        Err(_) => json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({"error": "bench create failed"}),
        )
        .into_response(),
    }
}
