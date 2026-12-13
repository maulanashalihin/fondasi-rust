use rusqlite::{Connection, OptionalExtension, params};

pub struct SessionUser {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub role: String,
    pub expires_at: i64,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn expiry_secs(ttl_secs: i64) -> i64 {
    now_secs() + ttl_secs
}

pub fn create(conn: &Connection, token_hash: &str, user_id: i64, expires_at: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, 
        "INSERT INTO sessions(token_hash, user_id, expires_at) VALUES(?,?,?)",
        params![token_hash, user_id, expires_at],
    )?;
    Ok(())
}

pub fn user_by_token(conn: &Connection, token_hash: &str) -> rusqlite::Result<Option<SessionUser>> {
    // Pool-served (every request): plain prepare. SQLite's per-connection
    // lookaside scales under concurrency; the shared statement cache does not
    // (see exec_cached docs for the writer-thread counterpart).
    conn.query_row(
        "SELECT u.id, u.email, u.name, u.role, s.expires_at FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.token_hash=?",
        params![token_hash],
        |r| {
            Ok(SessionUser {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                role: r.get(3)?,
                expires_at: r.get(4)?,
            })
        },
    )
    .optional()
}

pub fn delete(conn: &Connection, token_hash: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM sessions WHERE token_hash=?", params![token_hash])?;
    Ok(())
}

pub fn delete_user(conn: &Connection, user_id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM sessions WHERE user_id=?", params![user_id])?;
    Ok(())
}

pub fn delete_other(conn: &Connection, user_id: i64, keep_token_hash: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM sessions WHERE user_id=? AND token_hash<>?", params![user_id, keep_token_hash])?;
    Ok(())
}

pub fn is_expired(expires_at: i64) -> bool {
    now_secs() > expires_at
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn lifecycle() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "s@t.id", "", "h").unwrap();
        super::create(&c, "tok", uid, super::expiry_secs(3600)).unwrap();
        let u = super::user_by_token(&c, "tok").unwrap().unwrap();
        assert_eq!(u.email, "s@t.id");
        assert!(!super::is_expired(u.expires_at));
        assert!(super::user_by_token(&c, "nope").unwrap().is_none());
        super::delete(&c, "tok").unwrap();
        assert!(super::user_by_token(&c, "tok").unwrap().is_none());
        super::create(&c, "t2", uid, super::expiry_secs(3600)).unwrap();
        super::delete_user(&c, uid).unwrap();
        assert!(super::user_by_token(&c, "t2").unwrap().is_none());
        // delete_other keeps the current session, drops the rest
        super::create(&c, "keep", uid, super::expiry_secs(3600)).unwrap();
        super::create(&c, "drop", uid, super::expiry_secs(3600)).unwrap();
        super::delete_other(&c, uid, "keep").unwrap();
        assert!(super::user_by_token(&c, "keep").unwrap().is_some());
        assert!(super::user_by_token(&c, "drop").unwrap().is_none());
        // expired + purge
        super::create(&c, "old", uid, super::expiry_secs(-10)).unwrap();
        assert!(super::is_expired(super::user_by_token(&c, "old").unwrap().unwrap().expires_at));
    }

    #[test]
    fn create_duplicate_token_errors() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "d@t.id", "", "h").unwrap();
        super::create(&c, "dup", uid, super::expiry_secs(3600)).unwrap();
        assert!(super::create(&c, "dup", uid, super::expiry_secs(3600)).is_err());
    }
}
