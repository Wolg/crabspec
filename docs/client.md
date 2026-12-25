# The generated client

`crabspec generate --client` adds a typed async client to the generated code. It is built from the same spec as the server and uses the same types: you send the server's `*Request` structs and get back its `*Response` enums. A Rust service and the Rust code that calls it can't disagree about the API.

```sh
crabspec generate openapi.yaml -o my-api --client            # a whole crate: reqwest is added to its Cargo.toml
crabspec generate openapi.yaml -o src/api --module --client  # a module: add the dependency crabspec prints
```

In module mode, add `reqwest = "0.13"` to your `Cargo.toml`. Pick reqwest's features as you need: its defaults bring TLS (rustls); `default-features = false` is enough for plain HTTP.

Without `--client` nothing changes: the output is byte for byte what it was. Regenerating without the flag removes the `client/` directory again (only files that still carry the generated marker), and `--check` reports it as stale.

## Client only

To call an API without serving it, use `--client-only` instead of `--client`:

```sh
crabspec generate openapi.yaml -o my-api-client --client-only     # a whole crate, without axum
crabspec generate openapi.yaml -o src/api --module --client-only  # a module: add the dependencies crabspec prints
```

The output is `client/`, `models/` and `rt.rs`, with no `server/` and no `axum` dependency: the crate depends on `reqwest`, `http` and `bytes` (plus `serde`, `serde_json`, `serde_path_to_error`, and `regex` or the `--format-types` crates when the spec needs them). In module mode, add `reqwest = "0.13"`, `http = "1"` and `bytes = "1"`.

The differences from `--client`:

- The `*Request` structs and `*Response` enums live in `client/` (each tag's types in its file, all re-exported from `client`), not in `server/`: `use api::client::*;` instead of `use api::server::*;`. They have the same fields, variants and constructors, without `impl IntoResponse`.
- A raw (non-JSON, non-text) response body is `bytes::Bytes`, already read, instead of `axum::body::Body`. Raw request bodies are `Bytes` either way; `text/*` bodies are `String` on both sides.
- `rt` holds only the validation and serde helpers the models use; the server runtime (`Ctx`, `Problem`, `ProblemRenderer`, ...) is left out.
- `AGENTS.md` describes the client. `crabspec scaffold` and `crabspec handlers` write server handlers, so they don't apply.

Switching between `--client-only` and the server (`--client` or neither) regenerates the other layout and removes the files that are no longer generated.

## Calling the API

```rust
use api::client::{Client, ClientError};
use api::server::*;

// Generated from examples/typespec-petstore/openapi.yaml.
let client = Client::new("https://api.example.com/v1");

let request = PetsReadRequest { pet_id: 42, if_none_match: None };
match client.pets().read(request).await? {
    PetsReadResponse::Ok { body, etag } => println!("{body:?} ({etag})"),
    PetsReadResponse::NotFound(error) => println!("no such pet: {}", error.message),
    other => println!("{other:?}"), // 304, 400, 409, 422
}
```

The methods are `async` and need a runtime: reqwest runs on tokio (`#[tokio::main]`).

- **One method per operation**, grouped by tag like the server's traits: `client.<tag>()` returns a `<Tag>Client` whose methods have the trait methods' names (`client.pets().read(..)` for `PetsApi::read`).
- **`Client::new(base_url)`** uses a `reqwest::Client` that follows no redirects and sends no `Referer` (see [Credentials](#credentials)); a `3xx` comes back as `UnexpectedStatus` unless the spec declares it. `Client::with_http(reqwest_client, base_url)` takes your own (timeouts, proxies, TLS settings). The base URL may include a path prefix (`https://host/v1`); the operation's path is appended.
- **`Client` is cheap to clone** when its transport is (`reqwest::Client` is), and every method takes `&self`.

## What is sent

Every parameter is written the way the generated server reads it, so a request the client builds always parses on the server:

| | |
|---|---|
| Path | Percent-encoded into the path template (`a/b` is sent as `a%2Fb`). Arrays are comma-separated. |
| Query | Scalars as `key=value`. Arrays as repeated keys (`explode: true`, the default) or comma-separated (`explode: false`). |
| Query objects | `deepObject` as `filter[status]=paid`, exploded `form` as top-level keys (`status=paid`), `form` with `explode: false` as `filter=status,paid`. `null` properties are left out; array properties repeat the key. |
| Headers | As text; arrays comma-separated. |
| Cookies | One `Cookie` header, `name=value` pairs, values as they are. |
| JSON bodies | `Content-Type: application/json`. Optional bodies are sent only when `Some`. An operation that takes JSON and a form is called with JSON. |
| Forms | For an operation that takes `application/x-www-form-urlencoded` and not JSON: properties as fields, arrays as repeated fields, nested objects with brackets (`owner[name]=Ann`, `visits[0][day]=1`), an empty object as `{}`, `null` as an empty field (which the server reads as `null` where allowed). An empty array sends nothing: the server reads a required array left out as empty. |
| Multipart | For an operation that takes only `multipart/form-data`: a part per property, an `rt::Upload` as a file part (its `filename`, else the property's name, and its `content_type`, else `application/octet-stream`), arrays as repeated parts, objects as `application/json` parts, `null` as an empty part. Build a file with `rt::Upload::new(bytes).with_filename("a.png").with_content_type("image/png")`, or send one from disk with `rt::Upload::from_path("video.mp4")?`: `ReqwestTransport` streams it as the request is sent (with a `Content-Length`), never holding it in memory, and refuses it if its size changed since `from_path`. A transport of your own gets it through `Transport::send_stream`, which by default reads it into memory and calls `send`. |
| XML | For an operation that takes only XML, in the media type the spec names: a root element named after the schema's `xml.name` (or the model), properties as elements or attributes and arrays wrapped or repeated as its `xml` objects say, an explicit `null` as `xsi:nil`. Responses in XML are read the same way (by their `Content-Type`); an operation that answers only in XML sends `Accept` for it. |
| `text/*` bodies | The `String` as UTF-8, with the spec's media type as `Content-Type`. |
| Other bodies | The `Bytes` as they are, with the spec's media type as `Content-Type` (none for a wildcard like `*/*`). |

HEAD responses have no body, so for a `HEAD` operation crabspec leaves a declared response body out of the types (with a warning), on the server and the client alike.

Strings go on the wire as they are; numbers, booleans and integer enums as their JSON text; typed formats (`--format-types`) in their format (`2026-12-05T13:02:00Z`, lowercase UUIDs). Optional parameters are sent only when `Some`. A parameter with a spec `default` is a plain field and is always sent.

The client doesn't validate requests against the schema: the server does, and answers `400`/`422` with the details. It does refuse, with `ClientError::Request`, values the server couldn't read back as sent:

- a path parameter that is exactly `.` or `..` (URLs are normalized, so `/items/..` would reach `/`);
- a cookie value with whitespace, control or non-ASCII characters, `"`, `,`, `;` or `\` (the server doesn't decode cookies, so `x; session=other` would set a second cookie);
- a comma inside an item of a comma-separated array (path, header, cookie, or query with `explode: false`), or inside a key or value of a `form` object with `explode: false`: the server splits on it.

## What comes back

The response is decoded into the operation's `*Response` enum by status: an exact code first (`404`), then a range (`4XX`), then `default`. Range and `default` variants carry the actual `status`. JSON bodies are parsed into the models (typed formats included); raw bodies come back as an `axum::body::Body` (read it with `axum::body::to_bytes`). Response headers are parsed into the variant's fields as the server writes them; a required header that's missing is an error.

Errors are `ClientError`:

- `Transport`: the request couldn't be sent or the response read (connection refused, timeout).
- `Request`: a value couldn't be written (a header value that isn't valid text).
- `UnexpectedStatus { status, headers, body }`: a status the operation doesn't declare, with the raw body. For example a `401` from authentication, or crabspec's own `400`/`422` problem responses when the spec doesn't declare them.
- `Decode { status, message, body }`: a declared status whose body or headers don't match the spec. A declared `422` whose schema differs from crabspec's problem body ends up here too.
- `ResponseTooLarge { status, limit }`: the body is longer than the [size limit](#response-size-limit).

`error.status()` gives the status for the last three. `Display` and `Debug` leave out what may hold secrets: header values (`Set-Cookie`), bodies (only their length is shown) and URLs (a query API key); match on the variant to read the headers and body.

## Credentials

Each security scheme in the spec gets a setter on `Client`, named after its key in `components.securitySchemes` (`bearerAuth` gets `with_bearer_auth`, like the server's `Security::bearer_auth`):

| Scheme | Setter (for a scheme named `x`) | Sent as |
|---|---|---|
| `http` bearer, `oauth2`, `openIdConnect` | `.with_x(token)` | `Authorization: Bearer <token>` |
| `http` basic | `.with_x(username, password)` | `Authorization: Basic <base64>` |
| other `http` schemes | `.with_x(credentials)` | `Authorization: <scheme> <credentials>` |
| `apiKey` in a header, query or cookie | `.with_x(key)` | the named header, query parameter or cookie |

Schemes that can't be sent from a request (`mutualTLS`) get no setter.

**Redirects and `Referer`.** `Client::new` turns both off: on a redirect to another host, reqwest drops `Authorization` and `Cookie` but keeps other headers, so an API key sent in a header would reach that host, and a `Referer` would carry a query API key. With `Client::with_http`, the `reqwest::Client` is yours, and so is that risk; build it with `.redirect(reqwest::redirect::Policy::none())` and `.referer(false)` unless you trust every host the API can redirect to.

For each call the client picks the first of the operation's alternatives (in spec order) whose schemes all have a credential set, and sends those. With none set, the request goes without credentials and the server decides (an operation that allows anonymous access answers it; others answer `401`, which arrives as `UnexpectedStatus` unless the spec declares it).

## Testing without a network

`Client::with_transport(transport, base_url)` sends through any `client::Transport`. An async closure from `http::Request<Bytes>` to `Result<http::Response<Bytes>, ClientError>` is one, so a test can call the generated router in process:

```rust
use axum::body::{Body, Bytes};
use axum::http::{Request, Response};
use tower::ServiceExt; // tower = { version = "0.5", features = ["util"] }, as a dev-dependency

let router = api::server::router(Arc::new(App::default()));
let client = Client::with_transport(
    move |request: Request<Bytes>| {
        let router = router.clone();
        async move {
            let response = router.oneshot(request.map(Body::from)).await.unwrap();
            let (parts, body) = response.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.map_err(ClientError::transport)?;
            Ok(Response::from_parts(parts, body))
        }
    },
    "http://localhost",
);
```

Requests go through the whole server stack (routing, parsing, authentication, validation, your handlers) without a socket. The [tutorial](tutorial.md#5-the-client-tested-in-process) tests a secured API this way, with its `401` and `422` responses declared so they decode into typed variants. crabspec's own tests run every operation shape this way, and once over localhost with reqwest.

## Server-sent events

An operation that answers `text/event-stream` gets a second method, `<operation>_events`, that reads the events as they arrive:

```rust
let mut events = client.default().watch_events(WatchRequest { topic: Some("cats".into()) }).await?;
while let Some(event) = events.next_event().await? {
    println!("{}: {}", event.event, event.data);   // `message` when the server named none
    let update: models::Update = event.json()?;    // the data as JSON
}
```

Each `client::Event` has its `event`, `data` (lines joined with `\n`), the last `id` the server sent, and `retry`. Parsing follows the WHATWG rules browsers use (any line end, `:` comments, a leading space after the colon dropped; an event the server didn't finish with a blank line is dropped). A status other than 2xx is a `ClientError::UnexpectedStatus` with its body, as with the other methods; a 2xx that isn't `text/event-stream` is a `ClientError::Decode`. One event may be at most the [response size limit](#response-size-limit); the stream as a whole has no limit. The method doesn't reconnect: on an error, call it again (with a `Last-Event-ID` header if your server supports it).

When the spec types the events' data (OpenAPI 3.2's `itemSchema`, its `data` property with `contentMediaType: application/json` and a `contentSchema`), the method returns `client::TypedEvents<T>` instead: each `next_event()` gives a `TypedEvent<T>` whose `data` is already parsed, and data that isn't a `T` is a `ClientError::Decode` for that event while the stream reads on (`into_inner()` gives the raw events back):

```yaml
text/event-stream:
  itemSchema:
    type: object
    properties:
      data: {type: string, contentMediaType: application/json, contentSchema: {$ref: '#/components/schemas/Tick'}}
```

```rust
let mut ticks = client.default().ticks_events(TicksRequest {}).await?;
while let Some(tick) = ticks.next_event().await? {
    println!("{} #{}", tick.event, tick.data.count);   // `tick.data` is a `models::Tick`
}
```

The server's response variant says the same in its doc: build the body with `rt::sse` and send `rt::SseEvent::json(&tick)?`.

`ReqwestTransport` streams the body. A transport of your own streams too if it implements `Transport::open` (return a `client::ByteStream::chunks(source)` over a `client::ChunkSource`); otherwise `open` reads the whole response with `send` and hands it over at once, which is fine for tests that call the router in process, as long as the stream ends.

## Response size limit

A response body, error bodies included, may have at most 32 MiB (`client::DEFAULT_MAX_RESPONSE_SIZE`); a longer one fails the call with `ClientError::ResponseTooLarge { status, limit }`. Change it with `.with_max_response_size(bytes)`:

```rust
let client = Client::new("https://api.example.com").with_max_response_size(256 * 1024 * 1024);
```

The default transport fails as soon as a `Content-Length` over the limit arrives, and otherwise counts the body as it is read, stopping once the limit is passed, so a server that streams without end can't exhaust memory. The `Client` passes the limit to its transport as a `client::ResponseLimit` request extension and checks the body any transport returns against it.

## Not supported yet

- **Streaming**: request bodies other than files from disk (`Upload::from_path`), and response bodies other than server-sent events, are held whole (responses up to the [size limit](#response-size-limit)).
- **Request validation** on the client side (the server checks; `rt::Validate::validate(&value)` checks a model by hand).
- **Retries, middleware and per-call options**: configure them on the `reqwest::Client`, or write a `Transport` that wraps another. [Recipes](recipes.md#client-retries-and-middleware) has a tested one over `reqwest-middleware` and `reqwest-retry` that keeps the size limit and retries only replay-safe methods.
