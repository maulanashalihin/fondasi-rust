use std::any::Any;

use axum::{http::StatusCode, response::{IntoResponse, Response}};
use tower_http::catch_panic::CatchPanicLayer;

/// Panic di handler -> 500 (bukan plaintext, bukan conn reset).
/// Dipasang paling luar agar selalu jalan.
pub fn layer() -> CatchPanicLayer<fn(Box<dyn Any + Send + 'static>) -> Response> {
    CatchPanicLayer::custom(handle_panic)
}

fn handle_panic(_err: Box<dyn Any + Send + 'static>) -> Response {
    tracing::error!("panic ditangkap -> 500");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<h1>500</h1><p>Something broke.</p>",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::Request, routing::get};
    use tower::ServiceExt;

    #[tokio::test]
    async fn panic_jadi_500() {
        async fn boom() -> &'static str {
            panic!("boom")
        }
        let app = Router::new().route("/", get(boom)).layer(layer());
        let r = app
            .oneshot(Request::builder().uri("/").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
