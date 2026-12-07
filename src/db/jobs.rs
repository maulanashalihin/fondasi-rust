use rusqlite::{Connection, OptionalExtension, params};

pub const KIND_MAIL: &str = "mail";

/// Poison limit (mirrors Go RunOnce): a job failing this many times is
/// dropped instead of retried forever.
pub const MAX_ATTEMPTS: i64 = 5;

pub struct JobRow {
    pub id: i64,
    pub kind: String,
    pub payload: String,
    pub attempts: i64,
}

pub fn enqueue(conn: &Connection, kind: &str, payload: &str) -> rusqlite::Result<i64> {
    super::exec_cached(conn, "INSERT INTO jobs(kind, payload) VALUES(?,?)", params![kind, payload])?;
    Ok(conn.last_insert_rowid())
}

pub fn count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))
}

/// Claim the oldest due job in ONE statement (UPDATE..RETURNING), so two
/// pollers can never double-send. The run_at backoff keeps a crashed
/// worker's job invisible for 60s before another poller retries it.
pub fn claim(conn: &Connection) -> rusqlite::Result<Option<JobRow>> {
    conn.prepare_cached(
        "UPDATE jobs SET attempts = attempts + 1, run_at = datetime('now', '+60 seconds')
         WHERE id = (SELECT id FROM jobs WHERE run_at <= CURRENT_TIMESTAMP ORDER BY id LIMIT 1)
         RETURNING id, kind, payload, attempts",
    )?
    .query_row(
        [],
        |r| {
            Ok(JobRow { id: r.get(0)?, kind: r.get(1)?, payload: r.get(2)?, attempts: r.get(3)? })
        },
    )
    .optional()
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM jobs WHERE id=?", params![id])?;
    Ok(())
}

/// Back off a failed job 5 minutes (attempts already bumped by claim).
pub fn fail(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE jobs SET run_at = datetime('now', '+5 minutes') WHERE id=?", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn enqueue_claim_delete() {
        let (_pool, c) = test_pool();
        assert_eq!(super::count(&c).unwrap(), 0);
        let id = super::enqueue(&c, super::KIND_MAIL, "{}").unwrap();
        assert_eq!(super::count(&c).unwrap(), 1);
        let j = super::claim(&c).unwrap().unwrap();
        assert_eq!((j.id, j.kind.as_str(), j.attempts), (id, "mail", 1));
        // claimed jobs are invisible until the backoff passes
        assert!(super::claim(&c).unwrap().is_none());
        super::delete(&c, id).unwrap();
        assert_eq!(super::count(&c).unwrap(), 0);
        assert!(super::claim(&c).unwrap().is_none());
    }

    #[test]
    fn fail_backs_off_and_keeps_row() {
        let (_pool, c) = test_pool();
        let id = super::enqueue(&c, super::KIND_MAIL, "{}").unwrap();
        // make it due, claim (attempts=1), then fail -> still 1 row, not due
        super::fail(&c, super::claim(&c).unwrap().unwrap().id).unwrap();
        assert_eq!(super::count(&c).unwrap(), 1);
        assert!(super::claim(&c).unwrap().is_none());
        // force due again -> claimable, attempts keep counting
        crate::db::exec_cached(&c, "UPDATE jobs SET run_at = datetime('now', '-1 minute') WHERE id=?", [id]).unwrap();
        assert_eq!(super::claim(&c).unwrap().unwrap().attempts, 2);
    }
}
