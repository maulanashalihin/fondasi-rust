use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::params;
use std::sync::Arc;

pub type Pool = Arc<r2d2::Pool<SqliteConnectionManager>>;

/// Open the SQLite pool. Pragmas are set PER CONNECTION via with_init —
/// a pooled Exec loop would only hit random connections and leave some
/// without busy_timeout (lesson from best-framework benchmarks).
pub fn open(path: &str) -> Pool {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).expect("create db dir");
        }
    }
    let manager = SqliteConnectionManager::file(path).with_init(|c| {
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )
    });
    Arc::new(
        r2d2::Pool::builder()
            .max_size(25)
            .build(manager)
            .expect("build sqlite pool"),
    )
}

refinery::embed_migrations!("migrations");

/// Run embedded migrations (refinery tracks applied versions itself).
pub fn migrate(pool: &Pool) {
    let mut conn = pool.get().expect("db conn for migrate");
    migrations::runner().run(&mut *conn).expect("migrate");
}

/// Run a blocking DB closure on tokio's blocking pool. Never call rusqlite
/// directly on an async worker (would stall the reactor).
pub async fn blocking<F, T>(pool: &Pool, f: F) -> Result<T, String>
where
    F: FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
    T: Send + 'static,
{
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let conn = pool.get().map_err(|e| e.to_string())?;
        f(&conn).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ping for /healthz.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    blocking(pool, |c| c.query_row("SELECT 1", params![], |r| r.get::<_, i64>(0))).await?;
    Ok(())
}
