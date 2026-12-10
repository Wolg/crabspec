# Implementing the API

crabspec generates one trait per tag. You implement it on your own type; crabspec's router calls your methods with typed, validated requests and turns what you return into HTTP responses.

## Traits

Operations are grouped by their first tag: tag `Todos` becomes `trait TodosApi` in `api/server/todos.rs`. Untagged operations from a TypeSpec interface are grouped by the interface; anything else goes to `DefaultApi`. TypeSpec's `Interface_operation` ids become methods named after the operation, so `Todos_list` is `TodosApi::list`.

```rust
impl TodosApi for App {
    type Error = rt::Error;

    async fn list(&self, ctx: Ctx, request: ListRequest) -> Result<ListResponse, Self::Error> {
        // ...
    }
}
```

Write methods as plain `async fn`. Every method is required: when the spec gains an operation, `cargo build` reports the missing method instead of the server silently answering for it. `crabspec scaffold` writes the impl with a stub for every method that answers `501 Not Implemented`, so you can still implement one operation at a time.

## The context

Every method gets `ctx: rt::Ctx<A>` before its request:

- `ctx.auth` is the caller: your `Security::Principal` for operations that require authentication, `Option<Principal>` where the spec also allows anonymous access, and `()` (written `Ctx`) without security. See [Security](security.md).
- `ctx.parts` is the rest of the HTTP request: method, URI, all headers (including ones the spec doesn't declare) and extensions, such as a request id or a tracing span a tower layer added, and the operation being served (`rt::OperationInfo` and `Operation`, see [Observability](#observability)).

The request struct is only the spec's input, so it doesn't change when an operation gains or loses security, and tests can build it directly.

`ctx.add_response_header(name, value)` adds a header the spec doesn't declare, such as `Set-Cookie` or `Cache-Control`, to whatever the method returns, success or error.

To call a method directly in a unit test, build a context with `Ctx::from_auth(user)` (an empty `GET /` request) or `Ctx::new(user, parts)`:

```rust
let response = app.read(Ctx::from_auth(()), ReadRequest { id: 1 }).await?;
```

Calling a method directly skips the generated parsing and validation; to test those too, send requests through the router with `tower::ServiceExt::oneshot`.

## Requests

Each operation gets a request struct, `<Operation>Request`, with one field per parameter (snake_case) and `body` for the request body:

```rust
pub struct ListRequest {
    pub limit: i64,          // `default: 20` in the spec, so never missing
    pub done: Option<bool>,  // optional, no default
}

pub struct CreateRequest {
    pub body: models::NewTodo,
}
```

- Path, query, header and cookie parameters are parsed into their types. Required parameters and parameters with a `default` are plain values; other optional parameters are `Option`.
- Query arrays follow the parameter's `explode`: repeated keys (`?ids=1&ids=2`) with `explode: true`, the default when `style` is omitted or is `form`, or comma-separated values (`?ids=1,2`) with `explode: false`.
- A JSON body is parsed into the schema's type, and an optional JSON body is `Option`. Non-JSON bodies arrive as `Bytes`, without checks on presence or `Content-Type`.

By the time your method runs, everything in the request has passed the spec's checks. See [Validation](validation.md) for what is checked.

## Responses

Each operation gets a response enum, `<Operation>Response`, with one variant per status in the spec, named after the status. Build responses with its constructors:

```rust
Ok(ReadResponse::ok(todo))
Ok(ReadResponse::not_found(NotFound { message: "no such todo".into() }))
Ok(CreateResponse::created(todo).with_location(format!("/todos/{id}")))
Ok(DeleteResponse::no_content())
```

There is one constructor per variant: the status first for ranges and `default`, then the body, then required headers. Optional headers are set with `with_<header>(..)`, named after the header and applied to every response that declares it. When responses declare one header with different types, each gets its own setter, `with_<header>_for_<response>`. Code written with constructors keeps compiling when the spec adds an optional header to a response, which changes the variant's shape. The enums behind them:

```rust
pub enum CreateResponse {
    Created { body: models::Todo, location: Option<String> },  // 201 with a Location header
}

pub enum ReadResponse {
    Ok(models::Todo),               // 200
    NotFound(models::NotFound),     // 404
}

pub enum DeleteResponse {
    NoContent,                      // 204, no body
    NotFound(models::NotFound),
}
```

- A response with a JSON body carries it; a response without one is a unit variant.
- Response headers in the spec become fields next to `body`; optional headers are `Option`.
- `default` becomes `Other { status, body }`, and ranges like `4XX` become `ClientError { status, ... }`: you pick the status. A status outside the range is sent as `500` instead.
- Non-JSON responses (files, server-sent events) carry a raw `axum::body::Body`.

Because the enum only has the statuses the spec defines, a successful return can't use an undocumented status: it doesn't compile. (The error path below can return any status.)

## Errors

`type Error` is for failures the spec doesn't describe, such as a database outage. Return `Err(...)` and the router turns it into a response.

`rt::Error` works out of the box:

- `?` converts any error implementing `std::error::Error + Send + Sync + 'static` into it. The response is `500` with `{"title": "internal server error"}`; the error's details are never sent.
- `rt::NotImplemented("…").into()` produces `501`, as scaffolded stubs do.
- `rt::Error::new(status, title)` builds any other status.

The details of a `500` never reach the client, but they aren't lost: the response carries the error as an `rt::ErrorSource` extension. Log it in a layer:

```rust
let app = handlers::router(app).layer(axum::middleware::map_response(|response: Response| async move {
    if let Some(rt::ErrorSource(error)) = response.extensions().get::<rt::ErrorSource>() {
        tracing::error!(%error, "request failed");
    }
    response
}));
```

You can use your own type instead. It needs `IntoResponse + Send`.

Errors the spec does describe (a `404` with a body, a `409`) are response variants, not errors: return `Ok(ReadResponse::not_found(...))`.

## State and the router

Your service type holds what handlers need: database pools, clients, configuration. The scaffold's `App` is an empty struct for you to fill:

```rust
pub struct App {
    db: sqlx::PgPool,
}
```

`api::server::router(Arc::new(app))` returns an `axum::Router` with every operation routed; the scaffold wraps it as `handlers::router(app)`. It is a plain Axum router, so tower layers (tracing, CORS, compression, timeouts) attach as usual:

```rust
let app = handlers::router(App::new(pool)).layer(tower_http::trace::TraceLayer::new_for_http());
```

Routes are the spec's paths (`/todos`). Mount them under a prefix with `axum::Router::new().nest("/v1", router)`.

Routes keep the spec's parameter names (`/pets/{petId}`), so `MatchedPath` and tracing show the spec's route. Some paths real specs use can't be registered with axum as written, so crabspec adjusts the route (not your types): operations that name the same path position differently (`/things/{id}` and `/things/{digest}`) share one route, with that position named after its index (`/things/{p1}`); a parameter with text around it (`/calls/{sid}.json`) is routed as a whole segment and the `.json` is checked and stripped; `#fragments` are dropped. An operation that still can't be routed (two parameters in one segment, or the same route and method twice) is skipped with a warning, so the router never panics at startup.

## Observability

Every request a generated handler serves carries an `rt::OperationInfo` (the operation id, method, the spec's path template, tag and trait) in its request and response extensions, next to the generated `Operation` enum. Middleware runs before the handler, so it reads them from the response:

```rust
let app = handlers::router(app).layer(axum::middleware::map_response(|response: Response| async move {
    if let Some(operation) = response.extensions().get::<rt::OperationInfo>() {
        tracing::info!(operation = operation.id, route = operation.template, status = response.status().as_u16());
    }
    response
}));
```

To know the operation before the handler runs, look it up with `Operation::from_route(method, matched_path)`. See [Observability](observability.md) for `TraceLayer` and metrics.
