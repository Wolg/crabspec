//! Paymenter's admin API (https://github.com/Paymenter/Paymenter, MIT) served from a Laravel
//! for Rust application. Paymenter generates `openapi.json` from its Laravel code with
//! Scramble every night; crabspec turns it into the typed API in `src/api`, and
//! `src/handlers` holds the hand-written logic (invoices and invoice items so far).
//!
//! Regenerate after updating the spec:
//!
//! ```sh
//! crabspec generate openapi.json -o src/api --module
//! crabspec scaffold openapi.json -o src/handlers   # lists methods the spec added
//! ```

pub mod api;
pub mod handlers;
pub mod testing;

use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use tower::ServiceExt;

pub fn configure() -> ApplicationBuilder {
    Application::configure().with_routing(|routing, _| {
        routing.web(web).api(api);
    })
}

fn web(route: &mut Router) {
    route.get("/", async || "Paymenter's admin API, in Rust, under /api/v1/admin");
}

/// Laravel's `api` group serves under `/api`, as Paymenter does. Requests matching
/// `/api/{*path}` go to crabspec's router, which matches the spec's own paths
/// (`/v1/admin/invoices`), so it's nested under `/api` too.
fn api(route: &mut Router) {
    let api = axum::Router::new().nest("/api", handlers::router(handlers::App::default()));
    route.any("/{*path}", move |request: axum::extract::Request| {
        let api = api.clone();
        async move { api.oneshot(request).await.unwrap_or_else(|never| match never {}) }
    });
}
