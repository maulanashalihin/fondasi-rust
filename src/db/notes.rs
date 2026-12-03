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

/// Case-insensitive substring match. LIKE (not instr — instr is
/// case-sensitive, so "todo" would miss "Todo"). `%`, `_` and `\` in the
/// query are escaped so they stay literal, with `\` as ESCAPE.
fn like_pattern(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for c in q.chars() {
        if c == '%' || c == '_' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

pub fn search_page(conn: &Connection, user_id: i64, q: &str, limit: i64, offset: i64) -> rusqlite::Result<Vec<NoteRow>> {
    let pat = like_pattern(q);
    let mut stmt = conn.prepare("SELECT id, title, body FROM notes WHERE user_id=? AND (title LIKE ? ESCAPE '\\' COLLATE NOCASE OR body LIKE ? ESCAPE '\\' COLLATE NOCASE) ORDER BY id DESC LIMIT ? OFFSET ?")?;
    let rows: rusqlite::Result<Vec<NoteRow>> = stmt.query_map(params![user_id, pat, pat, limit, offset], map_row)?.collect();
    rows
}

pub fn count_search(conn: &Connection, user_id: i64, q: &str) -> rusqlite::Result<i64> {
    let pat = like_pattern(q);
    conn.query_row(
        "SELECT COUNT(*) FROM notes WHERE user_id=? AND (title LIKE ? ESCAPE '\\' COLLATE NOCASE OR body LIKE ? ESCAPE '\\' COLLATE NOCASE)",
        params![user_id, pat, pat],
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
        let uid = crate::db::users::create(&c, "n@t.id", "", "h").unwrap();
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

    #[test]
    fn search_is_case_insensitive_and_literal() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "s@t.id", "", "h").unwrap();
        super::create(&c, uid, "Buy Groceries", "100% organic_milk").unwrap();
        // case-insensitive: lowercase query finds mixed-case title
        assert_eq!(super::search_page(&c, uid, "groceries", 10, 0).unwrap().len(), 1);
        assert_eq!(super::search_page(&c, uid, "GROCERIES", 10, 0).unwrap().len(), 1);
        // LIKE metachars stay literal: % and _ match themselves, not wildcards
        assert_eq!(super::search_page(&c, uid, "100%", 10, 0).unwrap().len(), 1);
        assert_eq!(super::search_page(&c, uid, "organic_milk", 10, 0).unwrap().len(), 1);
        assert_eq!(super::search_page(&c, uid, "organicXmilk", 10, 0).unwrap().len(), 0);
        assert_eq!(super::count_search(&c, uid, "BUY").unwrap(), 1);
    }
}
