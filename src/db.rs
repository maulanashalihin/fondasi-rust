use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::params;
use rusqlite_migration::{M, Migrations};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

pub mod device;
pub mod jobs;
pub mod models;
pub mod notes;
pub mod purge;
pub mod resets;
pub mod sessions;
pub mod tokens;
pub mod todos;
pub mod users;
pub mod verifications;

/// Pooled connections for READS + one dedicated writer THREAD (single-writer
/// pattern). SQLite allows exactly one writer at a time, so a pool of N
/// connections under write load is really 1 writer + N-1 connections fighting
/// over one lock (measured ~14-21k writes/sec, max latency 43-68 ms). Every
/// `write()` sends a type-erased closure down a bounded channel to the one
/// thread that owns the single write `Connection`, which also reuses prepared
/// statements forever via `prepare_cached` (measured ~52-58k/sec, max 2-5 ms
/// on minimal stacks). Reads keep the pool because WAL readers are never
/// blocked by the writer.
/// Derefs to the inner r2d2 pool, so `pool.get()` / `pool.clone()` keep working.
#[derive(Clone)]
pub struct Pool {
    inner: r2d2::Pool<SqliteConnectionManager>,
    write_tx: tokio::sync::mpsc::Sender<Job>,
}

impl std::ops::Deref for Pool {
    type Target = r2d2::Pool<SqliteConnectionManager>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl Pool {
    /// Test-only: wrap a hand-built r2d2 pool (e.g. the broken-DB healthz test).
    /// No writer thread (the path may be a broken-DB stub): the receiver is
    /// dropped, so every `write()` fails fast with "db writer gone" — which is
    /// the correct behavior when the DB is unreachable.
    #[cfg(test)]
    pub fn from_raw(inner: r2d2::Pool<SqliteConnectionManager>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel::<Job>(1);
        drop(rx);
        Self { inner, write_tx: tx }
    }
}

/// One write job: a type-erased closure. The caller captures its own oneshot
/// sender inside, so a single channel type serves every call site no matter
/// the result type `T` — `write()` keeps its generic signature and no call
/// site changes.
type Job = Box<dyn FnOnce(&mut rusqlite::Connection) + Send + 'static>;

/// Bounded like the research bench (2048): bursts apply backpressure to
/// handlers instead of growing memory without limit.
const WRITE_QUEUE: usize = 2048;

/// Same recipe on the pooled read connections AND the writer connection.
const PRAGMAS: &str = "PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-64000; PRAGMA temp_store=MEMORY; PRAGMA mmap_size=268435456; PRAGMA foreign_keys=ON;";

fn apply_pragmas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(PRAGMAS)?;
    // Statement cache default is 16 — our app has ~35 distinct statements, so
    // the default churns (evict+finalize on every insert, re-prepare on every
    // get). 128 holds the whole working set on every connection.
    c.set_prepared_statement_cache_capacity(128);
    Ok(())
}

/// The single writer: owns the only write `Connection` forever, drains the
/// queue FIFO, reuses prepared statements via `prepare_cached`. No pool
/// checkout, no `spawn_blocking` hop, no lock to fight over per operation.
fn spawn_writer(path: &str) -> tokio::sync::mpsc::Sender<Job> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Job>(WRITE_QUEUE);
    let path = path.to_string();
    std::thread::spawn(move || {
        let mut conn = rusqlite::Connection::open(&path).expect("open db writer connection");
        apply_pragmas(&conn).expect("writer pragmas");
        while let Some(job) = rx.blocking_recv() {
            job(&mut conn);
        }
    });
    tx
}

/// Read-pool size when nothing is configured: one connection per logical CPU.
/// Reads run on `spawn_blocking` and WAL readers never block, so matching the
/// CPU count keeps all cores fed without pointless lock contention.
/// std-only (`available_parallelism`), no new dependency; falls back to 4 when
/// the OS won't say (some containers). Clamped 2..=32: below 2 a write can
/// starve reads, above 32 SQLite just queues on one lock anyway.
pub fn default_pool_size() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 32)
}

/// Open the SQLite pool with the automatic size (`default_pool_size()`).
/// Tests and small deploys use this; prod with `DB_POOL_SIZE` set uses
/// `open_sized()`.
pub fn open(path: &str) -> Pool {
    open_sized(path, default_pool_size())
}
/// Open the SQLite pool with an explicit read-pool size (`DB_POOL_SIZE`).
/// Pragmas are set PER CONNECTION via with_init — a pooled Exec loop would
/// only hit random connections and leave some without busy_timeout (lesson
/// from best-framework benchmarks).
/// `busy_timeout` comes FIRST so parallel cold-start inits wait on the
/// WAL lock instead of failing immediately with "database is locked".
/// Size guidance: ≈ CPU count (see `default_pool_size()`); 25 idle
/// connections only add lock contention and fd pressure. Clamped 1..=64 —
/// absurd values fail loudly at the `.expect()` below instead of silently
/// starving.
/// Full PRAGMA recipe (measured ~12x over defaults on concurrent writes):
/// WAL (readers never block) + NORMAL (fsync per checkpoint, safe under WAL)
/// + 64 MB cache + temp sorts/joins in RAM + 256 MB mmap reads + FK on.
pub fn open_sized(path: &str, max_size: usize) -> Pool {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).expect("create db dir");
        }
    }
    let manager = SqliteConnectionManager::file(path).with_init(|c| apply_pragmas(c));
    Pool {
        inner: r2d2::Pool::builder()
            .max_size(max_size.clamp(1, 64) as u32)
            .min_idle(Some(1))
            .build(manager)
            .expect("build sqlite pool"),
        write_tx: spawn_writer(path),
    }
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
    "00011_api_tokens.sql",
    "00012_device_codes.sql",
];

static MIGRATIONS: LazyLock<Migrations<'static>> = LazyLock::new(|| {
    // Fast-forward only: no `down` anywhere. Rollback = restore the SQLite
    // file from backup (it's one file) and redeploy the previous binary.
    Migrations::new(vec![
        M::up(include_str!("../migrations/00001_users.sql")),
        M::up(include_str!("../migrations/00002_sessions.sql")),
        M::up(include_str!("../migrations/00003_resets.sql")),
        M::up(include_str!("../migrations/00004_verifications.sql")),
        M::up(include_str!("../migrations/00005_todos.sql")),
        M::up(include_str!("../migrations/00006_notes.sql")),
        M::up(include_str!("../migrations/00007_notes_fts.sql")),
        M::up(include_str!("../migrations/00008_jobs.sql")),
        M::up(include_str!("../migrations/00009_role.sql")),
        M::up(include_str!("../migrations/00010_google_id.sql")),
        M::up(include_str!("../migrations/00011_api_tokens.sql")),
        M::up(include_str!("../migrations/00012_device_codes.sql")),
    ])
});

/// Run embedded migrations (rusqlite_migration tracks progress in
/// `PRAGMA user_version`, no history table).
pub fn migrate(pool: &Pool) {
    let mut conn = pool.get().expect("db conn for migrate");
    MIGRATIONS.to_latest(&mut conn).expect("migrate");
}

/// Slow-query threshold in ms (mirrors Go `SLOW_QUERY_MS`, 0 = off).
/// Set once at boot from config; every `blocking()`/`write()` call slower
/// than this logs a warn split into queued vs executing time (Go wraps
/// sql.DB; here all DB access funnels through these two, so coverage is
/// equivalent).
static SLOW_MS: AtomicI64 = AtomicI64::new(0);

pub fn set_slow_threshold(ms: i64) {
    SLOW_MS.store(ms, Ordering::Relaxed);
}

/// Run a blocking DB closure on tokio's blocking pool. Never call rusqlite
/// directly on an async worker (would stall the reactor).
/// The closure gets `&mut Connection` so multi-statement writes can use
/// `c.transaction()`; read-only closures keep working unchanged.
/// Slow calls log `duration_ms` (threshold `SLOW_QUERY_MS`) split into
/// `queued_ms` (spawn scheduling + pool checkout) vs `exec_ms` (the closure
/// itself) — lock/queue contention and genuinely slow SQL look identical
/// in a single number, and this split tells them apart.
///
/// READS use this. WRITES must use `write()` instead (writer thread) —
/// same signature, one-word change at the call site. Missing a write site is
/// harmless (busy_timeout still keeps it correct), just slower under load.
pub async fn blocking<F, T, E>(pool: &Pool, f: F) -> Result<T, String>
where
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let pool = pool.clone();
    let enqueued = Instant::now();
    let out = tokio::task::spawn_blocking(move || {
        let mut conn = match pool.get().map_err(|e| e.to_string()) {
            Ok(c) => c,
            Err(e) => return (Err(e), 0),
        };
        let t_exec = Instant::now();
        let r = f(&mut conn).map_err(|e| e.to_string());
        (r, t_exec.elapsed().as_millis() as i64)
    })
    .await
    .map_err(|e| e.to_string())?;
    let (r, exec_ms) = out;
    time_slow_split(enqueued, exec_ms);
    r
}

/// Ping for /healthz.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    blocking(pool, |c| c.query_row("SELECT 1", params![], |r| r.get::<_, i64>(0))).await?;
    Ok(())
}

/// Cached write: same as `Connection::execute` but reuses the parsed
/// statement from the connection cache. USE ONLY WHERE THE CONNECTION IS
/// NEVER SHARED ACROSS THREADS AT ONCE — i.e. the single writer thread.
/// Measured: sequential reuse is ~30% faster per op (parse once), but on
/// pooled connections under concurrency the shared-cache traffic (an
/// `Arc<str>` alloc + LRU bookkeeping per call through the global allocator)
/// loses to lock contention and plain `prepare` wins ~5x. Reads on the pool
/// therefore use plain `prepare`; writes on the writer thread use this.
/// Never pass dynamically built SQL here (unbounded cache growth);
/// `resets.rs` keeps plain `execute` for its two table-parameterized statements.
pub fn exec_cached<P>(conn: &rusqlite::Connection, sql: &str, params: P) -> rusqlite::Result<usize>
where
    P: rusqlite::Params,
{
    conn.prepare_cached(sql)?.execute(params)
}

/// Single-writer path for every WRITE (INSERT/UPDATE/DELETE/purge/checkpoint).
/// The closure is boxed into a type-erased job and sent down a bounded channel
/// to the writer thread, which runs it against the single write `Connection`;
/// the typed result comes back on a per-call oneshot. Exactly one write runs
/// at a time with zero contention, no pool checkout and no `spawn_blocking`
/// hop — and a full queue applies backpressure instead of growing memory.
/// Reads bypass all of this (WAL), so they are never stuck behind writes.
/// FIFO by construction, which is exactly the queue we want.
pub async fn write<F, T, E>(pool: &Pool, f: F) -> Result<T, String>
where
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let start = Instant::now();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let job: Job = Box::new(move |conn: &mut rusqlite::Connection| {
        let t_exec = Instant::now();
        let out = f(conn).map_err(|e| e.to_string());
        let _ = tx.send((out, t_exec.elapsed().as_millis() as i64));
    });
    pool.write_tx
        .send(job)
        .await
        .map_err(|_| "db writer gone".to_string())?;
    let (out, exec_ms) = rx.await.map_err(|_| "db writer gone".to_string())?;
    time_slow_split(start, exec_ms);
    out
}

/// Best-effort WAL checkpoint (PASSIVE): fold whatever `-wal` frames are
/// safe into the main DB file right now, skipping anything a reader or
/// writer (or litestream's tail snapshot) currently pins. PASSIVE never
/// waits and never takes an exclusive lock, so it can never stall the
/// writer thread or trip the slow-query warn — the property that matters
/// here (backup/replication stays secondary to serving traffic).
/// Auto-checkpoint (every ~1000 pages) already bounds growth; this just
/// keeps the file small on a schedule. Returns
/// (busy, wal_frames, checkpointed_frames) like the pragma does.
pub async fn checkpoint(pool: &Pool) -> Result<(i64, i64, i64), String> {
    write(pool, |c| {
        c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
            Ok::<_, rusqlite::Error>((r.get(0)?, r.get(1)?, r.get(2)?))
        })
    })
    .await
}

fn time_slow_split(start: Instant, exec_ms: i64) {
    let threshold = SLOW_MS.load(Ordering::Relaxed);
    if threshold > 0 {
        let total_ms = start.elapsed().as_millis() as i64;
        if total_ms >= threshold {
            tracing::warn!(
                duration_ms = total_ms,
                threshold_ms = threshold,
                queued_ms = (total_ms - exec_ms).max(0),
                exec_ms = exec_ms,
                "slow query"
            );
        }
    }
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

    /// Pool auto-size is always sane: >= 2 so a write can't starve reads,
    /// <= 32 because beyond that SQLite just queues on one lock anyway.
    #[test]
    fn default_pool_size_is_sane_on_any_machine() {
        let n = super::default_pool_size();
        assert!((2..=32).contains(&n), "pool size {n}");
        // explicit sizes clamp instead of exploding
        let p = super::open_sized(":memory:", 0);
        assert_eq!(p.max_size(), 1);
        let p = super::open_sized(":memory:", 9999);
        assert_eq!(p.max_size(), 64);
    }

    /// Full SQLite recipe lands on every pooled connection (with_init runs per
    /// connection, so one Exec loop would miss some — this is the regression
    /// test for that lesson).
    #[test]
    fn pooled_connections_carry_full_pragma_recipe() {
        let (pool, _conn) = super::testutil::test_pool();
        // check a *different* checkout than the one test_pool holds
        let c = pool.get().unwrap();
        let mode: String =
            c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        let get = |p: &str| -> i64 {
            c.query_row(&format!("PRAGMA {p}"), [], |r| r.get(0)).unwrap()
        };
        assert_eq!(get("synchronous"), 1, "NORMAL");
        assert_eq!(get("busy_timeout"), 5000);
        assert_eq!(get("cache_size"), -64000);
        assert_eq!(get("temp_store"), 2, "MEMORY");
        assert_eq!(get("mmap_size"), 268435456);
        drop(pool);
    }

    /// 50 concurrent writes through the gate: all succeed, none lost, and the
    /// WAL checkpoint afterwards compacts without error.
    #[tokio::test]
    async fn writer_thread_serializes_concurrent_writes() {
        let (pool, _conn) = super::testutil::test_pool();
        super::write(&pool, |c| {
            c.execute_batch("CREATE TABLE w(n INTEGER);")
        })
        .await
        .unwrap();
        let mut handles = Vec::new();
        for i in 0..50 {
            let p = pool.clone();
            handles.push(tokio::spawn(async move {
                super::write(&p, move |c| {
                    c.execute("INSERT INTO w(n) VALUES(?)", [i])
                })
                .await
            }));
        }
        for h in handles {
            h.await.unwrap().unwrap();
        }
        let n: i64 = super::blocking(&pool, |c| {
            c.query_row("SELECT COUNT(*) FROM w", [], |r| r.get(0))
        })
        .await
        .unwrap();
        assert_eq!(n, 50);
        super::checkpoint(&pool).await.unwrap();
    }

    // TEMP PROBE — DELETE BEFORE COMMIT: split per-op cost of bench read path.
    #[tokio::test]
    async fn probe_read_pieces() {
        use std::time::Instant;
        let (pool, _conn) = super::testutil::test_pool();
        super::migrate(&pool);
        let uid: i64 = super::blocking(&pool, |c| {
            crate::db::users::create(c, "p@p.id", "", "h").map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        for i in 0..2000 {
            let t = format!("seed note {i}");
            super::blocking(&pool, move |c| {
                crate::db::notes::create(c, uid, &t, "lorem ipsum dolor sit amet")
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap();
        }
        let t = Instant::now();
        for _ in 0..20000 {
            let rows = super::blocking(&pool, move |c| {
                crate::db::notes::list_page(c, uid, 10, 0).map_err(|e| e.to_string())
            })
            .await
            .unwrap();
            assert_eq!(rows.len(), 10);
        }
        println!("db fetch+spawn+checkout: {:?}", t.elapsed() / 20000);
        // (2) mapping + json! + to_string only (no IO)
        let rows = super::blocking(&pool, move |c| {
            crate::db::notes::list_page(c, uid, 10, 0).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let t = Instant::now();
        for _ in 0..20000 {
            let items: Vec<crate::templates::NoteItem> = rows
                .iter()
                .map(|n| crate::templates::NoteItem {
                    id: n.id,
                    title: n.title.clone(),
                    body: n.body.clone(),
                })
                .collect();
            let v = serde_json::json!({"data": items});
            let s = v.to_string();
            assert!(s.len() > 100);
        }
        println!("map+json+serialize: {:?}", t.elapsed() / 20000);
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
