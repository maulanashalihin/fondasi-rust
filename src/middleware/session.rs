use rusqlite::Connection;

use crate::{auth::token, cookies, db};

#[derive(Clone, Debug)]
pub struct User {
    #[allow(dead_code)]
    pub id: i64,
    pub email: String,
    pub name: String,
    pub role: String,
}

impl User {
    /// Display name: the user's name, or the email when unnamed.
    pub fn display(&self) -> String {
        if self.name.is_empty() {
            self.email.clone()
        } else {
            self.name.clone()
        }
    }

    /// Mirrors fondasi `User.IsAdmin()`: only `role == "admin"` passes RequireRole.
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

/// Outcome of a session lookup: the user when logged in, plus the token
/// hash to delete when the session exists but is expired (the session
/// filter performs that delete through the writer queue).
pub struct Load {
    pub user: Option<User>,
    pub expired_hash: Option<String>,
}

/// Mirrors fondasi middleware.LoadUser: cookie -> user. Expired sessions
/// are reported for deletion and treated as logged out; DB errors are anon.
pub fn load(read: &Connection, headers: &ntex::http::HeaderMap) -> Load {
    let Some(raw) = cookies::get(headers, token::SESSION_COOKIE) else {
        return Load {
            user: None,
            expired_hash: None,
        };
    };
    let hash = token::hash_token(&raw);
    match db::query(read, |c| db::sessions::user_by_token(c, &hash)) {
        Ok(Some(u)) if db::sessions::is_expired(u.expires_at) => Load {
            user: None,
            expired_hash: Some(hash),
        },
        Ok(Some(u)) => Load {
            user: Some(User {
                id: u.id,
                email: u.email,
                name: u.name,
                role: u.role,
            }),
            expired_hash: None,
        },
        _ => Load {
            user: None,
            expired_hash: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::test_pool;
    use ntex::http::HeaderMap;

    fn headers_with_cookie(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(ntex::http::header::COOKIE, v.parse().unwrap());
        h
    }

    #[test]
    fn anon_without_cookie() {
        let (pool, _conn) = test_pool();
        let read = pool.read_conn().unwrap();
        let out = load(&read, &HeaderMap::new());
        assert!(out.user.is_none() && out.expired_hash.is_none());
    }

    #[tokio::test]
    async fn login_and_expired() {
        let (pool, conn) = test_pool();
        let uid = db::users::create(&conn, "lu@t.id", "", "h").unwrap();
        drop(conn);
        let (raw, hash) = crate::auth::token::new_token();
        let p2 = pool.clone();
        db::write(&p2, move |c| {
            db::sessions::create(c, &hash, uid, db::sessions::expiry_secs(3600))
        })
        .await
        .unwrap();
        let read = pool.read_conn().unwrap();
        let out = load(
            &read,
            &headers_with_cookie(&format!("fondasi_session={raw}")),
        );
        assert_eq!(out.user.unwrap().email, "lu@t.id");

        // expire it -> anon + hash reported for deletion; delete via writer, count 0
        let p3 = pool.clone();
        db::write(&p3, |c| {
            c.execute("UPDATE sessions SET expires_at=strftime('%s','now')-1", [])
        })
        .await
        .unwrap();
        let out = load(
            &read,
            &headers_with_cookie(&format!("fondasi_session={raw}")),
        );
        assert!(out.user.is_none());
        let h = out.expired_hash.clone().unwrap();
        let p4 = pool.clone();
        db::write(&p4, move |c| db::sessions::delete(c, &h))
            .await
            .unwrap();
        let read2 = pool.read_conn().unwrap();
        let left: i64 = read2
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn unknown_token_is_anon() {
        let (pool, _conn) = test_pool();
        let read = pool.read_conn().unwrap();
        let out = load(&read, &headers_with_cookie("fondasi_session=doesnotexist"));
        assert!(out.user.is_none());
    }

    #[test]
    fn db_error_is_anon() {
        let (pool, conn) = test_pool();
        conn.execute("DROP TABLE sessions", []).unwrap();
        drop(conn);
        let read = pool.read_conn().unwrap();
        let out = load(&read, &headers_with_cookie("fondasi_session=whatever"));
        assert!(out.user.is_none());
    }
}
