use rusqlite::{Connection, params};

/// Delete expired/used tokens. Called on every boot + hourly (in-app).
/// Returns the (sessions, resets, verifications) removed. Expired device
/// codes are swept too (their count is not in the tuple — the boot log
/// line only reports the auth-token classes).
pub fn purge(conn: &Connection) -> rusqlite::Result<(u64, u64, u64)> {
    let s = super::exec_cached(conn, 
        "DELETE FROM sessions WHERE expires_at < strftime('%s','now')",
        params![],
    )? as u64;
    let r = super::exec_cached(conn, 
        "DELETE FROM password_resets WHERE expires_at < strftime('%s','now') OR used_at IS NOT NULL",
        params![],
    )? as u64;
    let v = super::exec_cached(conn,
        "DELETE FROM email_verifications WHERE expires_at < strftime('%s','now') OR used_at IS NOT NULL",
        params![],
    )? as u64;
    // Device codes past expiry can never be approved or polled again;
    // sweeping them also drops any parked pending_key (see 00012).
    super::exec_cached(conn,
        "DELETE FROM device_codes WHERE expires_at < strftime('%s','now')",
        params![],
    )?;
    Ok((s, r, v))
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn purges() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "p@t.id", "", "h").unwrap();
        crate::db::sessions::create(&c, "live", uid, crate::db::sessions::expiry_secs(3600)).unwrap();
        crate::db::sessions::create(&c, "old", uid, crate::db::sessions::expiry_secs(-10)).unwrap();
        crate::db::resets::create_reset(&c, "r-old", uid).unwrap();
        crate::db::exec_cached(&c, "UPDATE password_resets SET expires_at=strftime('%s','now')-10 WHERE token_hash='r-old'", []).unwrap();
        let (s, r, v) = super::purge(&c).unwrap();
        assert_eq!((s, r, v), (1, 1, 0));
    }

    #[test]
    fn purges_empty_tables() {
        let (_pool, c) = test_pool();
        assert_eq!(super::purge(&c).unwrap(), (0, 0, 0));
    }

    #[test]
    fn purge_errors_without_tables() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("bare.db")).unwrap();
        assert!(super::purge(&conn).is_err());
    }

    #[test]
    fn purge_errors_when_resets_table_missing() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("partial.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL, expires_at INTEGER NOT NULL);",
        )
        .unwrap();
        assert!(super::purge(&conn).is_err());
    }

    #[test]
    fn purge_errors_when_verifications_table_missing() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("partial2.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL, expires_at INTEGER NOT NULL);
             CREATE TABLE password_resets (token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL, expires_at INTEGER NOT NULL, used_at DATETIME);",
        )
        .unwrap();
        assert!(super::purge(&conn).is_err());
    }
}
