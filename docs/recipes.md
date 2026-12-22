# Recipes

Short, working answers to common needs around a crabspec project. The Rust recipes are code in [`examples/secured`](../examples/secured), compiled and tested in CI; this page shows the essential parts and links to the rest. The external tools are pinned to the versions these commands were checked with.

- [Serve the spec and an API reference](#serve-the-spec-and-an-api-reference)
- [Tracing requests with the operation id](#tracing-requests-with-the-operation-id)
- [Client retries and middleware](#client-retries-and-middleware)
- [A mock server from the spec (Prism)](#a-mock-server-from-the-spec-prism)
- [Swagger 2.0 specs](#swagger-20-specs)
- [Specs split across files](#specs-split-across-files)
- [Fuzz the running server with Schemathesis](#fuzz-the-running-server-with-schemathesis)

## Serve the spec and an API reference

[`src/docs.rs`](../examples/secured/src/docs.rs) adds `GET /openapi.yaml` and `GET /docs` (a [Scalar](https://github.com/scalar/scalar) API reference) to the router. The spec is compiled in, so it is always the file the code was generated from:

```rust
pub const SPEC: &str = include_str!("../openapi.yaml");

pub fn routes() -> Router {
    Router::new().route("/openapi.yaml", get(spec)).route("/docs", get(reference))
}

async fn spec() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/yaml")], SPEC)
}
```

The page loads one pinned Scalar build, with a Subresource Integrity hash so the browser rejects anything else:

```html
<div id="app"></div>
<script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference@1.88.2/dist/browser/standalone.js"
        integrity="sha384-vKVX4PnhFVREy/cOisjGw8WYNsEQEIeg9rgRioa/oWYHDcL2dwfuvOcr5KPzWbnN" crossorigin="anonymous"></script>
<script>Scalar.createApiReference('#app', { url: '/openapi.yaml' })</script>
```

Merge the routes into the app: `app().merge(docs::routes())`. They are outside the spec, so they need no credentials; mount them behind your own auth if the spec isn't public.

- **Offline and air-gapped deployments**: the browser fetches the script from `cdn.jsdelivr.net`. Vendor `standalone.js` and serve it from the router instead.
- **Content-Security-Policy**: allow `https://cdn.jsdelivr.net` in `script-src`, plus the inline `<script>` (a hash or nonce), or move that line into a file you serve. Scalar's "try it" requests go from the browser to your API, so `connect-src` must allow it.
- **Upgrading**: change the version and the hash together: `curl -sL <script url> | openssl dgst -sha384 -binary | openssl base64 -A`.
- **Under `Router::nest`**: make the `url` relative to the prefix.

Tested in [`tests/recipes.rs`](../examples/secured/tests/recipes.rs).

## Tracing requests with the operation id

[`src/observability.rs`](../examples/secured/src/observability.rs) gives every request a span with a fixed name, `request`, and the spec's operation as a field. The span is created before the handler runs, and the handler is what inserts `rt::OperationInfo`, so the operation is looked up from the route ([Observability](observability.md#where-you-can-read-it)):

```rust
#[derive(Debug, Clone, Copy, Default)]
pub struct OperationSpan;

impl<B> tower_http::trace::MakeSpan<B> for OperationSpan {
    fn make_span(&mut self, request: &Request<B>) -> Span {
        let route = request.extensions().get::<MatchedPath>().map(MatchedPath::as_str);
        let operation = route.and_then(|route| Operation::from_route(request.method(), route)).map(|op| op.info().id);
        tracing::info_span!("request", http.request.method = %request.method(), http.route = route, operation = operation)
    }
}

pub fn trace_layer() -> OperationTraceLayer {
    TraceLayer::new_for_http().make_span_with(OperationSpan).on_response(DefaultOnResponse::new().level(Level::INFO))
}

let app = app().layer(trace_layer());
```

`http.route` is the spec's template (`/profile`), never the URI, and neither the URI nor headers are recorded: they can carry credentials (a query API key, `Authorization`). [`tests/tracing.rs`](../examples/secured/tests/tracing.rs) checks both.

**OpenTelemetry.** `TraceLayer` only creates `tracing` spans; nothing leaves the process until a subscriber exports them. With the example's `otel` feature, `observability::otel::init` installs `tracing-opentelemetry` and an OTLP/HTTP exporter (endpoint from `OTEL_EXPORTER_OTLP_ENDPOINT`, default `http://localhost:4318`):

```toml
[features]
otel = ["dep:opentelemetry", "dep:opentelemetry_sdk", "dep:opentelemetry-otlp", "dep:tracing-opentelemetry"]

[dependencies]
opentelemetry = { version = "0.33", optional = true }
opentelemetry_sdk = { version = "0.33", optional = true }
opentelemetry-otlp = { version = "0.33", default-features = false, features = ["trace", "http-proto", "reqwest-blocking-client"], optional = true }
tracing-opentelemetry = { version = "0.34", optional = true }
```

```rust
let exporter = SpanExporter::builder().with_http().build()?;
let provider = SdkTracerProvider::builder()
    .with_batch_exporter(exporter)
    .with_resource(Resource::builder().with_service_name(service_name).build())
    .build();
tracing_subscriber::registry()
    .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
    .with(fmt::layer())
    .with(tracing_opentelemetry::layer().with_tracer(provider.tracer(service_name)))
    .try_init()?;
```

The batch exporter runs on its own thread, which is why it uses reqwest's blocking client. Call `provider.shutdown()` before exiting ([`src/main.rs`](../examples/secured/src/main.rs) does). Try it with `cargo run -p secured --features otel` and a collector or Jaeger on port 4318. CI builds and lints the feature.

## Client retries and middleware

The generated client sends through a `Transport`. [`src/transport.rs`](../examples/secured/src/transport.rs) implements one over [`reqwest-middleware`](https://crates.io/crates/reqwest-middleware) 0.5 with [`reqwest-retry`](https://crates.io/crates/reqwest-retry) 0.9 (both use reqwest 0.13, like the generated client), and [`reqwest-tracing`](https://crates.io/crates/reqwest-tracing) 0.6:

```rust
let client = Client::with_transport(MiddlewareTransport::new(3, Duration::from_millis(100), Duration::from_secs(2)), "https://api.example.com")
    .with_bearer_auth(token);
```

What a transport of your own must keep, and this one does:

- **The response size limit.** The `Client` passes its limit (`with_max_response_size`) as a `ResponseLimit` request extension; read the body against it and stop once it is passed, as the default transport does. The `Client` checks the returned body too, but only after it has been read into memory.
- **Retry only what is safe to replay.** `reqwest-retry` retries any method. The transport keeps two middleware stacks and sends `GET`, `HEAD`, `OPTIONS`, `PUT` and `DELETE` through the retrying one; a `POST` or `PATCH` that timed out may have been applied, so it goes once. If your API takes idempotency keys, a `POST` carrying one can be retried too.
- **No credentials in logs, spans or errors.** Redirects are off and no `Referer` is sent (as with `Client::new`). A reqwest error's text includes the full URL, query API key included, so:
  - errors are rebuilt with `reqwest::Error::without_url`, also the ones a middleware wrapped: `reqwest-retry` returns `Error::Middleware(RetryError)` with the reqwest error inside, which a plain `without_url()` on `Error::Reqwest` misses. Other middleware errors become a fixed message;
  - client spans use a span backend of its own, `SafeSpanBackend`. `reqwest-tracing`'s `DefaultSpanBackend` leaves the URL out but records a failure's `error.message` and `error.cause_chain` (the error's `Display` and `Debug`), and `SpanBackendWithUrl` records the URL itself. `SafeSpanBackend` records the method, host, path, status and a coarse `error.type` (`connect`, `timeout`, ...).

```rust
impl Transport for MiddlewareTransport {
    async fn send(&self, request: http::Request<Bytes>) -> Result<http::Response<Bytes>, ClientError> {
        let limit = request.extensions().get::<ResponseLimit>().map_or(DEFAULT_MAX_RESPONSE_SIZE, |l| l.0);
        let client = if replay_safe(request.method()) { &self.retrying } else { &self.once };
        let request = reqwest::Request::try_from(request).map_err(|e| ClientError::transport(e.without_url()))?;
        let mut response = client.execute(request).await.map_err(transport_error)?;
        // ... read the body chunk by chunk, failing with ResponseTooLarge past `limit`
    }
}
```

[`tests/recipes.rs`](../examples/secured/tests/recipes.rs) checks that a `GET` is retried until it succeeds or the retries run out, that a `PATCH` is sent once, that the limit applies with and without `Content-Length`, and that a failed request with a query API key leaves the key out of the error's `Display`, `Debug` and `source()` chain; [`tests/client_tracing.rs`](../examples/secured/tests/client_tracing.rs), that it is in no span field.

## A mock server from the spec (Prism)

To build a frontend or a client before the server exists, [Prism](https://github.com/stoplightio/prism) answers from the spec's schemas and examples:

```sh
npx @stoplight/prism-cli@5.16.0 mock examples/secured/openapi.yaml --port 4010
curl -H 'Authorization: Bearer any' http://127.0.0.1:4010/profile
```

Prism checks requests against the spec (a missing credential is a `401`, an empty `nickname` a `422`) and answers with the declared response, so declaring your error responses (see the [tutorial](tutorial.md#1-the-spec)) makes the mock's errors look like the real server's. It doesn't keep state: a `PATCH` isn't seen by the next `GET`.

## Swagger 2.0 specs

crabspec reads Swagger 2.0 documents directly, converting them to OpenAPI 3.0 as it reads them:

```sh
crabspec generate swagger.yaml -o src/api --module
```

- `definitions`, shared `parameters` and `responses`, and `securityDefinitions` become components (`basic` is `http` basic; `oauth2` flows are renamed: `application` is `clientCredentials`, `accessCode` `authorizationCode`).
- A `body` parameter becomes the request body, in each `consumes` media type; `formData` parameters become a form body, or a multipart one when one of them is a `file` (which is an `rt::Upload`) or `consumes` says `multipart/form-data`.
- Responses get their `schema` in each `produces` media type; headers and parameters get a `schema`; `collectionFormat` becomes `style`/`explode` (`multi` is repeated keys, `csv` comma-separated).
- `x-nullable: true` is `nullable`, a string `discriminator` the property it names.
- `host` and `basePath` become a server URL. Routes are the paths without `basePath`: nest the router under it (`Router::new().nest("/v2", router)`) to keep the URLs.

Diagnostics point into the converted document (`/components/schemas/Pet`, not `/definitions/Pet`). For anything the conversion doesn't cover, convert with [swagger2openapi](https://github.com/Mermade/oas-kit) first (`npx swagger2openapi@7.0.8 swagger.yaml --yaml --outfile openapi.yaml`) and review the result.

## Specs split across files

crabspec follows `$ref`s to other local files (YAML or JSON), relative to the file that contains them, so nothing needs bundling:

```sh
crabspec generate openapi.yaml -o src/api --module --check
```

Every command prints the other files it read, which can be outside the spec's directory. The result is the same as for the spec bundled into one file: schemas, parameters, responses, request bodies and headers from other files become components named after the last segment of their pointer (`common.yaml#/components/schemas/Pet` is `Pet`), or after the file for a whole-file `$ref` (`$ref: pet.yaml` is `pet`, type `Pet`); a name already taken gets a number (`Pet2`), but keeps its original name as its implicit discriminator value. A component of the root spec that is only a `$ref` to another file (`Pet: {$ref: pet.yaml}`) gets that file's schema under its own name. Bare discriminator mapping values (`cat: Cat`) in another file name that file's `components/schemas`. Path items are inlined where they are referenced. A missing file or pointer is a [`dangling-ref`](cli.md#diagnostics), with the file named.

crabspec never fetches anything over the network: a remote `$ref` (`https://...`) is reported as [`external-ref`](cli.md#diagnostics) and becomes untyped JSON. For those, bundle the spec first, with [Redocly CLI](https://redocly.com/docs/cli/):

```sh
npx @redocly/cli@2.95.1 bundle openapi.yaml -o openapi.bundled.yaml
crabspec generate openapi.bundled.yaml -o src/api --module --check
```

Run both in CI (or commit the bundle) so a change to any of the files is caught.

## Fuzz the running server with Schemathesis

[Schemathesis](https://schemathesis.readthedocs.io/) generates requests from the spec, valid and invalid, and checks every response against it: undeclared statuses, bodies that don't match their schema, `5xx`s, invalid input that is accepted. It catches the gap the [tutorial](tutorial.md) closes by hand, e.g. an operation that answers `401` without declaring it.

CI runs it against the secured example (the `schemathesis` job in `.github/workflows/ci.yml`). Locally:

```sh
python3 -m venv .venv-st && .venv-st/bin/pip install schemathesis==4.36.3
cargo build -p secured
PORT=3917 target/debug/secured &
.venv-st/bin/st run http://127.0.0.1:3917/openapi.yaml --url http://127.0.0.1:3917 \
  -H "Authorization: Bearer alice-token" \
  --include-operation-id health --include-operation-id me --include-operation-id feed \
  --include-operation-id getProfile --include-operation-id updateProfile \
  --checks all --max-examples 50 --generation-deterministic --workers 1
kill %1
```

- Only the operations the example implements are included; the others answer `501` on purpose.
- `-H` sends a valid credential with every request; the `ignored_auth` check still tries without it.
- `--generation-deterministic` and `--max-examples` keep the run short and reproducible, so it can gate a pull request. Drop them and use `--max-time` for a longer, exploratory run.
