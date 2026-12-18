mod assets;
mod auth;
mod config;
mod cookies;
mod db;
mod handler;
#[cfg(test)]
mod invariants;
mod jobs;
mod mail;
mod middleware;
mod serve;
mod templates;
mod validate;

use std::sync::Arc;

use axum::middleware as axmw;

#[tokio::main]
async fn main() {
    // `.env` first (real env wins): direct runs (`cargo run`) honor the
    // same file the dev manager loads. Missing file is fine (prod).
    config::load_dotenv(".env");
    let cfg = config::Config::load();
    if let Err(e) = cfg.validate() {
        eprintln!("{e}");
        std::process::exit(1);
    }

    // Verbosity: RUST_LOG (standard tracing override) wins when set,
    // otherwise LOG_LEVEL from env (default "info"). Same contract the Go
    // port will read as LOG_LEVEL — one name, both repos.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::try_new(cfg.log_level.clone())
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"))
    });
    if cfg.is_dev() {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    } else {
        tracing_subscriber::fmt().json().with_env_filter(filter).init();
    }

    let pool = if cfg.db_pool_size > 0 {
        tracing::info!("sqlite pool: {} read connections + 1 writer thread", cfg.db_pool_size);
        db::open_sized(&cfg.db_path, cfg.db_pool_size as usize)
    } else {
        let n = db::default_pool_size();
        tracing::info!("sqlite pool: {n} read connections (auto) + 1 writer thread");
        db::open(&cfg.db_path)
    };
    db::migrate(&pool);
    db::set_slow_threshold(cfg.slow_query_ms);
    assets::load("./web/static");
    // Purge expired/used tokens on every boot + hourly (no scheduled purge
    // job by decision Dec 2026 — in-app is the only cleanup; dead rows
    // between ticks just sit, all reads filter by expiry, harmless).
    {
        let p = pool.clone();
        match db::write(&p, |c| db::purge::purge(c)).await {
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
        static_dir: "./web/static".to_string(),
        public_dir: "./web/public".to_string(),
        started_at: std::time::Instant::now(),
    };
    // Async mail queue (drains jobs.mail in the background, adaptive poll).
    tokio::spawn(jobs::start(pool.clone(), state.mail.clone()));
    // Hourly hygiene: purge expired tokens + best-effort WAL checkpoint
    // (PASSIVE). Purge keeps the auth tables small between deploys without
    // any cron; checkpoint keeps the -wal small without ever stalling the
    // writer (backup/replication stays secondary to serving traffic).
    // Goes through the writer thread, so it never races a write.
    tokio::spawn({
        let pool = pool.clone();
        async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
            // The first tick fires immediately: skip it. Boot already purged
            // above; first real run happens an hour later.
            tick.tick().await;
            loop {
                tick.tick().await;
                match db::write(&pool, |c| db::purge::purge(c)).await {
                    Ok((s, r, v)) if s + r + v > 0 => {
                        tracing::info!("purge: removed sessions={s} resets={r} verifications={v}")
                    }
                    Err(e) => tracing::warn!("purge failed: {e}"),
                    _ => {}
                }
                match db::checkpoint(&pool).await {
                    Ok((0, _, n)) if n > 0 => tracing::info!("wal checkpoint: {n} frames"),
                    // PASSIVE skips whatever is pinned (traffic, litestream's tail
                    // snapshot) and reports it here — no waiting, no stall.
                    // Next tick retries.
                    Ok((busy, _, _)) if busy != 0 => tracing::debug!("wal checkpoint busy"),
                    Err(e) => tracing::warn!("checkpoint failed: {e}"),
                    _ => {}
                }
            }
        }
    });
    let app = handler::router(state)
        .layer(crate::middleware::recover::layer())
        .layer(axmw::from_fn(crate::middleware::requestid::request_id))
        .layer(axmw::from_fn_with_state(
            crate::middleware::requestid::AccessLog { mode: cfg.access_log, trust_proxy: cfg.trust_proxy },
            crate::middleware::requestid::access_log,
        ));

    let addr = format!("0.0.0.0:{}", cfg.port);
    tracing::info!("fondasi listening {addr} env={} db={}", cfg.env, cfg.db_path);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("port {} is already in use — another server owns it (check `just dev-status`, stop the other one first, never run two)", cfg.port);
            std::process::exit(1);
        }
        Err(e) => panic!("bind {addr}: {e}"),
    };
    // with_connect_info: without this, ConnectInfo<SocketAddr> is absent
    // and all direct (non-proxy) traffic shares one "unknown" rate-limit
    // bucket. Required for per-IP limiting + client_ip logging.
    // serve::run mirrors axum::serve (auto h1/h2, graceful shutdown) but
    // caps each connection's lifetime (see serve.rs: idle keep-alive
    // connections once piled up to the fd limit).
    serve::run(listener, app, serve::MAX_CONN_AGE, shutdown_signal())
        .await
        .unwrap();
    tracing::info!("bye");
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
