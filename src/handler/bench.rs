//! Benchmark harness (ENABLE_BENCH=true). Regression tool for the app's own
//! HTTP+DB stack: best-raw-sqlite benchmarks the raw drivers, this measures
//! what the app actually serves (middleware, validation, JSON, per-worker
//! reads + writer thread). Use it to A/B performance changes before
//! committing them.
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
//! `users(id)`. Registered on the machine group (no session/flash/CSRF) —
//! same isolation as /healthz, so numbers reflect the DB path, not the HTML
//! stack. Postgres comparisons live in best-raw-sqlite, not here.
use ntex::http::StatusCode;
use ntex::web::{self, HttpResponse};

use super::{WorkerState, json};
use crate::db;

const BENCH_USER_ID: i64 = 1;
const BENCH_LIMIT: i64 = 10;

pub fn register(cfg: &mut web::ServiceConfig<WorkerState, ()>) {
    cfg.service(
        web::resource("/bench/notes")
            .route(web::get().to_with_state(list))
            .route(web::post().to_with_state(create)),
    );
}

async fn list(s: &WorkerState, _: ()) -> HttpResponse {
    let rows = s
        .read(|c| db::notes::list_page(c, BENCH_USER_ID, BENCH_LIMIT, 0))
        .unwrap_or_default();
    json(
        StatusCode::OK,
        serde_json::json!({"data": super::notes::items_of(rows)}),
    )
}

#[derive(serde::Deserialize, Default)]
struct BenchForm {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

async fn create(
    s: &WorkerState,
    _: (),
    body: web::types::Json<BenchForm>,
) -> HttpResponse {
    let f = body.into_inner();
    let errs = crate::validate::note(&f.title, &f.body);
    if !errs.is_empty() {
        let msg = crate::validate::get(&errs, "title");
        let msg = if msg.is_empty() {
            crate::validate::get(&errs, "body")
        } else {
            msg
        }
        .to_string();
        return json(
            StatusCode::UNPROCESSABLE_ENTITY,
            serde_json::json!({"error": msg}),
        );
    }
    let pool = s.pool.clone();
    let (title, body) = (f.title.clone(), f.body.clone());
    let id = db::write(&pool, move |c| {
        db::notes::create(c, BENCH_USER_ID, &title, &body)
    })
    .await;
    match id {
        Ok(id) => json(StatusCode::CREATED, serde_json::json!({"data": {"id": id}})),
        Err(_) => json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({"error": "bench create failed"}),
        ),
    }
}
