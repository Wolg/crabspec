//! The client transport's spans (src/transport.rs, `SafeSpanBackend`): a failed request with a
//! query API key must not put the key in any span field or event. Alone in its test binary,
//! like tests/tracing.rs.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use secured::api::client::Transport;
use secured::transport::MiddlewareTransport;
use tracing_subscriber::fmt::format::FmtSpan;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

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
async fn client_spans_do_not_record_a_query_key() {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        // Closing spans prints every recorded field.
        .with_span_events(FmtSpan::CLOSE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let transport = MiddlewareTransport::new(1, Duration::from_millis(1), Duration::from_millis(2));
    let request = axum::http::Request::get(format!("http://127.0.0.1:{port}/me?api_key=SECRET-KEY-42")).body(Bytes::new()).unwrap();
    transport.send(request).await.unwrap_err();

    let logged = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("http client request"), "the span was recorded: {logged}");
    assert!(logged.contains("error.type=\"connect\""), "{logged}");
    assert!(logged.contains("url.path=\"/me\""), "{logged}");
    assert!(!logged.contains("SECRET-KEY-42") && !logged.contains("api_key"), "the key was recorded: {logged}");
}
