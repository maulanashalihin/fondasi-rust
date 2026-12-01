use rusqlite::{Connection, params};

pub struct NoteRow {
    pub id: i64,
    pub title: String,
    pub body: String,
}

fn map_row(r: &rusqlite::Row) -> rusqlite::Result<NoteRow> {
    Ok(NoteRow { id: r.get(0)?, title: r.get(1)?, body: r.get(2)? })
}

pub fn list_page(conn: &Connection, user_id: i64, limit: i64, offset: i64) -> rusqlite::Result<Vec<NoteRow>> {
    let mut stmt = conn.prepare("SELECT id, title, body FROM notes WHERE user_id=? ORDER BY id DESC LIMIT ? OFFSET ?")?;
    let rows: rusqlite::Result<Vec<NoteRow>> = stmt.query_map(params![user_id, limit, offset], map_row)?.collect();
    rows
}

pub fn count(conn: &Connection, user_id: i64) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM notes WHERE user_id=?", params![user_id], |r| r.get(0))
}

/// Literal substring match (instr, not LIKE — % and _ are safe). Mirrors fondasi Go.
pub fn search_page(conn: &Connection, user_id: i64, q: &str, limit: i64, offset: i64) -> rusqlite::Result<Vec<NoteRow>> {
    let mut stmt = conn.prepare("SELECT id, title, body FROM notes WHERE user_id=? AND (instr(title, ?)>0 OR instr(body, ?)>0) ORDER BY id DESC LIMIT ? OFFSET ?")?;
    let rows: rusqlite::Result<Vec<NoteRow>> = stmt.query_map(params![user_id, q, q, limit, offset], map_row)?.collect();
    rows
}

pub fn count_search(conn: &Connection, user_id: i64, q: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM notes WHERE user_id=? AND (instr(title, ?)>0 OR instr(body, ?)>0)",
        params![user_id, q, q],
        |r| r.get(0),
    )
}

pub fn create(conn: &Connection, user_id: i64, title: &str, body: &str) -> rusqlite::Result<i64> {
    conn.execute("INSERT INTO notes(user_id, title, body) VALUES(?,?,?)", params![user_id, title, body])?;
    Ok(conn.last_insert_rowid())
}

pub fn get(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<Option<NoteRow>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT id, title, body FROM notes WHERE id=? AND user_id=?", params![id, user_id], map_row).optional()
}

pub fn update(conn: &Connection, id: i64, user_id: i64, title: &str, body: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE notes SET title=?, body=? WHERE id=? AND user_id=?", params![title, body, id, user_id])?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM notes WHERE id=? AND user_id=?", params![id, user_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn ops() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "n@t.id", "h").unwrap();
        let id = super::create(&c, uid, "groceries", "buy coffee").unwrap();
        super::create(&c, uid, "meeting", "roadmap").unwrap();
        assert_eq!(super::count(&c, uid).unwrap(), 2);
        assert_eq!(super::search_page(&c, uid, "coffee", 10, 0).unwrap().len(), 1);
        assert_eq!(super::count_search(&c, uid, "coffee").unwrap(), 1);
        assert!(super::get(&c, id, uid).unwrap().is_some());
        assert!(super::get(&c, 999, uid).unwrap().is_none());
        super::update(&c, id, uid, "big groceries", "milk coffee").unwrap();
        assert_eq!(super::get(&c, id, uid).unwrap().unwrap().title, "big groceries");
        super::delete(&c, id, uid).unwrap();
        assert_eq!(super::count(&c, uid).unwrap(), 1);
    }
}
