use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::params;
use rusqlite_migration::{M, Migrations};
use std::sync::{Arc, LazyLock};

pub mod models;
pub mod notes;
pub mod purge;
pub mod resets;
pub mod sessions;
pub mod todos;
pub mod users;
pub mod verifications;

pub type Pool = Arc<r2d2::Pool<SqliteConnectionManager>>;

/// Open the SQLite pool. Pragmas are set PER CONNECTION via with_init —
/// a pooled Exec loop would only hit random connections and leave some
/// without busy_timeout (lesson from best-framework benchmarks).
/// `busy_timeout` comes FIRST so parallel cold-start inits wait on the
/// WAL lock instead of failing immediately with "database is locked".
/// max 10: SQLite is 1 writer + many readers; 25 idle connections only
/// add lock contention and fd pressure.
pub fn open(path: &str) -> Pool {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).expect("create db dir");
        }
    }
    let manager = SqliteConnectionManager::file(path).with_init(|c| {
        c.execute_batch(
            "PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )
    });
    Arc::new(
        r2d2::Pool::builder()
            .max_size(10)
            .min_idle(Some(1))
            .build(manager)
            .expect("build sqlite pool"),
    )
}

/// Ordered schema migrations, one table per file (mirrors fondasi Go:
/// `migrations/0000N_name.sql`). Each new migration appends one
/// `M::up(include_str!(...))` entry here — never edit a shipped file.
/// Squashed once from V1__init + V2__user_name, so dev DBs created before
/// the squash (user_version <= 2) are incompatible — wipe with `just dev-reset`.
static MIGRATIONS: LazyLock<Migrations<'static>> = LazyLock::new(|| {
    Migrations::new(vec![
        M::up(include_str!("../migrations/00001_users.sql")).down("DROP TABLE users;"),
        M::up(include_str!("../migrations/00002_sessions.sql")).down("DROP TABLE sessions;"),
        M::up(include_str!("../migrations/00003_resets.sql")).down("DROP TABLE password_resets;"),
        M::up(include_str!("../migrations/00004_verifications.sql")).down("DROP TABLE email_verifications;"),
        M::up(include_str!("../migrations/00005_todos.sql")).down("DROP TABLE todos;"),
        M::up(include_str!("../migrations/00006_notes.sql")).down("DROP TABLE notes;"),
    ])
});

/// Run embedded migrations (rusqlite_migration tracks progress in
/// `PRAGMA user_version`, no history table).
pub fn migrate(pool: &Pool) {
    let mut conn = pool.get().expect("db conn for migrate");
    MIGRATIONS.to_latest(&mut conn).expect("migrate");
}

/// Run a blocking DB closure on tokio's blocking pool. Never call rusqlite
/// directly on an async worker (would stall the reactor).
/// The closure gets `&mut Connection` so multi-statement writes can use
/// `c.transaction()`; read-only closures keep working unchanged.
pub async fn blocking<F, T, E>(pool: &Pool, f: F) -> Result<T, String>
where
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get().map_err(|e| e.to_string())?;
        f(&mut conn).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ping for /healthz.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    blocking(pool, |c| c.query_row("SELECT 1", params![], |r| r.get::<_, i64>(0))).await?;
    Ok(())
}

#[cfg(test)]
pub mod testutil {
    use super::Pool;
    use std::sync::atomic::{AtomicU64, Ordering};

    static N: AtomicU64 = AtomicU64::new(0);

    /// Temp DB file per test. The pool MUST stay alive while the test uses it.
    /// Never :memory: — each pool connection would be a different DB.
    pub fn test_pool() -> (Pool, r2d2::PooledConnection<r2d2_sqlite::SqliteConnectionManager>) {
        let p = std::env::temp_dir().join(format!(
            "fr-test-{}-{}.db",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let p = p.to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&p);
        let pool = super::open(&p);
        super::migrate(&pool);
        let conn = pool.get().unwrap();
        (pool, conn)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_creates_nested_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b").join("test.db");
        assert!(!nested.parent().unwrap().exists());
        let pool = super::open(nested.to_str().unwrap());
        assert!(nested.parent().unwrap().exists());
        drop(pool);
    }

    #[test]
    fn open_without_parent_dir_skips_mkdir() {
        // Single-component path has an empty parent: must not attempt mkdir.
        let pool = super::open(":memory:");
        drop(pool);
    }

    #[tokio::test]
    async fn ping_ok() {
        let (pool, _conn) = super::testutil::test_pool();
        super::ping(&pool).await.unwrap();
    }
}
