//! Benchmark harness only (ENABLE_BENCH=true). Not part of the application:
//! unauthenticated JSON list/create over a fixed user, mirroring the
//! laravel-rust-app bench endpoints. Registered on the machine router so no
//! session, flash, or CSRF middleware runs — the same isolation as /healthz.

use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};

use super::{AppState, json};
use crate::db;

// THROWAWAY SPIKE — DO NOT COMMIT. Postgres bench path for testing only.
// When BENCH_PG_DSN is set, list/create run the same fixed statements
// against postgres instead of SQLite. Same response shapes.

#[derive(serde::Serialize)]
struct Data<T> {
    data: T,
}

// THROWAWAY SPIKE — DO NOT COMMIT. Postgres bench path for testing only.
// When BENCH_PG_DSN is set, list/create run the same fixed statements
// against postgres instead of SQLite. Same response shapes.

static PG: tokio::sync::OnceCell<sqlx::PgPool> = tokio::sync::OnceCell::const_new();

async fn pg_pool() -> Option<&'static sqlx::PgPool> {
    let dsn = std::env::var("BENCH_PG_DSN").ok()?;
    PG.get_or_try_init(|| async {
        let pool = sqlx::PgPool::connect(&dsn).await.map_err(|e| e.to_string())?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS notes (id SERIAL PRIMARY KEY, user_id BIGINT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL DEFAULT '', created_at TIMESTAMPTZ NOT NULL DEFAULT now())",
        )
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;
        Ok::<_, String>(pool)
    })
    .await
    .ok()
}

const BENCH_USER_ID: i64 = 1;
const BENCH_LIMIT: i64 = 10;

pub fn routes() -> Router<AppState> {
    Router::new().route("/bench/notes", get(list).post(create))
}

async fn list(State(s): State<AppState>) -> impl IntoResponse {
    if let Some(pool) = pg_pool().await {
        use sqlx::Row;
        let rows = sqlx::query(
            "SELECT id, title, body FROM notes WHERE user_id=$1 ORDER BY id DESC LIMIT $2 OFFSET $3",
        )
        .bind(BENCH_USER_ID)
        .bind(BENCH_LIMIT)
        .bind(0i64)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        let items: Vec<crate::templates::NoteItem> = rows
            .iter()
            .map(|r| {
                use sqlx::Row;
                crate::templates::NoteItem {
                    // positional: skips per-column name lookup (spike test)
                    id: r.try_get::<i32, usize>(0).unwrap_or(0) as i64,
                    title: r.try_get::<String, usize>(1).unwrap_or_default(),
                    body: r.try_get::<String, usize>(2).unwrap_or_default(),
                }
            })
            .collect();
        // single-pass serialization (no intermediate serde_json::Value)
        return (StatusCode::OK, axum::Json(Data { data: items })).into_response();
    }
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
    if let Some(pool) = pg_pool().await {
        let rec = sqlx::query(
            "INSERT INTO notes (user_id, title, body) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(BENCH_USER_ID)
        .bind(&f.title)
        .bind(&f.body)
        .fetch_optional(pool)
        .await;
        match rec {
            Ok(Some(r)) => {
                use sqlx::Row;
                let id: i64 = r.get::<i32, _>("id") as i64;
                return json(StatusCode::CREATED, serde_json::json!({"data": {"id": id}}))
                    .into_response();
            }
            _ => {
                return json(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    serde_json::json!({"error": "bench create failed"}),
                )
                .into_response();
            }
        }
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
