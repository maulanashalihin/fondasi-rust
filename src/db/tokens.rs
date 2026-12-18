//! Named personal API tokens (`fondasi_…`), one row per credential.
//! Minted manually from Settings or by device-flow approval; revocable
//! per device. Hashes only — the raw key is shown to the user exactly
//! once (manual) or delivered once over the poll (device).

use rusqlite::{Connection, OptionalExtension, params};

pub struct TokenRow {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub key_suffix: String,
    pub created_at: String,
    /// Epoch seconds of last use (0 = never) — for staleness checks.
    pub last_used_at: i64,
    /// `YYYY-MM-DD` of last use, "" when never — for display.
    pub last_used_text: String,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<TokenRow> {
    Ok(TokenRow {
        id: r.get(0)?,
        user_id: r.get(1)?,
        name: r.get(2)?,
        key_suffix: r.get(3)?,
        created_at: r.get(4)?,
        last_used_at: r.get(5)?,
        last_used_text: r.get(6)?,
    })
}

const COLS: &str = "id, user_id, name, key_suffix, created_at, COALESCE(last_used_at, 0), CASE WHEN last_used_at IS NULL THEN '' ELSE date(last_used_at, 'unixepoch') END";

pub fn create(conn: &Connection, user_id: i64, name: &str, hash: &str, suffix: &str) -> rusqlite::Result<i64> {
    super::exec_cached(
        conn,
        "INSERT INTO api_tokens(user_id, name, token_hash, key_suffix) VALUES(?,?,?,?)",
        params![user_id, name, hash, suffix],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Active (non-revoked) token by its hash — the hot path for every
/// Bearer-authenticated API request, hence the dedicated index.
pub fn by_hash(conn: &Connection, hash: &str) -> rusqlite::Result<Option<TokenRow>> {
    conn.query_row(
        &format!("SELECT {COLS} FROM api_tokens WHERE token_hash=? AND revoked_at IS NULL"),
        params![hash],
        row,
    )
    .optional()
}

/// Active tokens for the Settings list, newest first.
pub fn list_by_user(conn: &Connection, user_id: i64) -> rusqlite::Result<Vec<TokenRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM api_tokens WHERE user_id=? AND revoked_at IS NULL ORDER BY id DESC"
    ))?;
    let rows = stmt.query_map(params![user_id], row)?;
    rows.collect()
}

/// Revoke one of the caller's own tokens. False when missing, already
/// revoked, or owned by someone else (no cross-account oracle).
pub fn revoke(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<bool> {
    let n = super::exec_cached(
        conn,
        "UPDATE api_tokens SET revoked_at=CURRENT_TIMESTAMP WHERE id=? AND user_id=? AND revoked_at IS NULL",
        params![id, user_id],
    )?;
    Ok(n > 0)
}

pub fn touch(conn: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE api_tokens SET last_used_at=? WHERE id=?", params![now, id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn create_lookup_revoke_lifecycle() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "tok@t.id", "", "h").unwrap();
        let other = crate::db::users::create(&c, "tok2@t.id", "", "h").unwrap();
        let id = super::create(&c, uid, "OpenCode laptop", "hash1", "wxyz").unwrap();
        let t = super::by_hash(&c, "hash1").unwrap().unwrap();
        assert_eq!((t.id, t.user_id, t.name.as_str(), t.key_suffix.as_str()), (id, uid, "OpenCode laptop", "wxyz"));
        assert_eq!(t.last_used_at, 0);
        super::touch(&c, id, 12345).unwrap();
        let t = super::by_hash(&c, "hash1").unwrap().unwrap();
        assert_eq!(t.last_used_at, 12345);
        assert_eq!(t.last_used_text, "1970-01-01");
        assert_eq!(super::list_by_user(&c, uid).unwrap().len(), 1);
        // Not revokable by another user, and missing rows report false.
        assert!(!super::revoke(&c, id, other).unwrap());
        assert!(super::revoke(&c, id, uid).unwrap());
        assert!(!super::revoke(&c, id, uid).unwrap());
        assert!(super::by_hash(&c, "hash1").unwrap().is_none());
        assert!(super::list_by_user(&c, uid).unwrap().is_empty());
    }
}
