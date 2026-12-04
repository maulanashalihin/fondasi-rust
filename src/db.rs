use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::params;
use rusqlite_migration::{M, Migrations};
use std::sync::{Arc, LazyLock};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

pub mod jobs;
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
/// `REGISTERED` must list every file in `migrations/` (drift-catch test below).
/// Not referenced by the migrator itself (it uses `include_str!` literals);
/// the test compares this list against the directory.
#[allow(dead_code)]
pub const REGISTERED: &[&str] = &[
    "00001_users.sql",
    "00002_sessions.sql",
    "00003_resets.sql",
    "00004_verifications.sql",
    "00005_todos.sql",
    "00006_notes.sql",
    "00007_notes_fts.sql",
    "00008_jobs.sql",
    "00009_role.sql",
    "00010_google_id.sql",
];

static MIGRATIONS: LazyLock<Migrations<'static>> = LazyLock::new(|| {
    Migrations::new(vec![
        M::up(include_str!("../migrations/00001_users.sql")).down("DROP TABLE users;"),
        M::up(include_str!("../migrations/00002_sessions.sql")).down("DROP TABLE sessions;"),
        M::up(include_str!("../migrations/00003_resets.sql")).down("DROP TABLE password_resets;"),
        M::up(include_str!("../migrations/00004_verifications.sql")).down("DROP TABLE email_verifications;"),
        M::up(include_str!("../migrations/00005_todos.sql")).down("DROP TABLE todos;"),
        M::up(include_str!("../migrations/00006_notes.sql")).down("DROP TABLE notes;"),
        M::up(include_str!("../migrations/00007_notes_fts.sql"))
            .down("DROP TRIGGER IF EXISTS notes_au; DROP TRIGGER IF EXISTS notes_ad; DROP TRIGGER IF EXISTS notes_ai; DROP TABLE IF EXISTS notes_fts;"),
        M::up(include_str!("../migrations/00008_jobs.sql")).down("DROP TABLE IF EXISTS jobs;"),
        // 00009 has no real down (SQLite can't drop a column): no-op like Go.
        M::up(include_str!("../migrations/00009_role.sql")).down("SELECT 1;"),
        M::up(include_str!("../migrations/00010_google_id.sql"))
            .down("DROP INDEX IF EXISTS idx_users_google_id;"),
    ])
});

/// Run embedded migrations (rusqlite_migration tracks progress in
/// `PRAGMA user_version`, no history table).
pub fn migrate(pool: &Pool) {
    let mut conn = pool.get().expect("db conn for migrate");
    MIGRATIONS.to_latest(&mut conn).expect("migrate");
}

/// Slow-query threshold in ms (mirrors Go `SLOW_QUERY_MS`, 0 = off).
/// Set once at boot from config; every `blocking()` call slower than this
/// logs a warn (Go wraps sql.DB; here all DB access funnels through
/// `blocking()`, so coverage is equivalent).
static SLOW_MS: AtomicI64 = AtomicI64::new(0);

pub fn set_slow_threshold(ms: i64) {
    SLOW_MS.store(ms, Ordering::Relaxed);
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
    let start = Instant::now();
    let out = tokio::task::spawn_blocking(move || {
        let mut conn = pool.get().map_err(|e| e.to_string())?;
        f(&mut conn).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    let threshold = SLOW_MS.load(Ordering::Relaxed);
    if threshold > 0 {
        let ms = start.elapsed().as_millis() as i64;
        if ms >= threshold {
            tracing::warn!(duration_ms = ms, threshold_ms = threshold, "slow query");
        }
    }
    out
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
    async fn slow_query_threshold_logs() {
        let (pool, _conn) = super::testutil::test_pool();
        super::set_slow_threshold(1);
        // sleep guarantees elapsed >= threshold -> warn branch
        super::blocking(&pool, |_c: &mut rusqlite::Connection| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            Ok::<_, String>(())
        })
        .await
        .unwrap();
        // back to zero: silent fast path
        super::set_slow_threshold(0);
        super::blocking(&pool, |c: &mut rusqlite::Connection| {
            c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn blocking_join_error_maps_to_err() {
        // a panicking closure makes the join handle fail
        let (pool, _conn) = super::testutil::test_pool();
        let out = super::blocking(&pool, |_: &mut rusqlite::Connection| -> Result<i64, String> {
            panic!("boom");
            #[allow(unreachable_code)]
            Ok(0)
        })
        .await;
        assert!(out.is_err());
    }

    #[test]
    fn open_bare_filename_skips_mkdir() {
        let _guard = std::sync::Mutex::new(());
        let _lock = _guard.lock().unwrap();
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::env::set_current_dir(dir.path()).unwrap();
        let pool = super::open("bare.db");
        drop(pool);
        std::env::set_current_dir(cwd).unwrap();
        assert!(dir.path().join("bare.db").exists());
    }

    #[tokio::test]
    async fn ping_ok() {
        let (pool, _conn) = super::testutil::test_pool();
        super::ping(&pool).await.unwrap();
    }

    /// Drift-catch: every `migrations/*.sql` file must have a matching
    /// `M::up(include_str!(...))` entry (and vice versa). Adding a file
    /// without registering it silently skips the migration on deploy.
    #[test]
    fn migrations_match_files_on_disk() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".sql"))
            .collect();
        files.sort();
        let registered: Vec<&str> = super::REGISTERED.to_vec();
        assert_eq!(files, registered, "migrations/ drifted from src/db.rs REGISTERED");
    }

    #[test]
    fn all_registered_migrations_apply_cleanly() {
        // Fresh DB must reach the latest version with every table present.
        let (pool, conn) = super::testutil::test_pool();
        let v: i64 =
            conn.query_row("SELECT user_version FROM pragma_user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, super::REGISTERED.len());
        for t in ["users", "sessions", "password_resets", "email_verifications", "todos", "notes", "jobs", "notes_fts"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?",
                    [t],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {t} missing after migrate");
        }
        drop(pool);
    }
}
