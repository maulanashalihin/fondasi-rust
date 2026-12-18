use rusqlite::{Connection, params};

pub struct TodoRow {
    pub id: i64,
    pub title: String,
    pub done: bool,
}

fn map_row(r: &rusqlite::Row) -> rusqlite::Result<TodoRow> {
    Ok(TodoRow { id: r.get(0)?, title: r.get(1)?, done: r.get::<_, i64>(2)? != 0 })
}

pub fn list_page(conn: &Connection, user_id: i64, limit: i64, offset: i64) -> rusqlite::Result<Vec<TodoRow>> {
    let mut stmt = conn.prepare("SELECT id, title, done FROM todos WHERE user_id=? ORDER BY id DESC LIMIT ? OFFSET ?")?;
    let rows: rusqlite::Result<Vec<TodoRow>> = stmt.query_map(params![user_id, limit, offset], map_row)?.collect();
    rows
}

pub fn count(conn: &Connection, user_id: i64) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM todos WHERE user_id=?", params![user_id], |r| r.get(0))
}

pub fn create(conn: &Connection, user_id: i64, title: &str) -> rusqlite::Result<i64> {
    super::exec_cached(conn, "INSERT INTO todos(user_id, title) VALUES(?,?)", params![user_id, title])?;
    Ok(conn.last_insert_rowid())
}

pub fn get(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<Option<TodoRow>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT id, title, done FROM todos WHERE id=? AND user_id=?", params![id, user_id], map_row).optional()
}

pub fn update_title(conn: &Connection, id: i64, user_id: i64, title: &str) -> rusqlite::Result<bool> {
    let n = super::exec_cached(conn, "UPDATE todos SET title=? WHERE id=? AND user_id=?", params![title, id, user_id])?;
    Ok(n > 0)
}

pub fn set_done(conn: &Connection, id: i64, user_id: i64, done: bool) -> rusqlite::Result<bool> {
    let n = super::exec_cached(conn, "UPDATE todos SET done=? WHERE id=? AND user_id=?", params![done as i64, id, user_id])?;
    Ok(n > 0)
}

pub fn toggle(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE todos SET done = 1-done WHERE id=? AND user_id=?", params![id, user_id])?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM todos WHERE id=? AND user_id=?", params![id, user_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn ops() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "t@t.id", "", "h").unwrap();
        let id = super::create(&c, uid, "one").unwrap();
        assert_eq!(super::count(&c, uid).unwrap(), 1);
        assert_eq!(super::list_page(&c, uid, 10, 0).unwrap().len(), 1);
        super::toggle(&c, id, uid).unwrap();
        assert!(super::list_page(&c, uid, 10, 0).unwrap()[0].done);
        // API backing fns: get / rename / set_done are owner-scoped.
        assert!(super::get(&c, id, uid).unwrap().is_some());
        assert!(super::get(&c, id, 9999).unwrap().is_none());
        assert!(super::update_title(&c, id, uid, "renamed").unwrap());
        assert!(!super::update_title(&c, id, 9999, "nope").unwrap());
        assert!(super::set_done(&c, id, uid, false).unwrap());
        assert!(!super::get(&c, id, uid).unwrap().unwrap().done);
        assert!(!super::set_done(&c, id, 9999, true).unwrap());
        super::delete(&c, id, uid).unwrap();
        assert_eq!(super::count(&c, uid).unwrap(), 0);
        assert!(super::list_page(&c, 9999, 10, 0).unwrap().is_empty());
    }
}
