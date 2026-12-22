# Frameworks: Axum and Laravel for Rust

crabspec generates an [Axum](https://github.com/tokio-rs/axum) router. Anything that can serve an Axum router can serve a crabspec API.

## Axum

`router(...)` returns a plain `axum::Router`:

```rust
let app = handlers::router(App::new(pool))
    .layer(tower_http::trace::TraceLayer::new_for_http())
    .layer(tower_http::cors::CorsLayer::permissive());
let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
axum::serve(listener, app).await?;
```

Merge it with your own routes (`Router::merge`), or mount it under a prefix (`Router::nest("/v1", ...)`). Routes are the spec's paths as written; the `servers` URL isn't added.

## Laravel for Rust

[Laravel for Rust](https://github.com/laravel/rust) is built on Axum: its handlers take Axum extractors and can return any `http::Response`. A crabspec API mounts with one catch-all route in Laravel's `api` group:

```rust
use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::prelude::*;
use tower::ServiceExt;

pub fn configure() -> ApplicationBuilder {
    Application::configure().with_routing(|routing, _| {
        routing.web(web).api(api);
    })
}

/// Laravel's `api` group serves under `/api`; crabspec's routes are the spec's paths
/// (`/todos`), so they're nested under `/api` too.
fn api(route: &mut Router) {
    let api = axum::Router::new().nest("/api", handlers::router(handlers::App::default()));
    route.any("/{*path}", move |request: axum::extract::Request| {
        let api = api.clone();
        async move { api.oneshot(request).await.unwrap_or_else(|never| match never {}) }
    });
}
```

What you get:

- Requests under `/api/...` go through Laravel's HTTP stack and `api` middleware group, then crabspec's parsing and validation, then your handlers.
- Laravel keeps everything else: its own routes and pages, ORM, queues, cache, sessions. Handlers can use them.
- Laravel's request size limit still applies.

Details:

- `/api` itself isn't forwarded by `/{*path}`. If your spec has a root path, add a second route for it.
- CORS preflight requests are answered by Laravel's CORS middleware, before routing.
- Add `tower = { version = "0.5", features = ["util"] }` for `oneshot`.

Porting a Laravel API? [Porting a Laravel API to Rust](laravel.md) covers the spec, validation rules, Laravel-shaped errors (`rt::LaravelRenderer`), forms and uploads, and checking parity.

[`examples/laravel`](../examples/laravel) is a complete Todo app, tested through Laravel's own test client in crabspec's CI. [`examples/paymenter`](../examples/paymenter) ports a real Laravel project: the admin API of the Paymenter billing panel, from the spec Paymenter generates from its code every night.

## Other frameworks

crabspec targets Axum today. The generator's core (the spec model, types and validation) doesn't depend on Axum, so other targets can be added. Open an issue if you need one.
