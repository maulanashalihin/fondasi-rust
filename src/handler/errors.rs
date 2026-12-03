use axum::{
    Router,
    http::header,
    response::{Html, IntoResponse},
};

use super::AppState;
use crate::templates;

pub fn routes() -> Router<AppState> {
    Router::new().fallback(not_found)
}

async fn not_found(req: axum::extract::Request) -> impl IntoResponse {
    let ctx = super::Ctx::from_request(&req);
    let body = templates::s(templates::ErrorT { code: 404, title: "Page not found.".into() });
    (
        axum::http::StatusCode::NOT_FOUND,
        Html(templates::page(&templates::Ctx {
            title: "404", desc: "Not found.", user: ctx.user.map(|u| crate::templates::DisplayUser::new(u.display(), u.email.clone(), u.is_admin())),
            csrf: ctx.csrf, flash: ctx.flash,
        }, body)),
    )
}

pub(crate) async fn security_txt() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            // Truly static bytes, no cookies, no CSRF: safe for shared caches.
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        "Contact: https://github.com/maulanashalihin/fondasi-rust/security/advisories/new\nExpires: 2030-01-01T00:00:00Z\nPreferred-Languages: en\n",
    )
}

#[cfg(test)]
mod tests {
    use super::super::testsupport;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn not_found_and_security_txt() {
        let mut t = testsupport::T::login("err@t.id").await;
        let (s, b) = t.get("/no-such-page").await;
        // fallback router: 404 page (even without login)
        let _ = s;
        assert!(b.contains("404") || s == StatusCode::NOT_FOUND, "{b}");
        let (s, b) = t.get("/.well-known/security.txt").await;
        assert!(s == StatusCode::OK && b.contains("security/advisories"), "{b}");
    }
}
