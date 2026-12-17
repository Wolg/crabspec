//! Recipe: retries and other `reqwest-middleware` middleware for the generated client.
//! See [docs/recipes.md](../../../docs/recipes.md#client-retries-and-middleware).
//!
//! The generated `Client` sends through a [`Transport`]; this one sends through a
//! `reqwest_middleware::ClientWithMiddleware` and keeps what the default transport guarantees:
//!
//! - the response body is read against the client's size limit (the `ResponseLimit` request
//!   extension), stopping as soon as it is passed;
//! - redirects are off and no `Referer` is sent (credentials in headers or the query would
//!   follow them);
//! - errors drop the URL (it may hold a query API key), including reqwest errors that a
//!   middleware wrapped (`reqwest-retry`'s `RetryError`), and nothing logs headers;
//! - client spans ([`SafeSpanBackend`]) record the method, host, path and status, never the
//!   query or the raw error text: `reqwest-tracing`'s default backend records the error's
//!   `Display` and `Debug`, which include the URL.
//!
//! Only requests that are safe to send twice are retried: `GET`, `HEAD`, `OPTIONS`, `PUT` and
//! `DELETE`. A `POST` or `PATCH` that timed out may have been applied, so it goes once.

use std::time::Duration;

use axum::body::Bytes;
use axum::http;
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use reqwest_retry::{RetryError, RetryTransientMiddleware};
use reqwest_tracing::{ReqwestOtelSpanBackend, TracingMiddleware};
use tracing::Span;
use tracing::field::Empty;
use reqwest_retry::policies::ExponentialBackoff;

use crate::api::client::{ClientError, DEFAULT_MAX_RESPONSE_SIZE, ResponseLimit, Transport};

/// A [`Transport`] with retries (for idempotent methods) and `reqwest-tracing` spans.
#[derive(Clone)]
pub struct MiddlewareTransport {
    retrying: ClientWithMiddleware,
    once: ClientWithMiddleware,
}

impl MiddlewareTransport {
    /// Retries transient failures (connection errors, timeouts, `408`, `429`, `5xx`) up to
    /// `max_retries` times with exponential backoff between `min_backoff` and `max_backoff`.
    pub fn new(max_retries: u32, min_backoff: Duration, max_backoff: Duration) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .timeout(Duration::from_secs(30))
            .build()
            .expect("a reqwest client with no redirects builds");
        let policy = ExponentialBackoff::builder().retry_bounds(min_backoff, max_backoff).build_with_max_retries(max_retries);
        // Tracing goes outside the retries: one span per call, not per attempt.
        let retrying = with_tracing(ClientBuilder::new(http.clone())).with(RetryTransientMiddleware::new_with_policy(policy)).build();
        let once = with_tracing(ClientBuilder::new(http)).build();
        MiddlewareTransport { retrying, once }
    }
}

fn with_tracing(builder: ClientBuilder) -> ClientBuilder {
    builder.with(TracingMiddleware::<SafeSpanBackend>::new())
}

/// A `reqwest-tracing` span backend that records nothing that can hold a credential.
///
/// The default backend (`DefaultSpanBackend`) leaves the URL out of the span, but on a failed
/// request records `error.message` and `error.cause_chain`, the error's `Display` and `Debug`,
/// and a reqwest error's text includes the full URL, query API key included.
/// `SpanBackendWithUrl` records the URL outright. This one records the method, host, path,
/// status and, on failure, only a coarse error kind.
pub struct SafeSpanBackend;

impl ReqwestOtelSpanBackend for SafeSpanBackend {
    fn on_request_start(request: &reqwest::Request, _: &mut http::Extensions) -> Span {
        let url = request.url();
        tracing::info_span!(
            "http client request",
            otel.kind = "client",
            http.request.method = %request.method(),
            server.address = url.host_str(),
            url.path = url.path(),
            http.response.status_code = Empty,
            otel.status_code = Empty,
            error.type = Empty,
        )
    }

    fn on_request_end(span: &Span, outcome: &reqwest_middleware::Result<reqwest::Response>, _: &mut http::Extensions) {
        match outcome {
            Ok(response) => {
                span.record("http.response.status_code", response.status().as_u16());
                if response.status().is_server_error() {
                    span.record("otel.status_code", "ERROR");
                }
            }
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                span.record("error.type", error_kind(error));
            }
        }
    }
}

/// A fixed description of a failure, with no text from the error itself.
fn error_kind(error: &reqwest_middleware::Error) -> &'static str {
    match error {
        reqwest_middleware::Error::Reqwest(e) if e.is_timeout() => "timeout",
        reqwest_middleware::Error::Reqwest(e) if e.is_connect() => "connect",
        reqwest_middleware::Error::Reqwest(_) => "request",
        reqwest_middleware::Error::Middleware(e) => match e.downcast_ref::<RetryError>() {
            // The tracing middleware sits outside the retries: look at the last attempt.
            Some(RetryError::WithRetries { err, .. } | RetryError::Error(err)) => error_kind(err),
            None => "middleware",
        },
    }
}

fn replay_safe(method: &http::Method) -> bool {
    use http::Method;
    [Method::GET, Method::HEAD, Method::OPTIONS, Method::PUT, Method::DELETE].contains(method)
}

/// reqwest's errors carry the URL, which may hold a query API key: dropped.
fn transport_error(error: reqwest_middleware::Error) -> ClientError {
    ClientError::Transport(sanitize(error))
}

/// The error without any URL in it. reqwest errors are rebuilt with `without_url()`, also when
/// a middleware wrapped them (`reqwest-retry`'s `RetryError`, possibly nested); a middleware
/// error of another type is replaced by a fixed message, since its text may quote the URL.
fn sanitize(error: reqwest_middleware::Error) -> Box<dyn std::error::Error + Send + Sync> {
    match error {
        reqwest_middleware::Error::Reqwest(e) => Box::new(e.without_url()),
        reqwest_middleware::Error::Middleware(e) => match e.downcast::<RetryError>() {
            Ok(RetryError::WithRetries { retries, err }) => Box::new(GaveUp { retries, source: sanitize(err) }),
            Ok(RetryError::Error(err)) => sanitize(err),
            Err(e) => match e.downcast::<reqwest::Error>() {
                Ok(e) => Box::new(e.without_url()),
                Err(_) => "a client middleware failed".into(),
            },
        },
    }
}

/// `reqwest-retry`'s `RetryError::WithRetries`, holding the sanitized error.
#[derive(Debug)]
struct GaveUp {
    retries: u32,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for GaveUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "request failed after {} retries", self.retries)
    }
}

impl std::error::Error for GaveUp {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

impl Transport for MiddlewareTransport {
    async fn send(&self, request: http::Request<Bytes>) -> Result<http::Response<Bytes>, ClientError> {
        let limit = request.extensions().get::<ResponseLimit>().map_or(DEFAULT_MAX_RESPONSE_SIZE, |l| l.0);
        let client = if replay_safe(request.method()) { &self.retrying } else { &self.once };
        let request = reqwest::Request::try_from(request).map_err(|e| ClientError::transport(e.without_url()))?;
        let mut response = client.execute(request).await.map_err(transport_error)?;
        let status = response.status();
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(ClientError::ResponseTooLarge { status, limit });
        }
        let headers = response.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| ClientError::transport(e.without_url()))? {
            if body.len() + chunk.len() > limit {
                return Err(ClientError::ResponseTooLarge { status, limit });
            }
            body.extend_from_slice(&chunk);
        }
        let mut out = http::Response::new(Bytes::from(body));
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        Ok(out)
    }
}
