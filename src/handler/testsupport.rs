//! Shared test harness (mirrors fondasi Go's newTestApp + postForm/get).
use std::collections::HashMap;
use std::sync::Arc;

use ntex::http::{header, header::HeaderValue, HeaderMap, StatusCode};
use ntex::service::Pipeline;
use ntex::web::{test, WebError};

use super::{Shared, WorkerState};

pub type TestApp = Pipeline<
    ntex::http::Request,
    ntex::http::Response,
    WebError<WorkerState, ntex::web::DefaultError>,
>;

pub struct T {
    pub app: TestApp,
    pub state: Shared,
    _tmp: tempfile::TempDir,
    jar: HashMap<String, String>,
}

fn set_cookies(jar: &mut HashMap<String, String>, headers: &HeaderMap) {
    for v in headers.get_all(header::SET_COOKIE) {
        if let Ok(s) = v.to_str() {
            if let Some((kv, _)) = s.split_once(';') {
                if let Some((k, val)) = kv.split_once('=') {
                    if s.contains("Max-Age=0") {
                        jar.remove(k.trim());
                    } else {
                        jar.insert(k.trim().to_string(), val.to_string());
                    }
                }
            }
        }
    }
}

pub async fn build_test_app(state: Shared) -> TestApp {
    build_app(state).await.0
}

async fn build_app(state: Shared) -> (TestApp, WorkerState) {
    let worker = WorkerState::new(Arc::new(state.clone()));
    let app = test::init_service_st(worker.clone(), super::app(state)).await;
    (app, worker)
}

impl T {
    pub async fn new(verify: bool) -> Self {
        let (state, tmp) = Shared::test_with(verify);
        let (app, _worker) = build_app(state.clone()).await;
        Self {
            app,
            state,
            _tmp: tmp,
            jar: HashMap::new(),
        }
    }

    /// Rebuild the pipeline from current state (cfg swaps in tests).
    pub async fn rebuild(&mut self) {
        self.app = build_test_app(self.state.clone()).await;
    }

    fn jar_header(&self) -> Option<HeaderValue> {
        if self.jar.is_empty() {
            return None;
        }
        let s = self
            .jar
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        s.parse().ok()
    }

    async fn call(
        &mut self,
        method: &str,
        uri: &str,
        body: Option<(&str, &[u8])>,
        extra: &[(&str, String)],
    ) -> (StatusCode, HeaderMap, String) {
        let mut req = match method {
            "POST" => test::TestRequest::post(),
            "PUT" => test::TestRequest::put(),
            "DELETE" => test::TestRequest::delete(),
            _ => test::TestRequest::get(),
        }
        .uri(uri);
        if let Some(h) = self.jar_header() {
            req = req.header(header::COOKIE, h);
        }
        for (k, v) in extra {
            req = req.header(*k, v.as_str());
        }
        if let Some((ct, bytes)) = body {
            req = req.header(header::CONTENT_TYPE, ct).payload(bytes.to_vec());
        }
        let resp = test::call_service(&self.app, req.to_request()).await;
        let status = resp.status();
        let headers = resp.headers().clone();
        set_cookies(&mut self.jar, &headers);
        let bytes = test::read_body(resp).await;
        (
            status,
            headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    pub async fn get(&mut self, uri: &str) -> (StatusCode, String) {
        let (s, _, b) = self.call("GET", uri, None, &[]).await;
        (s, b)
    }

    pub async fn get_full(&mut self, uri: &str) -> (StatusCode, HeaderMap, String) {
        self.call("GET", uri, None, &[]).await
    }

    pub async fn get_with_headers(
        &mut self,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, String) {
        let extra: Vec<(&str, String)> = headers.iter().map(|(k, v)| (*k, v.to_string())).collect();
        self.call("GET", uri, None, &extra).await
    }

    pub async fn post(&mut self, uri: &str, form: &str) -> (StatusCode, HeaderMap, String) {
        self.call(
            "POST",
            uri,
            Some(("application/x-www-form-urlencoded", form.as_bytes())),
            &[],
        )
        .await
    }

    pub async fn hx_post(&mut self, uri: &str, form: &str) -> (StatusCode, String) {
        let (s, _, b) = self
            .call(
                "POST",
                uri,
                Some(("application/x-www-form-urlencoded", form.as_bytes())),
                &[("hx-request", "true".to_string())],
            )
            .await;
        (s, b)
    }

    pub async fn hx_get(&mut self, uri: &str) -> (StatusCode, String) {
        let (s, _, b) = self
            .call("GET", uri, None, &[("hx-request", "true".to_string())])
            .await;
        (s, b)
    }

    pub async fn get_json(&mut self, uri: &str) -> (StatusCode, String) {
        let (s, _, b) = self
            .call(
                "GET",
                uri,
                None,
                &[("accept", "application/json".to_string())],
            )
            .await;
        (s, b)
    }

    /// Form body + `Accept: application/json` (negotiated JSON on the
    /// HTML handlers, same contract as the axum harness).
    pub async fn post_json(&mut self, uri: &str, form: &str) -> (StatusCode, String) {
        let (s, _, b) = self
            .call(
                "POST",
                uri,
                Some(("application/x-www-form-urlencoded", form.as_bytes())),
                &[("accept", "application/json".to_string())],
            )
            .await;
        (s, b)
    }

    /// Fully explicit request (method, content-type+body, extra headers)
    /// for tests that drove axum oneshot directly (bearer-auth, CSRF
    /// header tokens).
    pub async fn request_with(
        &mut self,
        method: &str,
        uri: &str,
        body: Option<(&str, &[u8])>,
        extra: &[(&str, String)],
    ) -> (StatusCode, HeaderMap, String) {
        self.call(method, uri, body, extra).await
    }

    /// JSON request with explicit method + extra headers (device-flow
    /// tests that the old axum oneshot helper served).
    pub async fn json_req(
        &mut self,
        method: &str,
        uri: &str,
        body: &str,
        extra: &[(&str, String)],
    ) -> (StatusCode, HeaderMap, String) {
        self.call(
            method,
            uri,
            Some(("application/json", body.as_bytes())),
            extra,
        )
        .await
    }

    /// Opt into ENABLE_JSON_API for this test (rebuilds the app on the new cfg).
    pub async fn enable_json_api(&mut self) {
        self.state.cfg = std::sync::Arc::new(crate::config::Config {
            enable_json_api: true,
            ..(*self.state.cfg).clone()
        });
        self.rebuild().await;
    }

    /// Register + verify + login (mirror loginTestUser).
    pub async fn login(email: &str) -> Self {
        let mut t = Self::new(true).await;
        let (s, _, _) = t
            .post("/register", &format!("email={email}&password=password123"))
            .await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (raw, hash) = crate::auth::token::new_token();
        let pool = t.state.pool.clone();
        let email2 = email.to_string();
        crate::db::write(&pool, move |c| {
            let uid: i64 =
                c.query_row("SELECT id FROM users WHERE email=?", [email2], |r| r.get(0))?;
            crate::db::resets::create_verification(c, &hash, uid)?;
            Ok::<_, rusqlite::Error>(())
        })
        .await
        .unwrap();
        let (s, _) = t.get(&format!("/verify?token={raw}")).await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        let (s, h, _) = t
            .post("/login", &format!("email={email}&password=password123"))
            .await;
        assert_eq!(s, StatusCode::SEE_OTHER);
        assert_eq!(h.get(header::LOCATION).unwrap(), "/todos");
        t
    }

    pub async fn anon(state: &Shared) -> Self {
        let (app, _worker) = build_app(state.clone()).await;
        // dummy temp dir: state owns the DB; Shared does not hold the dir
        Self {
            app,
            state: state.clone(),
            _tmp: tempfile::tempdir().unwrap(),
            jar: HashMap::new(),
        }
    }
}

/// Scalar query helper for DB assertions.
pub async fn q<T>(state: &Shared, sql: &str) -> T
where
    T: rusqlite::types::FromSql,
{
    let conn = state.pool.read_conn().unwrap();
    crate::db::query(&conn, |c| c.query_row(sql, [], |r| r.get(0))).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_cookies_sets_and_removes() {
        let mut jar = HashMap::new();
        jar.insert("fondasi_session".to_string(), "abc".to_string());
        jar.insert("other".to_string(), "1".to_string());
        // Max-Age=0 removes the cookie, others are untouched.
        let mut headers = HeaderMap::new();
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_str("fondasi_session=; Path=/; Max-Age=0").unwrap(),
        );
        set_cookies(&mut jar, &headers);
        assert!(!jar.contains_key("fondasi_session"));
        assert_eq!(jar.get("other").unwrap(), "1");
        // Plain Set-Cookie (re)stores the value.
        let mut headers = HeaderMap::new();
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_str("fondasi_session=xyz; Path=/; HttpOnly").unwrap(),
        );
        set_cookies(&mut jar, &headers);
        assert_eq!(jar.get("fondasi_session").unwrap(), "xyz");
        // Malformed values are ignored without panicking.
        let mut headers = HeaderMap::new();
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_str("no-equals-here").unwrap(),
        );
        set_cookies(&mut jar, &headers);
        assert_eq!(jar.get("fondasi_session").unwrap(), "xyz");
    }
}
