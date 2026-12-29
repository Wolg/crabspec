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
- Query objects (a parameter whose schema is an object or a map) are read from several keys, as the parameter's `style` says, into the schema's struct or a `HashMap<String, T>` for `additionalProperties`. See [Object query parameters](#object-query-parameters).
- A JSON body is parsed into the schema's type, and an optional JSON body is `Option`. Bodies the spec also (or only) lists as `application/x-www-form-urlencoded` or `multipart/form-data`, with the same schema, are parsed into that type too, whichever `Content-Type` the client sends, and checked the same way. See [Forms and file uploads](#forms-and-file-uploads). A `text/*` body (`text/plain`, `text/csv`; not XML or an event stream) is a `String` (`Option<String>` when optional): another `Content-Type` is a `415`, bytes that aren't UTF-8 a `400`, and a string schema's `minLength`, `maxLength`, `pattern`, format and `enum` are checked (`422`). Other bodies arrive as `Bytes`, without checks on presence or `Content-Type`; see [Raw bodies](#raw-bodies-uploads-without-a-form) to keep a large one out of memory.

By the time your method runs, everything in the request has passed the spec's checks. See [Validation](validation.md) for what is checked.

### Forms and file uploads

A form or multipart body is read into the same struct as JSON. Text becomes what the schema says: `age=3` an integer, `vaccinated=true` (or `1`) a boolean, an empty value `null` for a nullable property. Text that isn't the type stays text, so the property is reported with `422` like a JSON body of the wrong type.

- **Arrays**: repeated keys (`tags=a&tags=b`), PHP's `tags[]=a&tags[]=b`, or indexes (`visits[0][day]=1`). A scalar property sent twice is rejected rather than picking one.
- **Objects**: brackets, as PHP and Laravel write them (`owner[name]=Ann`), nested up to 32 levels. In multipart, an object or array may also be one `application/json` part (the OpenAPI default for them).
- **Files**: a property typed `format: binary` (or, in OpenAPI 3.1, `contentMediaType` without `contentEncoding`, other than JSON or `text/*`) is an `rt::Upload` with the part's `bytes`, and its `filename` and `content_type` when the client sent them. Arrays of them take repeated file parts. A file field sent as a plain text part (`curl -F file=hello`) is a file without a filename. A binary property with `minLength`, `maxLength` or a `pattern` stays a checked `String`: those rules are about text.

```rust
async fn upload(&self, _: Ctx, request: UploadRequest) -> Result<UploadResponse, Self::Error> {
    let file: rt::Upload = request.body.file;
    let name = file.filename.as_deref().unwrap_or("upload");
    store(name, &file.bytes).await?;
    // ...
}
```

#### Large uploads: saving files to disk

Mark an operation (or its request body) `x-crabspec-upload: disk` (in TypeSpec, `@extension("x-crabspec-upload", "disk")`) and its multipart body is read as it arrives, after authentication: each file part is written to a temporary file in `std::env::temp_dir()` (on Unix, readable only by the server's user) instead of to memory. The other fields stay in memory, at most 2 MiB of them (`413` beyond), as does a body of another type the operation accepts (JSON, a form). Then the body is checked as usual, and the handler runs only if it passes.

The handler's types don't change: a file sent as its own multipart part (a property, or an array's item, typed as a file) arrives as an `rt::Upload` with `file` set (an `rt::UploadFile`, with its `path()` and `len()`) and empty `bytes`; an empty file has neither, and so does a file sent inside a JSON part or a JSON body, which arrives in `bytes` as usual. Handlers that use `len()`, `into_bytes()` or `persist()` work with both. Use `len()` for the size either way, `into_bytes().await` to read it, or `persist(path).await` to move it where it belongs: a rename on the same file system, else a copy to a new file beside `path` that is then renamed over it, so `path` is never half written (and a symbolic link there is replaced, not followed). The temporary file is deleted when the last `Upload` holding it is dropped: when the handler returns, unless it kept the file or persisted it.

```rust
async fn import(&self, _: Ctx, request: ImportRequest) -> Result<ImportResponse, Self::Error> {
    let file = request.body.file;
    let size = file.len();
    file.persist(format!("/var/data/{}", uuid())).await?;
    // ...
}
```

axum's `DefaultBodyLimit` still bounds the whole body (2 MB by default): raise it for the router, or for the route, to the largest upload you accept, e.g. `router(service).layer(DefaultBodyLimit::max(1 << 30))`. The crate gets `tokio` (`fs`, `io-util`, `rt`), `http-body` and `http-body-util`, which axum already uses. An `Upload` saved to disk can't be written as JSON text until it is read into memory (`into_bytes`); the generated client sends it as a file, streamed from disk. Equal files still compare equal (`uniqueItems`): by what they hold (not their names), by size and a 64-bit hash of their data, keyed per process so a client can't make two files collide. Keys that mix an array's indexes with names (`files[0]` beside `files[x]`) are a `400` here, where a body in memory reaches validation (`422`). One limit in both modes: in an array of objects with `uniqueItems`, a file sent as a part and the same data sent as text in a JSON part don't count as duplicates.

#### Streaming the parts to the handler

To pass a file straight on (to object storage, say) without a temporary file, mark the operation `x-crabspec-upload: stream`. The handler then takes `<Op>Parts`: the parameters, and `body: rt::MultipartStream`, read part by part as it arrives, after authentication and within axum's `DefaultBodyLimit`:

```rust
async fn import(&self, _: Ctx, mut request: ImportParts) -> Result<ImportResponse, Self::Error> {
    while let Some(mut part) = request.body.next_part().await? {
        match part.name.as_str() {
            "title" => title = Some(part.text(1024).await?),   // at most 1024 bytes
            "file" => while let Some(chunk) = part.chunk().await? {
                bucket.write(&chunk).await?;
            },
            _ => {}   // skipped: the next `next_part` reads past it
        }
    }
    // ...
}
```

Each part has its `name`, `filename` and `content_type`; `chunk()` gives its data as it arrives, `bytes(limit)` and `text(limit)` all of it. crabspec checks the `Content-Type` (`415` otherwise) and the framing; a framing error is a `400` (`?` keeps the status), and the parts' contents aren't checked against the schema: they're the handler's. The generated client sends such an operation's body as any multipart body, typed.

#### Raw bodies: uploads without a form

A body of another media type (`application/octet-stream`, `image/png`, `application/zip`) arrives as `Bytes`, read whole into memory, and `crabspec generate` reports it (`raw-request-body`), since nothing about it is checked. When raw bytes are what you mean, say so on the request body (or the operation), and the diagnostic goes away, `--strict` included:

- `x-crabspec-raw: true`: still `Bytes`, in memory.
- `x-crabspec-upload: disk`: the handler takes `<Op>Parts` with `body: rt::Upload`, the body written to a temporary file as it arrives (`file` set, `bytes` empty; for an empty body, neither), and `content_type` the request's. `len()`, `into_bytes()` and `persist(path)` work as for a multipart file above.
- `x-crabspec-upload: stream`: the handler takes `<Op>Parts` with `body: rt::RawStream`: `chunk()` gives the body as it arrives, `bytes(limit)` all of it, and `content_type` is the request's.

```yaml
/decks/import:
  post:
    requestBody:
      required: true
      x-crabspec-upload: disk
      content:
        application/octet-stream:
          schema: {type: string, format: binary}
```

```rust
async fn import_deck(&self, _: Ctx, request: ImportDeckParts) -> Result<ImportDeckResponse, Self::Error> {
    let file: rt::Upload = request.body;   // on disk, not in memory
    let size = file.len();
    file.persist(format!("/var/data/{}.apkg", uuid())).await?;
    // ...
}
```

Both are read after authentication and within axum's `DefaultBodyLimit` (2 MB unless you raise it: `router(service).layer(DefaultBodyLimit::max(256 << 20))`). The generated client still sends the body as `Bytes`. In TypeSpec, `@extension("x-crabspec-upload", "disk")` on the operation.

**XML** bodies (`application/xml`, `text/xml`, `+xml`) are read into the same types too: child elements and attributes are properties, named as the spec's `xml` objects say (`xml: {name: petName}`, `xml: {attribute: true}`; the root element's name and namespaces don't matter when reading, and `prefix`/`namespace` are written), arrays are repeated elements or, with `xml: {wrapped: true}`, the children of one wrapping element (both are accepted), text is read as the schema's types, and `xsi:nil="true"` is `null`.

Responses whose spec lists XML are written in XML the same way, root element named after the schema's `xml.name` (or the model): always when XML is all the spec lists, and when the request's `Accept` prefers XML when it lists JSON too. They are checked like JSON responses under `rt::ValidateResponses`. A document with a `<!DOCTYPE` is refused, so external entities and entity expansion can't be used against the server.

The body is read whole, up to axum's `DefaultBodyLimit` (2 MB unless you raise it), as JSON bodies are, unless the operation saves its files to disk (below). A body that isn't valid form data or multipart (bad percent-encoding, no `boundary`, a part without a name, a key used for a value and for nested values) is a `400`; a `Content-Type` the operation doesn't take is a `415` that lists those it does.

Browsers send forms cross-site without asking (no CORS preflight). An operation that accepts a form or multipart body and authenticates by cookie needs CSRF protection, as any form handler does. A JSON body can't be sent cross-site without a preflight, because crabspec requires its `Content-Type`; a request without a body (a `GET`, a `DELETE`, or an optional body left out) can, as always, so cookie-authenticated operations that change state without a body need protection too.

### Object query parameters

```yaml
- name: filter
  in: query
  style: deepObject
  explode: true
  schema:
    type: object
    properties:
      status: { type: string, enum: [paid, open] }
      user_id: { type: integer }
```

`?filter[status]=paid&filter[user_id]=3` arrives as `filter: Option<models::ListOrdersFilter>` with `status: Some(Paid)` and `user_id: Some(3)`. A schema with only `additionalProperties` (the `filter[...]` of query builders that accept any column) arrives as a `HashMap<String, T>`.

| `style` | Query | Notes |
|---|---|---|
| `deepObject` | `?filter[status]=paid&filter[user_id]=3` | Other keys are ignored, `filter=x` included. |
| `form` (the default), `explode: true` (the default) | `?status=paid&user_id=3` | The properties are top-level keys. The object gets every key no other parameter claims: not another parameter's name, a query API key, `name[...]` of a deepObject parameter, or a property only another exploded object declares. A property two exploded objects both declare goes to both; an open map takes every unclaimed key. |
| `form`, `explode: false` | `?filter=status,paid,user_id,3` | Keys and values alternate; neither can contain a comma. |

- Each value is read as its property's type asks: `3` for an integer, `paid` for a string or a string enum, `true` or `false` for a boolean. Properties typed as a union or as untyped JSON receive the text as a string.
- OpenAPI doesn't define arrays inside a `deepObject`. crabspec reads a repeated key as an array, in the order sent: `filter[ids]=1&filter[ids]=2`, and PHP's `filter[ids][]=1&filter[ids][]=2`, are both `ids: [1, 2]`. A repeated key for a property that isn't an array is a `400` ("expected one value, got 2"), never silently the first or last.
- Nested objects (`filter[user][id]=3`) aren't defined by OpenAPI either, and are a `400`, as is an empty property name (`filter[]=x`, or `?color=,1`).
- Numbers and booleans are read exactly as plain parameters are: `05` and `+5` aren't integers.
- Unknown keys follow `additionalProperties`: ignored by default, a typed map entry when it has a schema (declared properties and `additionalProperties` together work too), and a `400` with `additionalProperties: false`.
- Careful with a closed (`additionalProperties: false`) object in the default `form` style: it receives every key no other parameter claims, so `?utm_source=mail` or a cache-busting `?_=123` is a `400`. Use `deepObject`, or leave the object open, when clients may add their own keys.
- With `--format-types`, typed properties and map values (dates, UUIDs, IPs) are parsed into their types.
- The object is absent (`None`) when no key of its own was sent; a `required` object must have at least one. Its required properties are checked like a body's.
- Values are validated like any parameter, at the parameter's name and then the property: `filter.user_id`. See [Validation](validation.md#error-responses).

The query is parsed once, as for other parameters. Reading an object borrows from it: besides the values the struct keeps (its `String`s), the only allocation is one list of the object's key-value pairs.

### Upgrading to 0.7.0: text bodies are strings

- A `text/*` request or response body (`text/plain`, `text/csv`, `text/html`; not XML or `text/event-stream`) is a `String` instead of `Bytes` (requests) or `axum::body::Body` (responses): `request.body` is the text, and `XResponse::ok(text)` takes a `String`. An optional text request body is `Option<String>`.
- Text requests must send the spec's `Content-Type` (else `415`) and be UTF-8 (else `400`), and a string schema's constraints are checked (`422`).
- On the client, the body is a `String` both ways; a response that isn't UTF-8 is a `ClientError::Decode`.
- `raw-request-body` is no longer reported for text bodies: baselines list those entries as resolved.

### Upgrading to 0.6.0: exclusive `oneOf`, intersected `allOf`, and files

Requests that 0.5 accepted may now be rejected, as the spec says they should be:

- An untagged `oneOf` rejects a value two variants accept (`{"a": 1, "b": 2}` against variants requiring `a` and `b`; `1` against `integer | number`). Where `oneof-ambiguous` was reported, the spec probably meant `anyOf`, or a discriminator.
- A property redefined in an `allOf` member keeps the earlier definition's constraints (`maxLength: 5`, then `minLength: 1`: both apply).
- `minProperties`, `maxProperties` and `dependentRequired` are checked on objects.

Code changes:

- `format: binary` fields are `rt::Upload` (`.bytes`, `.filename`, `.content_type`) instead of `String`; build one with `rt::Upload::new(bytes)`.
- An operation that lists a form or multipart body beside JSON now takes it: the body struct is the same.
- Baselines that accepted `union-untagged` or `oneof-ambiguous` (now a note) report those entries as resolved: re-record them.

### Upgrading to 0.5.0: specs split across files, `allOf` aliases, and the command line

The command line changes for everyone:

- **Regenerate once.** Every generated directory gets a `crabspec.json` (the spec's path and the options), and its `AGENTS.md` records portable commands. `--check` reports both as stale until you regenerate with 0.5. Afterwards CI can run `crabspec check src/api` with no flags; `generate ... --check` with the full command still works.
- **Exit codes.** `--strict` failures exit 3 instead of 1, so a CI step that treated any non-zero code as failure is unaffected, but scripts that tested for 1 must test for 3. A stale `--check` is still 1; an unreadable spec is now 4. See [exit codes](cli.md#exit-codes).

The generated code itself changes only for multi-file specs and `allOf` aliases:

- **`$ref`s to other local files are followed.** Before, `$ref: schemas/pet.yaml` (or `common.yaml#/components/parameters/Limit`) left an `external-ref` warning and the schema became `serde_json::Value`; a parameter, response body or path item behind such a `$ref` was skipped. Now they are generated as if the spec had been bundled into one file:

  ```rust
  // 0.4: pub body: serde_json::Value        0.5: pub body: models::Pet
  ```

  Handlers that took or returned `serde_json::Value` there change type, operations that were skipped need handlers (the compiler lists them), and requests are validated against the referenced schema, so ones that got through can now be a `422`. If you bundled the spec yourself (`redocly bundle`) to work around this, you can drop that step: the output is the same, except components whose names collide get a number (`Pet2`), where a bundler may pick a different name.
- **An `allOf` member that is an alias contributes its fields.** With `Base: {$ref: '#/components/schemas/Real'}` and `Child: {allOf: [{$ref: '#/components/schemas/Base'}, {properties: {name: ...}}]}`, `Child` used to lack `Real`'s fields; it now has them, and required ones are enforced. The same holds for an inline member with a `$ref` next to its own `properties`.
- **Diagnostics.** `external-ref` now means a remote `$ref` only; a missing file, or a place missing from one, is `dangling-ref`. Entries about another file of the spec carry a `file` field in `--report` (absent otherwise), and `Diagnostic` has a public `file` field.

### Upgrading to 0.4.0: requests that are now rejected or typed differently

0.4.0 enforces more of the spec. Requests that broke it and used to reach your handler are now rejected, and some types changed:

- **Constraints on a request body's root** are checked: an array body's `minItems`/`maxItems`/`uniqueItems` and item constraints, a map body's value constraints, a scalar body's `minLength`/`pattern`/`format`/`minimum`/`multipleOf`..., including those of a `$ref`'d alias. Breaking them is a `422` at `body` (or `body[3]`, `body.key`).
- **Nullable array items and map values** are `Option<T>` (`Vec<Option<String>>`) instead of `T`. `null` items, rejected before, are accepted; code that builds or reads these collections needs `Some(..)`/`Option` handling.
- **`format: uint64`** is `u64` instead of `i64`: values up to 18446744073709551615 are accepted (they were rejected above `i64::MAX`), and fields, parameters and defaults change type.
- New warnings, `allof-overlap`, `oneof-ambiguous` and `enum-integer-range` (`ignored-constraint`), can make `--strict` fail on a spec that passed; `oneof-ambiguous` replaces `union-untagged` for the unions it flags.
- `rt::check_integer`, `rt::check_multiple_of_integer` and `rt::check_integer_multiple_of` take any integer (`impl Into<i128>`) instead of `i64`; `rt::json_body_with` is new.

### Upgrading: breaking changes in `rt`

Rejections became data for [your own error format](validation.md#your-own-error-format), which changed three `rt` items:

- `rt::ValidationError` has new fields (`location`, `segments`, `code`): build one with `ValidationError::new(&path, rt::ErrorCode::Invalid, message)` instead of a struct literal.
- `rt::Path` has new variants (`Body`, `Param`): a `match` on it needs a `_` arm.
- `rt::Problem::new` takes the `rt::ProblemKind` first: `Problem::new(kind, status, title)`.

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
- `default` becomes `Other { status, body }`, and ranges like `4XX` become `ClientError { status, ... }`: you pick the status. It must be one a client reads back as that response: inside the range, and not a status another response declares (exact codes win over ranges, and ranges over `default`, as in the client). Otherwise an empty `500` is sent instead: `Other { status: StatusCode::OK, .. }` next to a declared `200` would make clients parse the error as the `200` body.
- Non-JSON responses (files, server-sent events) carry a raw `axum::body::Body`. For server-sent events (`text/event-stream`), `rt::sse(capacity)` gives a sender and the body; send events from a task while the response streams:

  ```rust
  let (events, body) = rt::sse(16);
  tokio::spawn(async move {
      while let Some(update) = updates.recv().await {
          let event = rt::SseEvent::json(&update).unwrap().event("update").unwrap();
          if events.send(event).await.is_err() {
              break; // the client went away
          }
      }
  });
  Ok(WatchResponse::ok(body))
  ```

  `SseEvent::new(text)` sends text (line breaks become several `data:` lines, as the format requires), `SseEvent::json(&value)` a value as JSON; `.event(..)` and `.id(..)` refuse line breaks, and `.retry(..)` sets the client's reconnect delay. `send` waits while `capacity` events are unread, so a slow client slows the sender down instead of filling memory, and fails once the client has gone. `events.comment("")` is a keep-alive for proxies that close quiet connections. The stream ends when every sender (they clone) is dropped. axum's own `Sse` works too: `Sse::new(stream).into_response().into_body()`.

  The generated client reads them as they arrive with `<operation>_events` (see [Server-sent events](client.md#server-sent-events)).
- A raw response whose media type the spec leaves open, a range (`image/*`, `*/*`) or one of several (`application/pdf` and `image/png`), has a required `content_type: String` beside its `body`, sent as `Content-Type` (a value that isn't a valid header value is an empty `500`). `crabspec generate` notes each one (`response-content-type`):

  ```yaml
  /decks/{id}/media/{name}:
    get:
      responses:
        "200":
          content:
            image/*:
              schema: {type: string, format: binary}
  ```

  ```rust
  let bytes = tokio::fs::read(&path).await?;
  Ok(MediaResponse::ok(bytes.into(), "image/webp".into()))
  ```

  The generated client gives it back in `content_type` too (empty when a server sent none).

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

## Routes outside the spec

A route you add by hand (`router(service).route("/legacy", get(legacy))`) can check its caller the way an operation does, with your `Security` implementation: `server::authenticate(&service, Operation::GetMe, &headers, &uri)` runs `GetMe`'s security (its schemes and scopes, and the `Security` methods called with `Operation::GetMe`) and answers `401` or `403` as `GetMe` would. It gives `Ok(Some(principal))`, `Ok(None)` when that operation isn't secured or lets an anonymous caller in, or `Err(response)` to return. `authenticate_with_problems` renders the rejection with your `ProblemRenderer`.

```rust
async fn avatar(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let user = match server::authenticate(&*app, Operation::GetMe, &headers, &uri).await {
        Ok(Some(user)) => user,
        Ok(None) => unreachable!("`GetMe` requires a caller"),
        Err(response) => return response,
    };
    // ...
}
```

Better still, describe the route in the spec, so it gets typed requests, validation and a client too.

## State and the router

Your service type holds what handlers need: database pools, clients, configuration. The scaffold's `App` is an empty struct for you to fill:

```rust
pub struct App {
    db: sqlx::PgPool,
}
```

`api::server::router(Arc::new(app))` returns an `axum::Router` with every operation routed; the scaffold wraps it as `handlers::router(app)`. `api::server::router_with_problems(Arc::new(app), renderer)` does the same with your own format for the requests crabspec rejects; see [Your own error format](validation.md#your-own-error-format). It is a plain Axum router, so tower layers (tracing, CORS, compression, timeouts) attach as usual:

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
