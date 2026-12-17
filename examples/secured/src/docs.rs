//! Recipe: serve the spec and an interactive API reference from the same router.
//! See [docs/recipes.md](../../../docs/recipes.md#serve-the-spec-and-an-api-reference).
//!
//! The spec is compiled into the binary with `include_str!`, so what `/openapi.yaml` serves is
//! the file the routes were generated from (the generator's `--check` keeps them in step).
//!
//! The reference page loads Scalar from a CDN, pinned to one version with a Subresource Integrity
//! hash: the browser refuses the script if the CDN serves anything else. That means the page
//! needs network access to `cdn.jsdelivr.net`, and a Content-Security-Policy must allow that
//! origin in `script-src` (plus the inline `<script>` below, or move it into a file you serve).
//! For an offline or locked-down deployment, vendor the file and serve it from the router too.

use axum::Router;
use axum::http::header;
use axum::response::{Html, IntoResponse};
use axum::routing::get;

/// The spec, as checked in next to `Cargo.toml`.
pub const SPEC: &str = include_str!("../openapi.yaml");

/// The Scalar version the page loads, and the SRI hash of
/// `https://cdn.jsdelivr.net/npm/@scalar/api-reference@<version>/dist/browser/standalone.js`.
/// To upgrade, change both:
/// `curl -sL <url> | openssl dgst -sha384 -binary | openssl base64 -A`.
pub const SCALAR_VERSION: &str = "1.88.2";
pub const SCALAR_SRI: &str = "sha384-vKVX4PnhFVREy/cOisjGw8WYNsEQEIeg9rgRioa/oWYHDcL2dwfuvOcr5KPzWbnN";

/// `GET /openapi.yaml` (the spec) and `GET /docs` (the API reference). Merge them into the app:
/// `app().merge(docs::routes())`. They are outside the spec, so they need no credentials.
pub fn routes() -> Router {
    Router::new().route("/openapi.yaml", get(spec)).route("/docs", get(reference))
}

async fn spec() -> impl IntoResponse {
    // `application/yaml` is the registered type (RFC 9512).
    ([(header::CONTENT_TYPE, "application/yaml")], SPEC)
}

async fn reference() -> Html<String> {
    Html(format!(
        r#"<!doctype html>
<html>
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Secured API reference</title>
  </head>
  <body>
    <div id="app"></div>
    <script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference@{SCALAR_VERSION}/dist/browser/standalone.js"
            integrity="{SCALAR_SRI}" crossorigin="anonymous"></script>
    <script>Scalar.createApiReference('#app', {{ url: '/openapi.yaml' }})</script>
  </body>
</html>
"#
    ))
}
