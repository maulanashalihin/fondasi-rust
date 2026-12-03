use super::models::UserRow;
use rusqlite::{Connection, OptionalExtension, params};

pub fn create(conn: &Connection, email: &str, name: &str, hash: &str) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO users(email, name, password_hash) VALUES(?,?,?)",
        params![email, name, hash],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn by_email(conn: &Connection, email: &str) -> rusqlite::Result<Option<UserRow>> {
    conn.query_row(
        "SELECT id, email, name, password_hash, email_verified_at IS NOT NULL, role FROM users WHERE email=?",
        params![email],
        |r| {
            Ok(UserRow {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                password_hash: r.get(3)?,
                verified: r.get(4)?,
                role: r.get(5)?,
            })
        },
    )
    .optional()
}

/// Newest users first (admin overview). No page count needed: capped at 100.
pub fn list_recent(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<UserRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, email, name, password_hash, email_verified_at IS NOT NULL, role FROM users ORDER BY id LIMIT ?",
    )?;
    let rows = stmt.query_map(params![limit], |r| {
        Ok(UserRow {
            id: r.get(0)?,
            email: r.get(1)?,
            name: r.get(2)?,
            password_hash: r.get(3)?,
            verified: r.get(4)?,
            role: r.get(5)?,
        })
    })?;
    rows.collect()
}

pub fn count_all(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
}

pub fn mark_verified(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE users SET email_verified_at=CURRENT_TIMESTAMP WHERE id=?",
        params![id],
    )?;
    Ok(())
}

pub fn update_password(conn: &Connection, id: i64, hash: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE users SET password_hash=? WHERE id=?", params![hash, id])?;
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
        super::mark_verified(&c, id).unwrap();
        assert!(super::by_email(&c, "a@b.c").unwrap().unwrap().verified);
        super::update_password(&c, id, "h2").unwrap();
        assert_eq!(super::by_email(&c, "a@b.c").unwrap().unwrap().password_hash, "h2");
        assert!(super::by_email(&c, "nope@t.id").unwrap().is_none());
        assert_eq!(super::count_all(&c).unwrap(), 1);
        let recent = super::list_recent(&c, 100).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].role, "user");
    }

    #[test]
    fn mark_verified_errors_without_table() {
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("bare.db")).unwrap();
        assert!(super::mark_verified(&conn, 1).is_err());
    }
}
