//! The tracing recipe (docs/recipes.md, src/observability.rs). Alone in its test binary: a
//! thread-local subscriber misses callsites that other tests' threads registered first.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

/// A `tracing` writer that keeps what is written, for asserting on.
#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn request_spans_carry_the_operation_id_not_the_credentials() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt().with_writer(move || writer.clone()).with_ansi(false).finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let request = Request::get("/profile?api_key=key-123").header("authorization", "Bearer alice-token").body(Body::empty()).unwrap();
    let response = secured::server().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("request{"), "the span has a fixed name: {logged}");
    assert!(logged.contains("operation=\"getProfile\""), "{logged}");
    assert!(logged.contains("http.route=\"/profile\""), "{logged}");
    assert!(!logged.contains("alice-token") && !logged.contains("key-123"), "credentials were logged: {logged}");
}
