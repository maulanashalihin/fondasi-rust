mod auth;
mod config;
mod cookies;
mod db;
mod handler;
mod mail;
mod middleware;
mod templates;

use std::sync::Arc;

use axum::middleware as axmw;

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
        match db::blocking(&p, db::purge::purge).await {
            Ok((s, r, v)) if s + r + v > 0 => {
                tracing::info!("purge: removed sessions={s} resets={r} verifications={v}")
            }
            Err(e) => tracing::warn!("purge failed: {e}"),
            _ => {}
        }
    }

    let state = handler::AppState {
        pool: pool.clone(),
        cfg: Arc::new(cfg.clone()),
        mail: mail::new_sender(&cfg).into(),
    };
    let app = handler::router(state)
        .layer(axmw::from_fn(mw_security))
        .layer(axmw::from_fn(mw_request_id));

    let addr = format!("0.0.0.0:{}", cfg.port);
    tracing::info!("fondasi listening {addr} env={} db={}", cfg.env, cfg.db_path);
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

// --- middleware paling luar (phase 7 pindah ke file sendiri) ---
use axum::{
    extract::Request,
    http::header,
    response::Response,
};

async fn mw_request_id(mut req: Request, next: axmw::Next) -> Response {
    let id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{:016x}", rand::random::<u64>()));
    req.headers_mut().insert(
        "x-request-id",
        id.parse().unwrap(),
    );
    req.extensions_mut().insert(crate::RequestId(id.clone()));
    let mut resp = next.run(req).await;
    resp.headers_mut().insert("x-request-id", id.parse().unwrap());
    resp
}

#[derive(Clone)]
#[allow(dead_code)]
struct RequestId(String); // dibaca fase logging terstruktur

async fn mw_security(req: Request, next: axmw::Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'self'; img-src 'self' data:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' https://cdn.jsdelivr.net https://unpkg.com 'unsafe-eval'; connect-src 'self'; form-action 'self'".parse().unwrap(),
    );
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "strict-origin-when-cross-origin".parse().unwrap());
    h.insert("permissions-policy", "camera=(), microphone=(), geolocation=()".parse().unwrap());
    resp
}
