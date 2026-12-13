use super::models::UserRow;
use rusqlite::{Connection, OptionalExtension, params};

pub fn create(conn: &Connection, email: &str, name: &str, hash: &str) -> rusqlite::Result<i64> {
    super::exec_cached(conn, 
        "INSERT INTO users(email, name, password_hash) VALUES(?,?,?)",
        params![email, name, hash],
    )?;
    Ok(conn.last_insert_rowid())
}

/// OAuth register: empty password_hash (login via Google until
/// forgot-password sets one), verified immediately by the provider.
pub fn create_google(conn: &Connection, email: &str, name: &str, google_id: &str) -> rusqlite::Result<i64> {
    super::exec_cached(conn, 
        "INSERT INTO users(email, name, password_hash, google_id, email_verified_at) VALUES(?,?,'',?,CURRENT_TIMESTAMP)",
        params![email, name, google_id],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn by_email(conn: &Connection, email: &str) -> rusqlite::Result<Option<UserRow>> {
    conn.query_row(
        "SELECT id, email, name, password_hash, google_id, email_verified_at IS NOT NULL, role FROM users WHERE email=?",
        params![email],
        |r| {
            Ok(UserRow {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                password_hash: r.get(3)?,
                google_id: r.get(4)?,
                verified: r.get(5)?,
                role: r.get(6)?,
            })
        },
    )
    .optional()
}

pub fn by_google_id(conn: &Connection, google_id: &str) -> rusqlite::Result<Option<UserRow>> {
    conn.query_row(
        "SELECT id, email, name, password_hash, google_id, email_verified_at IS NOT NULL, role FROM users WHERE google_id=?",
        params![google_id],
        |r| {
            Ok(UserRow {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                password_hash: r.get(3)?,
                google_id: r.get(4)?,
                verified: r.get(5)?,
                role: r.get(6)?,
            })
        },
    )
    .optional()
}

/// Link a password user to Google (also marks the email verified —
/// the provider already proved ownership).
pub fn link_google(conn: &Connection, id: i64, google_id: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, 
        "UPDATE users SET google_id=?, email_verified_at=CURRENT_TIMESTAMP WHERE id=?",
        params![google_id, id],
    )?;
    Ok(())
}

/// Newest users first (admin overview). No page count needed: capped at 100.
pub fn list_recent(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<UserRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, email, name, password_hash, google_id, email_verified_at IS NOT NULL, role FROM users ORDER BY id LIMIT ?",
    )?;
    let rows = stmt.query_map(params![limit], |r| {
        Ok(UserRow {
            id: r.get(0)?,
            email: r.get(1)?,
            name: r.get(2)?,
            password_hash: r.get(3)?,
            google_id: r.get(4)?,
            verified: r.get(5)?,
            role: r.get(6)?,
        })
    })?;
    rows.collect()
}

pub fn count_all(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
}

pub fn mark_verified(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, 
        "UPDATE users SET email_verified_at=CURRENT_TIMESTAMP WHERE id=?",
        params![id],
    )?;
    Ok(())
}

pub fn update_password(conn: &Connection, id: i64, hash: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE users SET password_hash=? WHERE id=?", params![hash, id])?;
    Ok(())
}

pub fn update_name(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE users SET name=? WHERE id=?", params![name, id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn crud() {
        let (_pool, c) = test_pool();
        let id = super::create(&c, "a@b.c", "Ada", "h").unwrap();
        assert!(super::create(&c, "a@b.c", "", "h").is_err());
        let u = super::by_email(&c, "a@b.c").unwrap().unwrap();
        assert_eq!(u.id, id);
        assert_eq!(u.name, "Ada");
        assert!(!u.verified);
        assert!(u.google_id.is_none());
        super::mark_verified(&c, id).unwrap();
        assert!(super::by_email(&c, "a@b.c").unwrap().unwrap().verified);
        super::update_password(&c, id, "h2").unwrap();
        assert_eq!(super::by_email(&c, "a@b.c").unwrap().unwrap().password_hash, "h2");
        super::update_name(&c, id, "Ada2").unwrap();
        assert_eq!(super::by_email(&c, "a@b.c").unwrap().unwrap().name, "Ada2");
        assert!(super::by_email(&c, "nope@t.id").unwrap().is_none());
        assert!(super::by_google_id(&c, "g1").unwrap().is_none());
        assert_eq!(super::count_all(&c).unwrap(), 1);
        let recent = super::list_recent(&c, 100).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].role, "user");
    }

    #[test]
    fn google_link_flow() {
        let (_pool, c) = test_pool();
        // OAuth register: verified immediately, no password.
        let id = super::create_google(&c, "g@t.id", "G User", "g1").unwrap();
        let u = super::by_google_id(&c, "g1").unwrap().unwrap();
        assert_eq!(u.id, id);
        assert!(u.verified);
        assert_eq!(u.google_id.as_deref(), Some("g1"));
        assert!(super::by_email(&c, "g@t.id").unwrap().unwrap().verified);
        // Link a password user by email.
        let pid = super::create(&c, "p@t.id", "P", "h").unwrap();
        assert!(super::by_email(&c, "p@t.id").unwrap().unwrap().google_id.is_none());
        super::link_google(&c, pid, "g2").unwrap();
        let linked = super::by_google_id(&c, "g2").unwrap().unwrap();
        assert_eq!(linked.id, pid);
        assert!(linked.verified);
        // google_id is unique: a second user cannot take g2.
        assert!(super::create_google(&c, "h@t.id", "H", "g2").is_err());
    }

    #[test]
    fn mark_verified_errors_without_table() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("bare.db")).unwrap();
        assert!(super::mark_verified(&conn, 1).is_err());
    }
}
