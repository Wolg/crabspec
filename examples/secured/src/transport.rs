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
//! - errors drop the URL (it may hold a query API key), and nothing logs headers.
//!
//! Only requests that are safe to send twice are retried: `GET`, `HEAD`, `OPTIONS`, `PUT` and
//! `DELETE`. A `POST` or `PATCH` that timed out may have been applied, so it goes once.

use std::time::Duration;

use axum::body::Bytes;
use axum::http;
use reqwest_middleware::{ClientBuilder, ClientWithMiddleware};
use reqwest_retry::RetryTransientMiddleware;
use reqwest_retry::policies::ExponentialBackoff;

use crate::api::client::{ClientError, DEFAULT_MAX_RESPONSE_SIZE, ResponseLimit, Transport};

/// A [`Transport`] with retries (for idempotent methods) and, with the `otel` feature,
/// `reqwest-tracing` spans.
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

/// `reqwest-tracing`'s default span records the method, scheme, host and port, not the URL
/// (`SpanBackendWithUrl` would add it, query API key included) and no headers.
#[cfg(feature = "otel")]
fn with_tracing(builder: ClientBuilder) -> ClientBuilder {
    builder.with(reqwest_tracing::TracingMiddleware::default())
}

#[cfg(not(feature = "otel"))]
fn with_tracing(builder: ClientBuilder) -> ClientBuilder {
    builder
}

fn replay_safe(method: &http::Method) -> bool {
    use http::Method;
    [Method::GET, Method::HEAD, Method::OPTIONS, Method::PUT, Method::DELETE].contains(method)
}

/// reqwest's errors carry the URL, which may hold a query API key: dropped.
fn transport_error(error: reqwest_middleware::Error) -> ClientError {
    match error {
        reqwest_middleware::Error::Reqwest(e) => ClientError::transport(e.without_url()),
        reqwest_middleware::Error::Middleware(e) => ClientError::transport(e),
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
