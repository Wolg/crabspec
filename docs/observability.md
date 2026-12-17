# Observability

Logs, traces and metrics need to know which route and which operation served a request. crabspec gives you both: axum's `MatchedPath` and `rt::OperationInfo`.

## Routes keep the spec's names

The router registers the spec's paths with the spec's parameter names, so `MatchedPath`, tower-http's `TraceLayer` and OpenTelemetry's `http.route` show `/pets/{petId}`, not the URL a client sent (`/pets/42`), which would give every pet its own metric series.

axum can't register two routes that name the same position differently under the same prefix (`/things/{id}` and `/things/{digest}`). Only there does crabspec name the position after its index, in every route through it: `/things/{p1}`. Other positions and routes keep their names. A parameter with text around it is routed as the whole segment: `/calls/{Sid}.json` is the route `/calls/{Sid}`. `OperationInfo::template` always has the path exactly as the spec writes it.

## `rt::OperationInfo`

Every generated handler inserts the operation into the request's extensions before authentication runs, and into the response's extensions, whatever the response is (your handler's, a `400` for a bad parameter, a `401`):

```rust
pub struct OperationInfo {
    pub id: &'static str,          // "getPet": the spec's operationId
    pub method: &'static str,      // "GET"
    pub template: &'static str,    // "/pets/{petId}": the path as the spec writes it
    pub route: &'static str,       // the route axum matched (usually the same)
    pub tag: Option<&'static str>, // the operation's first tag
    pub api: &'static str,         // "PetsApi": the trait it belongs to
}
```

It is `Copy`. The generated `Operation` enum is inserted next to it, for code that wants to `match` on operations, and `Operation::info()` gives any operation's `OperationInfo`. `Operation` exists for every spec, with or without security.

## Where you can read it

Middleware wraps the handler. In axum 0.8, `Router::layer` and `Router::route_layer` both wrap each route after routing (so `MatchedPath` is set), and both run before the handler. So:

- **After `next.run(request)`, read the response's extensions.** This works in any layer, `from_fn` or `map_response` middleware, and `TraceLayer`'s `on_response`.
- **Before the handler, look the operation up**: `Operation::from_route(request.method(), matched_path)`. The request's extensions don't have `OperationInfo` yet; the handler adds it.
- **In your handler**, `ctx.parts.extensions` has both. `Security` methods get the `Operation` as an argument.

Requests that match no route (a `404`) or no method of a route (a `405`) never reach a generated handler, so they carry no `OperationInfo`. `Router::layer` still sees them; `route_layer` doesn't see the `404`s.

With `Router::nest("/v1", router)`, `MatchedPath` includes the prefix (`/v1/pets/{petId}`). Strip it before calling `Operation::from_route`; `OperationInfo` is unaffected.

## Tracing with `TraceLayer`

Create the span from `MatchedPath` and record the operation when the response comes back:

```rust
use axum::extract::{MatchedPath, Request};
use axum::response::Response;
use tower_http::trace::TraceLayer;

let app = handlers::router(app).layer(
    TraceLayer::new_for_http()
        .make_span_with(|request: &Request| {
            let route = request.extensions().get::<MatchedPath>().map(MatchedPath::as_str);
            tracing::info_span!(
                "request",
                http.request.method = %request.method(),
                http.route = route,
                operation = tracing::field::Empty,
            )
        })
        .on_response(|response: &Response, latency: std::time::Duration, span: &tracing::Span| {
            if let Some(operation) = response.extensions().get::<rt::OperationInfo>() {
                span.record("operation", operation.id);
            }
            tracing::info!(status = response.status().as_u16(), ?latency, "response");
        }),
);
```

If the span needs the operation from the start, look it up in `make_span_with`: `route.and_then(|route| Operation::from_route(request.method(), route))`. A tested version, with OpenTelemetry export behind a cargo feature, is in [Recipes](recipes.md#tracing-requests-with-the-operation-id).

## Metrics in middleware

Label metrics with the operation id or the spec's template, never the raw URI:

```rust
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::Response;

async fn record_metrics(request: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    if let Some(operation) = response.extensions().get::<rt::OperationInfo>() {
        // With the `metrics` crate, for example:
        // metrics::histogram!("http.server.request.duration",
        //     "operation" => operation.id, "http.route" => operation.template,
        //     "status" => response.status().as_str().to_owned())
        //     .record(started.elapsed());
        tracing::info!(
            operation = operation.id,
            route = operation.template,
            status = response.status().as_u16(),
            elapsed = ?started.elapsed(),
        );
    }
    response
}

let app = handlers::router(app).layer(middleware::from_fn(record_metrics));
```
