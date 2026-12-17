//! The Rust recipes of docs/recipes.md, as they are in src/: serving the spec and its API
//! reference and the retrying client transport. Tracing is in tests/tracing.rs.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use http_body_util::BodyExt;
use secured::api::client::{Client, ClientError, ResponseLimit, Transport};
use secured::api::models::ProfilePatch;
use secured::api::rt::Presence;
use secured::api::server::*;
use secured::transport::MiddlewareTransport;
use tower::ServiceExt;

async fn get_text(app: Router, uri: &str) -> (StatusCode, String, String) {
    let response = app.oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let content_type = response.headers()["content-type"].to_str().unwrap().to_string();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn the_spec_and_the_reference_are_served() {
    let (status, content_type, body) = get_text(secured::server(), "/openapi.yaml").await;
    assert_eq!((status, content_type.as_str()), (StatusCode::OK, "application/yaml"));
    assert_eq!(body, std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.yaml")).unwrap());

    let (status, content_type, body) = get_text(secured::server(), "/docs").await;
    assert_eq!((status, content_type.as_str()), (StatusCode::OK, "text/html; charset=utf-8"));
    let pinned = format!("@scalar/api-reference@{}/dist/browser/standalone.js", secured::docs::SCALAR_VERSION);
    assert!(body.contains(&pinned) && body.contains(secured::docs::SCALAR_SRI), "{body}");
    assert!(body.contains("url: '/openapi.yaml'"), "{body}");
}

/// A server on localhost where `GET /me` fails with `503` `failures` times before answering,
/// and `PATCH /profile` always fails. It counts the requests each gets.
async fn flaky(failures: usize, name_len: usize) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let gets = Arc::new(AtomicUsize::new(0));
    let patches = Arc::new(AtomicUsize::new(0));
    let (g, p) = (gets.clone(), patches.clone());
    let app = Router::new().route(
        "/me",
        get(move || {
            let g = g.clone();
            async move {
                if g.fetch_add(1, Ordering::SeqCst) < failures {
                    Err(StatusCode::SERVICE_UNAVAILABLE)
                } else {
                    Ok(axum::Json(serde_json::json!({ "name": "x".repeat(name_len) })))
                }
            }
        }),
    );
    let app = app.route(
        "/profile",
        axum::routing::patch(move || {
            let p = p.clone();
            async move {
                p.fetch_add(1, Ordering::SeqCst);
                StatusCode::SERVICE_UNAVAILABLE
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, gets, patches)
}

fn retrying(url: &str) -> Client<MiddlewareTransport> {
    Client::with_transport(MiddlewareTransport::new(3, Duration::from_millis(1), Duration::from_millis(5)), url)
}

#[tokio::test]
async fn idempotent_requests_are_retried() {
    let (url, gets, _) = flaky(2, 5).await;
    match retrying(&url).default().me(MeRequest {}).await.unwrap() {
        MeResponse::Ok(caller) => assert_eq!(caller.name, "xxxxx"),
        other => panic!("expected 200, got {other:?}"),
    }
    assert_eq!(gets.load(Ordering::SeqCst), 3, "two 503s, then the answer");
}

#[tokio::test]
async fn retries_give_up_after_the_limit() {
    let (url, gets, _) = flaky(usize::MAX, 5).await;
    let error = retrying(&url).default().me(MeRequest {}).await.unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::SERVICE_UNAVAILABLE));
    assert_eq!(gets.load(Ordering::SeqCst), 4, "the first try and three retries");
}

#[tokio::test]
async fn a_patch_is_sent_once() {
    let (url, _, patches) = flaky(0, 5).await;
    let request = UpdateProfileRequest { body: ProfilePatch { nickname: Presence::Value("n".into()), bio: Presence::Absent } };
    let error = retrying(&url).default().update_profile(request).await.unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::SERVICE_UNAVAILABLE));
    assert_eq!(patches.load(Ordering::SeqCst), 1, "a PATCH may have been applied: never replayed");
}

#[tokio::test]
async fn the_response_limit_still_applies() {
    let (url, _, _) = flaky(0, 1000).await;
    let error = retrying(&url).with_max_response_size(100).default().me(MeRequest {}).await.unwrap_err();
    assert!(matches!(error, ClientError::ResponseTooLarge { limit: 100, .. }), "{error:?}");

    // A body without `Content-Length` is counted as it is read.
    let app = Router::new().route(
        "/big",
        get(|| async { Body::from_stream(tokio_stream_of(vec![Bytes::from(vec![b'x'; 60]), Bytes::from(vec![b'x'; 60])])) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/big", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let transport = MiddlewareTransport::new(0, Duration::from_millis(1), Duration::from_millis(1));
    let mut request = axum::http::Request::get(url).body(Bytes::new()).unwrap();
    request.extensions_mut().insert(ResponseLimit(100));
    let error = transport.send(request).await.unwrap_err();
    assert!(matches!(error, ClientError::ResponseTooLarge { limit: 100, .. }), "{error:?}");
}

/// A stream of chunks, without pulling in `futures`.
fn tokio_stream_of(chunks: Vec<Bytes>) -> impl futures_core::Stream<Item = Result<Bytes, std::io::Error>> + Send {
    struct Chunks(std::vec::IntoIter<Bytes>);
    impl futures_core::Stream for Chunks {
        type Item = Result<Bytes, std::io::Error>;
        fn poll_next(mut self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Ready(self.0.next().map(Ok))
        }
    }
    Chunks(chunks.into_iter())
}

/// A URL nothing listens on, with a query API key.
async fn closed_port_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}/me?api_key=SECRET-KEY-42")
}

/// Every way an error can be shown: `Display`, `Debug` and each `source()`, both ways too.
fn everything_shown(error: &ClientError) -> String {
    let mut shown = format!("{error}\n{error:?}\n");
    if let ClientError::Transport(inner) = error {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(&**inner);
        while let Some(e) = next {
            shown.push_str(&format!("{e}\n{e:?}\n"));
            next = e.source();
        }
    }
    shown
}

#[tokio::test]
async fn failed_requests_do_not_leak_a_query_key() {
    let url = closed_port_url().await;
    // Retried (a GET, wrapped in reqwest-retry's error) and not retried (a POST).
    for (retries, method) in [(2, "GET"), (0, "GET"), (2, "POST")] {
        let transport = MiddlewareTransport::new(retries, Duration::from_millis(1), Duration::from_millis(2));
        let request = axum::http::Request::builder().method(method).uri(&url).body(Bytes::new()).unwrap();
        let error = transport.send(request).await.unwrap_err();
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        let shown = everything_shown(&error);
        assert!(!shown.contains("SECRET-KEY-42") && !shown.contains("api_key"), "{method} with {retries} retries leaked the key:\n{shown}");
    }
}
