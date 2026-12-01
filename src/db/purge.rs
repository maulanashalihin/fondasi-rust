use rusqlite::{Connection, params};

/// Hapus token kedaluwarsa/terpakai. Dipanggil tiap boot + cron harian.
/// Mengembalikan (sessions, resets, verifications) yang dihapus.
pub fn purge(conn: &Connection) -> rusqlite::Result<(u64, u64, u64)> {
    let s = conn.execute(
        "DELETE FROM sessions WHERE expires_at < strftime('%s','now')",
        params![],
    )? as u64;
    let r = conn.execute(
        "DELETE FROM password_resets WHERE expires_at < strftime('%s','now') OR used_at IS NOT NULL",
        params![],
    )? as u64;
    let v = conn.execute(
        "DELETE FROM email_verifications WHERE expires_at < strftime('%s','now') OR used_at IS NOT NULL",
        params![],
    )? as u64;
    Ok((s, r, v))
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn purges() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "p@t.id", "h").unwrap();
        crate::db::sessions::create(&c, "live", uid, crate::db::sessions::expiry_secs(3600)).unwrap();
        crate::db::sessions::create(&c, "old", uid, crate::db::sessions::expiry_secs(-10)).unwrap();
        crate::db::resets::create_reset(&c, "r-old", uid).unwrap();
        c.execute("UPDATE password_resets SET expires_at=strftime('%s','now')-10 WHERE token_hash='r-old'", []).unwrap();
        let (s, r, v) = super::purge(&c).unwrap();
        assert_eq!((s, r, v), (1, 1, 0));
    }
}
