//! Device authorization codes (RFC 8628): `pending → approved|denied →
//! consumed`, always expiring. `pending_key` holds the raw API key only
//! between approval and the first successful poll; every transition out
//! of `approved` clears it.

use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone)]
pub struct DeviceRow {
    pub id: i64,
    pub user_code: String,
    pub client_name: String,
    pub client_ip: String,
    pub user_agent: String,
    pub status: String,
    pub last_polled_at: i64,
    pub expires_at: i64,
    pub created_at: i64,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<DeviceRow> {
    Ok(DeviceRow {
        id: r.get(0)?,
        user_code: r.get(1)?,
        client_name: r.get(2)?,
        client_ip: r.get(3)?,
        user_agent: r.get(4)?,
        status: r.get(5)?,
        last_polled_at: r.get(6)?,
        expires_at: r.get(7)?,
        created_at: r.get(8)?,
    })
}

const COLS: &str = "id, user_code, client_name, client_ip, user_agent, status, last_polled_at, expires_at, created_at";

#[allow(clippy::too_many_arguments)]
pub fn create(
    conn: &Connection,
    device_hash: &str,
    user_code: &str,
    client_name: &str,
    client_ip: &str,
    user_agent: &str,
    expires_at: i64,
    created_at: i64,
) -> rusqlite::Result<i64> {
    super::exec_cached(
        conn,
        "INSERT INTO device_codes(device_code_hash, user_code, client_name, client_ip, user_agent, expires_at, created_at) VALUES(?,?,?,?,?,?,?)",
        params![device_hash, user_code, client_name, client_ip, user_agent, expires_at, created_at],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn by_hash(conn: &Connection, device_hash: &str) -> rusqlite::Result<Option<DeviceRow>> {
    conn.query_row(&format!("SELECT {COLS} FROM device_codes WHERE device_code_hash=?"), params![device_hash], row)
        .optional()
}

pub fn by_user_code(conn: &Connection, user_code: &str) -> rusqlite::Result<Option<DeviceRow>> {
    conn.query_row(&format!("SELECT {COLS} FROM device_codes WHERE user_code=?"), params![user_code], row)
        .optional()
}

/// Approve a still-pending, unexpired code and park the raw key for the
/// single successful poll. False when already decided or expired.
pub fn approve(conn: &Connection, id: i64, user_id: i64, pending_key: &str, now: i64) -> rusqlite::Result<bool> {
    let n = super::exec_cached(
        conn,
        "UPDATE device_codes SET status='approved', user_id=?, pending_key=? WHERE id=? AND status='pending' AND expires_at>=?",
        params![user_id, pending_key, id, now],
    )?;
    Ok(n > 0)
}

pub fn deny(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let n = super::exec_cached(
        conn,
        "UPDATE device_codes SET status='denied', pending_key=NULL WHERE id=? AND status='pending'",
        params![id],
    )?;
    Ok(n > 0)
}

/// Hand the parked raw key to exactly one successful poll.
pub fn consume(conn: &Connection, id: i64) -> rusqlite::Result<Option<String>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT pending_key FROM device_codes WHERE id=? AND status='approved'",
            params![id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(k) = &raw {
        super::exec_cached(
            conn,
            "UPDATE device_codes SET status='consumed', pending_key=NULL WHERE id=?",
            params![id],
        )?;
        Ok(Some(k.clone()))
    } else {
        Ok(None)
    }
}

pub fn mark_polled(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE device_codes SET last_polled_at=? WHERE id=?", params![now, id])?;
    Ok(())
}

pub fn purge_expired(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    super::exec_cached(conn, "DELETE FROM device_codes WHERE expires_at<?", params![now])
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM device_codes WHERE id=?", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    fn mk(c: &rusqlite::Connection, code: &str, hash: &str, expires: i64) -> i64 {
        super::create(c, hash, code, "OpenCode", "1.2.3.4", "ua", expires, 1000).unwrap()
    }

    #[test]
    fn lifecycle_approve_consume_once() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "dev@t.id", "", "h").unwrap();
        let id = mk(&c, "ABCD-EFGH", "hash1", 2000);
        let d = super::by_user_code(&c, "ABCD-EFGH").unwrap().unwrap();
        assert_eq!((d.id, d.status.as_str(), d.expires_at), (id, "pending", 2000));
        assert!(super::by_hash(&c, "hash1").unwrap().is_some());
        super::mark_polled(&c, id, 1500).unwrap();
        assert_eq!(super::by_hash(&c, "hash1").unwrap().unwrap().last_polled_at, 1500);
        // Approve after expiry must fail; before expiry succeeds once.
        assert!(!super::approve(&c, id, uid, "fondasi_x", 2001).unwrap());
        assert!(super::approve(&c, id, uid, "fondasi_x", 1999).unwrap());
        assert!(!super::approve(&c, id, uid, "fondasi_y", 1999).unwrap());
        assert_eq!(super::consume(&c, id).unwrap().as_deref(), Some("fondasi_x"));
        assert_eq!(super::consume(&c, id).unwrap(), None);
        let d = super::by_hash(&c, "hash1").unwrap().unwrap();
        assert_eq!(d.status, "consumed");
    }

    #[test]
    fn deny_and_purge() {
        let (_pool, c) = test_pool();
        let a = mk(&c, "AAAA-BBBB", "ha", 2000);
        let b = mk(&c, "CCCC-DDDD", "hb", 3000);
        assert!(super::deny(&c, a).unwrap());
        assert!(!super::deny(&c, a).unwrap());
        assert!(!super::approve(&c, a, 1, "k", 100).unwrap());
        assert_eq!(super::purge_expired(&c, 2500).unwrap(), 1);
        assert!(super::by_hash(&c, "ha").unwrap().is_none());
        assert!(super::by_hash(&c, "hb").unwrap().is_some());
        let _ = b;
    }
}
