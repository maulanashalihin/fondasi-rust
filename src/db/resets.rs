use rusqlite::{Connection, OptionalExtension, params};

pub struct TokenRow {
    pub user_id: i64,
    pub expires_at: i64,
    pub used: bool,
}

fn get(conn: &Connection, table: &str, token_hash: &str) -> rusqlite::Result<Option<TokenRow>> {
    // table is interpolated from internal constants only, never user input.
    let sql = format!("SELECT user_id, expires_at, used_at IS NOT NULL FROM {table} WHERE token_hash=?");
    conn.query_row(&sql, params![token_hash], |r| {
        Ok(TokenRow {
            user_id: r.get(0)?,
            expires_at: r.get(1)?,
            used: r.get(2)?,
        })
    })
    .optional()
}

fn create(conn: &Connection, table: &str, token_hash: &str, user_id: i64, ttl_secs: i64) -> rusqlite::Result<()> {
    let sql = format!("INSERT INTO {table}(token_hash, user_id, expires_at) VALUES(?,?,strftime('%s','now') + ?)");
    conn.execute(&sql, params![token_hash, user_id, ttl_secs])?;
    Ok(())
}

fn mark_used(conn: &Connection, table: &str, token_hash: &str) -> rusqlite::Result<()> {
    let sql = format!("UPDATE {table} SET used_at=CURRENT_TIMESTAMP WHERE token_hash=?");
    conn.execute(&sql, params![token_hash])?;
    Ok(())
}

pub fn valid(row: Option<TokenRow>) -> Option<i64> {
    let r = row?;
    if r.used {
        return None;
    }
    if crate::db::sessions::is_expired(r.expires_at) {
        return None;
    }
    Some(r.user_id)
}

// --- password_resets (1 hour) ---
pub fn create_reset(conn: &Connection, h: &str, uid: i64) -> rusqlite::Result<()> {
    create(conn, "password_resets", h, uid, 3600)
}
pub fn get_reset(conn: &Connection, h: &str) -> rusqlite::Result<Option<TokenRow>> {
    get(conn, "password_resets", h)
}
pub fn mark_reset_used(conn: &Connection, h: &str) -> rusqlite::Result<()> {
    mark_used(conn, "password_resets", h)
}

// --- email_verifications (24 hours) ---
pub fn create_verification(conn: &Connection, h: &str, uid: i64) -> rusqlite::Result<()> {
    create(conn, "email_verifications", h, uid, 86400)
}
pub fn get_verification(conn: &Connection, h: &str) -> rusqlite::Result<Option<TokenRow>> {
    get(conn, "email_verifications", h)
}
pub fn mark_verification_used(conn: &Connection, h: &str) -> rusqlite::Result<()> {
    mark_used(conn, "email_verifications", h)
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn reset_flow() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "r@t.id", "", "h").unwrap();
        super::create_reset(&c, "rh", uid).unwrap();
        let uid2 = super::valid(super::get_reset(&c, "rh").unwrap());
        assert_eq!(uid2, Some(uid));
        assert!(super::get_reset(&c, "nope").unwrap().is_none());
        super::mark_reset_used(&c, "rh").unwrap();
        assert_eq!(super::valid(super::get_reset(&c, "rh").unwrap()), None);
    }

    #[test]
    fn verification_flow() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "v@t.id", "", "h").unwrap();
        super::create_verification(&c, "vh", uid).unwrap();
        assert_eq!(super::valid(super::get_verification(&c, "vh").unwrap()), Some(uid));
        super::mark_verification_used(&c, "vh").unwrap();
        assert_eq!(super::valid(super::get_verification(&c, "vh").unwrap()), None);
    }

    #[test]
    fn expired_token_is_invalid() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "e@t.id", "", "h").unwrap();
        super::create_reset(&c, "exp", uid).unwrap();
        c.execute(
            "UPDATE password_resets SET expires_at=strftime('%s','now')-10 WHERE token_hash='exp'",
            [],
        )
        .unwrap();
        assert_eq!(super::valid(super::get_reset(&c, "exp").unwrap()), None);
    }

    #[test]
    fn missing_token_is_invalid() {
        assert_eq!(super::valid(None), None);
    }
}
