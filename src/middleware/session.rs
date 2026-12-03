use axum::{extract::{Request, State}, middleware::Next, response::Response};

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
        if self.name.is_empty() { self.email.clone() } else { self.name.clone() }
    }

    /// Mirrors Go `User.IsAdmin()`: only `role == "admin"` passes RequireRole.
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

/// Mirrors fondasi middleware.LoadUser: cookie -> user in extensions.
/// Expired sessions are deleted and treated as logged out.
pub async fn load_user(State(pool): State<db::Pool>, mut req: Request, next: Next) -> Response {
    if let Some(raw) = cookies::get(req.headers(), token::SESSION_COOKIE) {
        let hash = token::hash_token(&raw);
        let pool2 = pool.clone();
        if let Ok(row) = db::blocking(&pool2, {
            let h = hash.clone();
            move |c| db::sessions::user_by_token(c, &h)
        })
        .await
        {
            match row {
                Some(u) if db::sessions::is_expired(u.expires_at) => {
                    let pool3 = pool.clone();
                    let h = hash.clone();
                    let _ = db::blocking(&pool3, move |c| db::sessions::delete(c, &h)).await;
                }
                Some(u) => {
                    req.extensions_mut().insert(User { id: u.id, email: u.email, name: u.name, role: u.role });
                }
                None => {}
            }
        }
    }
    next.run(req).await
}

pub fn current(req: &Request) -> Option<User> {
    req.extensions().get::<User>().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::test_pool;
    use axum::{Router, routing::get};
    use tower::ServiceExt;

    fn app(pool: db::Pool) -> Router {
        Router::new()
            .route("/", get(|req: Request| async move {
                match current(&req) {
                    Some(u) => u.email,
                    None => "anon".to_string(),
                }
            }))
            .layer(axum::middleware::from_fn_with_state(pool.clone(), load_user))
            .with_state(pool)
    }

    #[tokio::test]
    async fn anon_without_cookie() {
        let (pool, _) = test_pool();
        let b = app(pool).oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        let bytes = axum::body::to_bytes(b.into_body(), 64).await.unwrap();
        assert_eq!(&bytes[..], b"anon");
    }

    #[tokio::test]
    async fn login_and_expired() {
        let (pool, conn) = test_pool();
        let uid = db::users::create(&conn, "lu@t.id", "", "h").unwrap();
        drop(conn);
        let (raw, hash) = crate::auth::token::new_token();
        let p2 = pool.clone();
        db::blocking(&p2, move |c| db::sessions::create(c, &hash, uid, db::sessions::expiry_secs(3600))).await.unwrap();
        let req = Request::builder().uri("/").header("cookie", format!("fondasi_session={raw}")).body(axum::body::Body::empty()).unwrap();
        let resp = app(pool.clone()).oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&bytes[..], b"lu@t.id");

        // expire it -> anon + row deleted
        let p3 = pool.clone();
        db::blocking(&p3, move |c| {
            c.execute("UPDATE sessions SET expires_at=strftime('%s','now')-1", [])
        }).await.unwrap();
        let req = Request::builder().uri("/").header("cookie", format!("fondasi_session={raw}")).body(axum::body::Body::empty()).unwrap();
        let resp = app(pool.clone()).oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&bytes[..], b"anon");
        let p4 = pool.clone();
        let left: i64 = db::blocking(&p4, move |c| {
            c.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        }).await.unwrap();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn unknown_token_is_anon() {
        let (pool, _) = test_pool();
        let req = Request::builder().uri("/").header("cookie", "fondasi_session=doesnotexist").body(axum::body::Body::empty()).unwrap();
        let resp = app(pool).oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&bytes[..], b"anon");
    }

    #[tokio::test]
    async fn db_error_is_anon() {
        let (pool, conn) = test_pool();
        conn.execute("DROP TABLE sessions", []).unwrap();
        drop(conn);
        let req = Request::builder().uri("/").header("cookie", "fondasi_session=whatever").body(axum::body::Body::empty()).unwrap();
        let resp = app(pool).oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 64).await.unwrap();
        assert_eq!(&bytes[..], b"anon");
    }
}
