mod auth;
mod config;
mod cookies;
mod db;
mod mail;
mod middleware;

use axum::{Router, http::StatusCode, response::IntoResponse, routing::get};

#[derive(Clone)]
struct AppState {
    pool: db::Pool,
}

async fn healthz(axum::extract::State(s): axum::extract::State<AppState>) -> impl IntoResponse {
    match db::ping(&s.pool).await {
        Ok(()) => (StatusCode::OK, "ok").into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "unhealthy").into_response(),
    }
}

#[tokio::main]
async fn main() {
    let cfg = config::Config::load();
    if let Err(e) = cfg.validate() {
        eprintln!("{e}");
        std::process::exit(1);
    }

    if cfg.is_dev() {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
            .init();
    } else {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
            .init();
    }

    let pool = db::open(&cfg.db_path);
    db::migrate(&pool);
    // Purge token kedaluwarsa/terpakai tiap boot (cron harian meng-cover sisanya).
    {
        let p = pool.clone();
        match db::blocking(&p, |c| db::purge::purge(c)).await {
            Ok((s, r, v)) if s + r + v > 0 => {
                tracing::info!("purge: removed sessions={s} resets={r} verifications={v}")
            }
            Err(e) => tracing::warn!("purge failed: {e}"),
            _ => {}
        }
    }

    let state = AppState { pool };
    let app = Router::new()
        .route("/healthz", get(healthz))
        .with_state(state);

    let addr = format!("0.0.0.0:{}", cfg.port);
    tracing::info!("fondasi-rust listening {addr} env={} db={}", cfg.env, cfg.db_path);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .unwrap();
    tracing::info!("bye");
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}
