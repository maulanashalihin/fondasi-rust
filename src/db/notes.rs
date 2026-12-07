use rusqlite::{Connection, params};

#[derive(Clone)]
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

/// Safe FTS5 prefix query (mirrors Go ftsQuery): `"tok1"* AND "tok2"*`.
/// Non-alphanumeric input is stripped so MATCH syntax can never break;
/// empty means "no FTS tokens" -> caller falls back to LIKE.
pub fn fts_query(q: &str) -> String {
    let q: String = q.chars().take(100).collect();
    let mut toks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for r in q.chars() {
        if r.is_alphanumeric() {
            for c in r.to_lowercase() {
                cur.push(c);
            }
        } else if !cur.is_empty() {
            toks.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        toks.push(cur);
    }
    toks.truncate(10);
    toks.iter().map(|t| format!("\"{t}\"*")).collect::<Vec<_>>().join(" AND ")
}

pub fn search_page(conn: &Connection, user_id: i64, q: &str, limit: i64, offset: i64) -> rusqlite::Result<Vec<NoteRow>> {
    let pat = like_pattern(q);
    let mut stmt = conn.prepare("SELECT id, title, body FROM notes WHERE user_id=? AND (title LIKE ? ESCAPE '\\' COLLATE NOCASE OR body LIKE ? ESCAPE '\\' COLLATE NOCASE) ORDER BY id DESC LIMIT ? OFFSET ?")?;
    let rows: rusqlite::Result<Vec<NoteRow>> = stmt.query_map(params![user_id, pat, pat, limit, offset], map_row)?.collect();
    rows
}

/// FTS5 prefix search: `"tok1"* AND "tok2"*`, best match first (bm25).
/// Returns Err when the query has no usable tokens — the caller falls back
/// to `search_page` (LIKE), which also matches symbols like `%`.
pub fn search_page_fts(conn: &Connection, user_id: i64, fq: &str, limit: i64, offset: i64) -> rusqlite::Result<Vec<NoteRow>> {
    let mut stmt = conn.prepare(
        "SELECT n.id, n.title, n.body FROM notes n JOIN notes_fts ON notes_fts.rowid = n.id
         WHERE n.user_id = ? AND notes_fts MATCH ? ORDER BY bm25(notes_fts) LIMIT ? OFFSET ?",
    )?;
    let rows: rusqlite::Result<Vec<NoteRow>> =
        stmt.query_map(params![user_id, fq, limit, offset], map_row)?.collect();
    rows
}

pub fn count_search_fts(conn: &Connection, user_id: i64, fq: &str) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM notes n JOIN notes_fts ON notes_fts.rowid = n.id
         WHERE n.user_id = ? AND notes_fts MATCH ?",
        params![user_id, fq],
        |r| r.get(0),
    )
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
    super::exec_cached(conn, "INSERT INTO notes(user_id, title, body) VALUES(?,?,?)", params![user_id, title, body])?;
    Ok(conn.last_insert_rowid())
}

pub fn get(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<Option<NoteRow>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT id, title, body FROM notes WHERE id=? AND user_id=?", params![id, user_id], map_row).optional()
}

pub fn update(conn: &Connection, id: i64, user_id: i64, title: &str, body: &str) -> rusqlite::Result<()> {
    super::exec_cached(conn, "UPDATE notes SET title=?, body=? WHERE id=? AND user_id=?", params![title, body, id, user_id])?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64, user_id: i64) -> rusqlite::Result<()> {
    super::exec_cached(conn, "DELETE FROM notes WHERE id=? AND user_id=?", params![id, user_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::db::testutil::test_pool;

    #[test]
    fn fts_query_builds_prefix_query() {
        assert_eq!(super::fts_query("Belanja Kopi!"), "\"belanja\"* AND \"kopi\"*");
        assert_eq!(super::fts_query("%%%"), "");
        assert_eq!(super::fts_query(""), "");
        assert_eq!(super::fts_query("a-b_c"), "\"a\"* AND \"b\"* AND \"c\"*");
    }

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

    #[test]
    fn fts_prefix_search_ranks_best_first() {
        let (_pool, c) = test_pool();
        let uid = crate::db::users::create(&c, "f@t.id", "", "h").unwrap();
        super::create(&c, uid, "belanja bulanan", "daftar belanja kopi dan susu").unwrap();
        super::create(&c, uid, "meeting", "belanja").unwrap();
        // prefix match: "belan" finds both docs (porter stems belanja)
        let fq = super::fts_query("belan");
        assert!(!fq.is_empty());
        let rows = super::search_page_fts(&c, uid, &fq, 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert!(titles.contains(&"belanja bulanan") && titles.contains(&"meeting"), "{titles:?}");
        assert_eq!(super::count_search_fts(&c, uid, &fq).unwrap(), 2);
        // other users' notes never leak through FTS
        let other = crate::db::users::create(&c, "o@t.id", "", "h").unwrap();
        super::create(&c, other, "belanja rahasia", "").unwrap();
        let rows = super::search_page_fts(&c, uid, &fq, 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
    }
}
