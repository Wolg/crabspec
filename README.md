# 🦀 crabspec

[![CI](https://github.com/Wolg/crabspec/actions/workflows/ci.yml/badge.svg)](https://github.com/Wolg/crabspec/actions/workflows/ci.yml) [![crates.io](https://img.shields.io/crates/v/crabspec.svg)](https://crates.io/crates/crabspec)

**Generate an Axum server that checks requests against your OpenAPI contract.**

Start with OpenAPI 3.0/3.1/3.2 or a [TypeSpec](https://typespec.io) design. crabspec generates an idiomatic [Axum](https://github.com/tokio-rs/axum) server with validated requests, typed responses and authentication hooks. You (or your coding agent) write the business logic, one plain `async fn` per operation. When the API changes, regenerate: the compiler points at every handler the change affects, and anything crabspec can't enforce is reported, not silently dropped.

> **Sam wants $7 trillion for compute. Start by not wasting yours.**
>
> On the same spec, OpenAPI Generator's `rust-axum` server burns **2.6× the CPU** per request: crabspec uses 62% less.
> crabspec's generated server runs level with hand-written Axum.

![crabspec: spec to running, validated API](demo/demo.gif)

## Built for coding agents

**Save CPUs and tokens.** An agent that hand-writes routing, parsing and validation burns tokens and adds bugs. With crabspec that code is generated: deterministic, reviewed once, and free to regenerate. The agent writes business logic only.

- **Stubs for every operation.** `crabspec scaffold` writes `impl PetsApi for App` with every method in place, each carrying the spec's description. The agent fills in bodies.
- **The compiler keeps it honest.** A status the spec doesn't define, a missing field or a wrong type doesn't compile. Input that breaks the constraints crabspec enforces (types, lengths, ranges, patterns, formats) is rejected before the handler runs (anything crabspec can't enforce is listed in `AGENTS.md`, or with `--strict` fails generation). A server with secured operations doesn't compile until the auth checks exist.
- **Small files with a map.** One file per tag and one per schema. A generated `AGENTS.md` (and a `CLAUDE.md` that imports it) gives the commands, says what not to edit and where handlers go, and indexes the operations.
- **A tight loop when the spec changes.** Regenerate, then run `crabspec scaffold` again: it lists the methods the spec added, and `cargo build` points at every signature that changed.

### For AI agents

```sh
crabspec skill install   # .claude/skills/crabspec and .agents/skills/crabspec
```

The [Agent Skill](docs/agents.md) teaches the workflow (generate, scaffold, implement, `crabspec check`, fix warnings in the spec). Every command takes `--format json` (one versioned object with a `next` list) and has [stable exit codes](docs/cli.md#exit-codes); `crabspec operations` and `crabspec explain <code>` answer questions without reading the whole spec.

## Tested on 2,529 real-world specs

All 2,529 specs on [APIs.guru](https://apis.guru), 1,521 OpenAPI 3.x and 1,008 Swagger 2.0 (about 123,000 operations, Microsoft Graph and AWS included), generate with no crashes or errors, and 40 randomly sampled crates (12 from Swagger 2.0) pass `cargo check`; the full corpus isn't compile-checked yet. Reproduce it with `corpus/run.sh`; the numbers are in [corpus/STATS.md](corpus/STATS.md).

## Benchmark

Petstore, the same in-memory logic in all three servers, `oha` with 64 connections for 8 s per endpoint, averaged over `GET /pets`, `GET /pets/{id}` and `POST /pets`, Apple Silicon, load generator on the same machine. All requests returned 2xx. Expect a few percent of run-to-run noise.

| Server | Requests/sec | p99 latency | CPU per 100k requests |
|---|---:|---:|---:|
| OpenAPI Generator `rust-axum` 7.28.0 | ~124,000 | ~1.5 ms | ~4.8 s |
| **crabspec** | **~207,000** | **~0.86 ms** | **~1.84 s** |
| Hand-written Axum | ~208,000 | ~0.84 ms | ~1.88 s |

What this measures, honestly: most of `rust-axum`'s extra cost comes from one generated pattern, running validation and serialization through `spawn_blocking` twice per request. With that removed by hand, it measured close to crabspec in a later run, so read the table as "crabspec's output has no such overhead", not as a verdict on every generator. Petstore has no validation constraints, so this measures routing, extraction and JSON, not validation cost, and the load generator shared the machine. Reproduce it with `bench/setup.sh && cd bench && cargo build --release && ./run-bench.sh`.

## crabspec or something else?

| You want | Use |
|---|---|
| The **spec is the contract** (written first, in TypeSpec or OpenAPI, shared with other teams or clients), and Rust handlers checked against it | **crabspec** |
| The **Rust code is the source of truth** and a spec generated from it | A code-first library: [utoipa](https://github.com/juhaku/utoipa), [aide](https://github.com/tamasfe/aide), [poem-openapi](https://github.com/poem-web/poem) |
| Only a **client** for someone else's API | crabspec `--client-only`, or [progenitor](https://github.com/oxidecomputer/progenitor) |
| One generator for **many languages** | [OpenAPI Generator](https://openapi-generator.tech) (crabspec is Rust and Axum only) |

Don't use crabspec if your framework isn't Axum (or Laravel for Rust, which is built on it), or if you need a stable 1.0 API today: see [Stability](#stability).

## Why another generator?

We ran real specs through OpenAPI Generator's `rust-axum`:
- a TypeSpec design;
- OpenAI's 406-operation API;
- a small spec of known edge cases.

| | `rust-axum` 7.28.0 | crabspec |
|---|---|---|
| OpenAI's API spec (406 ops, OAS 3.1) | 535k lines, **62 compile errors** | 185k lines, **compiles** |
| Versioned TypeSpec API (`2026-06-01`) | Invalid `Cargo.toml` | Compiles |
| Recursive types (`Dog.bestFriend: Dog`) | Infinite-size type error | `Option<Box<Dog>>`, only where needed |
| `POST /pets` without the read-only `id` | **Rejected**: missing field `id` | Accepted; `PetInput` has no `id` |
| A `Cat` posted as a `Pet` | **Silently becomes `{"kind":"Pet"}`**, `indoor` dropped | `Pet::Cat(Cat)`, round-trips exactly |
| Integer enum `size: 2` | **Rejected**: expects the string `"2"` | `2` |
| `"Tom <3"` as a name | Rejected as "XSS" | It's a name |
| Handler signature | `async_trait`, plus `&Method, &Host, &CookieJar` on every call | `async fn list(&self, request: PetsListRequest)` |

The behavior rows have regression tests in [`examples/typespec-petstore/tests/conformance.rs`](examples/typespec-petstore/tests/conformance.rs); the full-spec rows come from local runs against those specs.

## Quick start

The [documentation](docs/README.md) covers every step in detail ([online](https://crabspec.wolg.dev/docs/)): [getting started](docs/getting-started.md), [a tutorial](docs/tutorial.md) (auth, merge-patch, custom errors, the client, `--check`), [recipes](docs/recipes.md) (API reference page, tracing, client retries, Prism, Schemathesis), [implementing the API](docs/implementing.md), [types](docs/types.md), [validation](docs/validation.md), [security](docs/security.md), [working with coding agents](docs/agents.md) and [Laravel for Rust](docs/frameworks.md).

```sh
cargo install crabspec      # or: cargo binstall crabspec, mise use github:Wolg/crabspec
crabspec new openapi.yaml my-server                 # a server crate that runs: `cd my-server && cargo run`
crabspec generate openapi.yaml -o my-api            # a whole crate
crabspec generate openapi.yaml -o src/api --module  # or a module inside your crate
crabspec generate openapi.yaml -o my-api --client   # plus a typed client sharing the server's types
crabspec generate openapi.yaml -o my-api-client --client-only  # only the client, without axum
crabspec scaffold openapi.yaml -o src/handlers      # stubs you own, written once
```

The generated module, and the handlers you own:

```
src/api/                 generated: don't edit, regenerate from the spec
  AGENTS.md, CLAUDE.md   the map for coding agents
  crabspec.json          spec path and options: `crabspec check src/api` needs no flags
  server/mod.rs          router(), the Security trait
  server/pets.rs         PetsApi trait, request and response types, handlers
  models/pet.rs          one file per schema
  rt/                    runtime: validation, errors, auth helpers (one module, by topic)
src/handlers/            yours: crabspec scaffold writes these once, never again
  mod.rs                 App (your state), router(app), impl Security
  pets.rs                impl PetsApi for App
```

With TypeSpec:

```sh
npx tsp compile .               # main.tsp -> tsp-output/.../openapi.yaml
crabspec generate tsp-output/@typespec/openapi3/openapi.yaml -o src/api --module
```

In a [Laravel for Rust](https://github.com/laravel/rust) app, mount the generated router with one route: see [Inside Laravel for Rust](#inside-laravel-for-rust).

Then implement the generated traits (or fill in the scaffolded stubs):

```rust
use api::rt::Error;
use api::server::*;

struct PetStore { db: Db }

impl PetsApi for PetStore {
    type Error = Error; // or your own type implementing IntoResponse

    async fn read(&self, ctx: Ctx, request: PetsReadRequest) -> Result<PetsReadResponse, Error> {
        // `?` works on any std error: it becomes a 500 without leaking details.
        match self.db.find(request.pet_id).await? {
            Some(pet) => Ok(PetsReadResponse::ok(pet.clone(), pet.etag())),
            None => Ok(PetsReadResponse::not_found(not_found(request.pet_id))),
        }
    }
    // Every operation needs a method: one the spec adds is a compile error until handled.
    // `crabspec scaffold` writes stubs that answer 501 until you fill them in.
}

let app = router(Arc::new(PetStore::new()));
axum::serve(listener, app).await?;
```

(`Db` and `not_found` stand in for your own code.)

With security schemes in the spec, you also implement `Security`:

```rust
impl Security for PetStore {
    type Principal = User;

    async fn bearer_auth(&self, _op: Operation, token: &str, required_scopes: &[&str]) -> Result<User, AuthError> {
        let user = self.verify_jwt(token).map_err(|_| AuthError::Invalid)?;   // 401
        if rt::has_scopes(required_scopes, &user.scopes) { Ok(user) } else { Err(AuthError::Forbidden) } // 403
    }
}

// ...and handlers get the caller in `ctx`:
async fn read(&self, ctx: Ctx<User>, request: PetsReadRequest) -> Result<PetsReadResponse, Error> {
    let user = &ctx.auth;
```

`router` returns a plain `axum::Router`, so your own tower layers (tracing, CORS, auth, compression) attach as usual.

### Porting a Laravel API

[Porting a Laravel API to Rust](docs/laravel.md): take the spec Scramble generates from your routes and FormRequests, keep Laravel's error shape (`rt::LaravelRenderer`), its forms, PHP-style arrays and uploads, port a tag at a time, and check with `crabspec diff` that clients see no change.

### Inside Laravel for Rust

[Laravel for Rust](https://github.com/laravel/rust) is built on Axum, so a crabspec API mounts into a Laravel app with one catch-all route: Laravel serves the app and its middleware, and crabspec owns the API's routing, validation and types. See [`examples/laravel`](examples/laravel), tested in CI against Laravel's own test client, and [`examples/paymenter`](examples/paymenter): the admin API of [Paymenter](https://github.com/Paymenter/Paymenter), a real Laravel billing panel, generated from the OpenAPI spec Paymenter keeps current and served from Laravel for Rust.

## What you get

- **Types that mean what the spec says:**
  - Required vs optional, and nullable vs not, are four distinct shapes. A required nullable field rejects a missing key, and a non-nullable optional field rejects `null`.
  - Optional nullable fields are `Presence<T>` (`Absent`, `Null`, `Value`): three states, as JSON merge-patch needs.
  - Inheritance (`allOf` plus a discriminator) becomes a real `enum Pet { Cat(Cat), Dog(Dog) }`, and each subtype still serializes correctly on its own.
  - `oneOf`/`anyOf` become tagged or untagged enums. An untagged value goes to the variant that both parses and passes validation, so `uint8 | -1` sends `-1` to the right variant, and a `oneOf` value that two variants accept is rejected, as JSON Schema says.
  - `allOf` members that redefine a property keep both definitions' constraints.
  - String, integer and boolean enums and literals go on the wire correctly. Sized formats like `uint8` and `int16` enforce their ranges.
  - Typed maps (`additionalProperties`, or `unevaluatedProperties` in TypeSpec's 3.1 output) become `HashMap<String, T>` with their values validated.
  - `readOnly`/`writeOnly` produce separate `…Input` types, only where the two views actually differ.
- **Requests checked before your code runs:**
  - Path, query (arrays as repeated keys or comma-separated, per `explode`), header and cookie parameters are parsed into typed fields, with defaults applied.
  - Object query parameters: `deepObject` (`?filter[status]=paid&filter[user_id]=3`) and form-style objects become typed structs or maps, validated like bodies.
  - Form (`application/x-www-form-urlencoded`), `multipart/form-data` and XML bodies are typed and validated like JSON, PHP-style `tags[]=a&owner[name]=Ann` keys included; `format: binary` properties are `rt::Upload` files with their filename and content type ([docs](docs/implementing.md#forms-and-file-uploads)).
  - `minLength`/`maxLength` (counted in characters), `minimum`/`maximum`, `minItems`/`maxItems`.
  - `pattern`, read as ECMAScript with the `u` flag like most JSON Schema validators, translated so Rust matches exactly the same strings (`\d` is ASCII, `.` stops at every line terminator), and compiled once. Patterns that can't be expressed (lookaround, backreferences) or aren't valid ECMAScript are reported when generating instead of failing at runtime.
  - Constraints apply wherever they're written: next to a `$ref` (they add to the target's), on array items and map values, at any nesting depth.
  - `format: date-time`, `date`, `time` (RFC 3339, with real month lengths and leap years), `uuid`, `ipv4`, `ipv6`, `hostname`, `email` (a pragmatic RFC 5321 check), `uri` (absolute RFC 3986) and `byte` (base64).
  - Opt-in typed formats: `--format-types chrono,uuid,ip,bytes` (or `time` instead of `chrono`) generates `chrono::DateTime<FixedOffset>`, `NaiveDate`, `uuid::Uuid`, `std::net::Ipv4Addr` and `Vec<u8>` instead of `String`s, accepting exactly the same text.
  - Errors come back as `400`/`415`/`422` JSON with field paths, e.g. `body.owner.name` or `body.measurements.weight.value`, and plain messages like ``expected an integer, got `abc` ``. Want your own error format? `router_with_problems(app, renderer)` hands you each rejection as structured data, and `rt::LaravelRenderer` answers like Laravel's validator (`422 {"message", "errors": {"field": [...]}}`) ([docs](docs/validation.md)).
- **Security from the spec, closed by default:**
  - Every scheme (`http` bearer and basic, `apiKey` in a header, query or cookie, `oauth2`, `openIdConnect`) becomes a method on a generated `Security` trait. crabspec extracts the credential; you decide who it belongs to.
  - The methods have no defaults: a server with a secured operation can't compile until the check is written.
  - The caller arrives typed in `ctx.auth`: `User`, or `Option<User>` where the spec allows anonymous access. `ctx.parts` has the raw request (headers, extensions).
  - Alternatives are tried in order, schemes required together must all pass, and required scopes are passed to your check.
  - A bad credential is `401` (with `WWW-Authenticate`) and missing scopes are `403`. A bad token never quietly falls back to anonymous access.
  - Authentication runs before the request body is read.
- **Start small:**
  - `--tag pets --operation getUser` generates only those operations and the schemas they use, for migrating a service a part at a time or owning part of a shared spec. `crabspec.json` records the selection, so `check`, `scaffold` and `operations` follow it.
  - `crabspec scaffold` writes a stub for every operation that answers `501`, so a 70-operation API compiles before you've written a handler, and the compiler lists any operation the spec adds later.
  - `crabspec scaffold` writes the handler files you own: a stub per operation, written once and never overwritten.
  - TypeSpec's `Interface_operation` ids become `interface.operation()`, not `foods_api_search`.
  - Want working CRUD instead of stubs? List operations in `crabspec.handlers.yaml` and `crabspec handlers` generates their bodies; your handler files call them in one line, and you can replace any of them by hand ([docs](docs/handlers.md)). The built-in `memory` generator is the first; database-backed ones are next.
- **Typed responses:**
  - One enum per operation, with variants named after the status, built with constructors (`ok(body)`, `created(body, location)`, `not_found(err)`, `.with_etag(..)` for optional headers) that keep compiling when the spec adds an optional header.
  - Response headers are fields.
  - A range (`4XX`) or `default` response can't send a status another response declares: exact codes win over ranges and ranges over `default`, the order the client reads them in.
- **A client from the same spec (opt-in):** `--client` adds a typed async client (`reqwest`) that sends the server's request structs and returns its response enums, so both sides share one set of types. Parameters, bodies and credentials are written the way the server reads them; responses decode by status (codes, ranges, `default`) with their headers. Tests can call the router in process, without a socket. `--client-only` generates just the client and its types, without axum ([docs](docs/client.md)).
- **Any spec you have:** OpenAPI 3.0, 3.1 and 3.2, TypeSpec (through its OpenAPI output), and Swagger 2.0, read directly. `--webhooks` generates receivers for an API's webhooks.
- **Spec changes you can trust:** `crabspec diff old.yaml new.yaml` lists what changed and fails CI on changes that break existing clients or servers: a new required parameter or property, a narrower request type, a tighter constraint, a removed response property, a new enum value in a response ([docs](docs/cli.md#crabspec-diff)).
- **Streaming events:** the client reads `text/event-stream` responses as they arrive with `<operation>_events` ([docs](docs/client.md#server-sent-events)); the server sends them with `rt::sse` ([docs](docs/implementing.md#responses)), with backpressure and a signal when the client goes.
- **Responses checked too, when you want:** `rt::ValidateResponses` makes a handler's answer that breaks the spec a `500` listing what is wrong, in tests or staging.
- **Observable:** routes keep the spec's parameter names (`/pets/{petId}` in `TraceLayer` and metrics), and every response carries `rt::OperationInfo` with the operation id ([docs](docs/observability.md)).
- **No overhead:**
  - Serialization happens inline. Validation allocates nothing for valid input.
  - No `async_trait` and no boxing of futures.
- **Safe to regenerate:**
  - Generated files carry an `@generated` marker. A file you've taken over by hand (marker removed) is never overwritten.
  - Files for tags or schemas removed from the spec are deleted on regeneration (only if they still carry the marker).
  - `crabspec check <dir>` fails CI when the generated code is stale (options come from the `crabspec.json` that `generate` writes).
  - `--overlay fixes.yaml` patches a spec you can't edit (a vendor's, or Scramble's from a Laravel app) with an [OpenAPI Overlay](https://spec.openapis.org/overlay/v1.0.0.html), applied again on every regeneration.
  - `crabspec check <dir> --strict --baseline accepted.json` fails CI only on diagnostics you haven't accepted: record them once with `--report accepted.json`. The same problem on another endpoint is new.
- **Small, readable output.** One file per tag and per schema, formatted with prettyplease, documented from your spec's descriptions, and depends only on `axum`, `serde`, `serde_json` and `serde_path_to_error`, plus `regex` when the spec has patterns, the crates you pick with `--format-types`, and `reqwest` with `--client` (with `--client-only`: `reqwest`, `http` and `bytes`, and no `axum`).

## Stability

crabspec is 0.x. Its rules until 1.0:

- **Patch releases** (0.6.1) add features or fix bugs: regenerating gives the same code for a spec that already worked, plus what's new.
- **Minor releases** (0.7.0) may change generated code or reject requests that were accepted (when the spec says they're invalid). Each one has upgrade notes in [Implementing the API](docs/implementing.md), and the [changelog](CHANGELOG.md) lists every change.
- **Stable across 0.x**: the shape of handlers (`async fn op(&self, ctx, request) -> Result<Response, Error>`), the CLI's commands and exit codes, `crabspec.json`, and the `--format json` envelope (`version: 1`).
- Generated code depends only on crates in your `Cargo.toml` (no runtime crate to keep in step), and needs Rust 1.88 or later.

## Status

crabspec is **v0.6**: breaking changes come only in minor releases (see [Stability](#stability)), and the [roadmap](ROADMAP.md) says what comes next and what 1.0 needs. Not supported yet:

- **Partial support:**
  - Request bodies that aren't JSON, forms, multipart, XML or text (binary, for instance) arrive as raw `Bytes`; text bodies are checked `String`s. Bodies are read whole, except that an operation marked `x-crabspec-upload: disk` saves its multipart files to temporary files as they arrive. XML follows the spec's `xml` objects, namespaces included.
  - Server-sent events and other responses that aren't JSON, XML or text take a raw `axum::body::Body`.
- **Mapped loosely:**
  - Formats are validated `String`s unless you pass `--format-types`; `format: time` and formats with a length or pattern stay `String`s even then. Formats like `uri-reference`, `iri` and `duration` aren't checked.
  - Polymorphic bases follow the TypeSpec convention: a schema with a `discriminator` is the union of the schemas that extend it with `allOf`.
  - Variants that share a discriminator value (OpenAI's `InputMessage`/`OutputMessage` are both `"message"`) are tried in order.
  - Body-field defaults aren't filled in: fields stay `Option`, and `<field>_or_default()` returns the default, so "left out" stays distinguishable (a partial `PUT` or a `PATCH` needs that).
- **Validation not enforced yet:**
  - `allOf` members that redefine a property in ways that can't be combined (another type, nested properties): the last definition wins (warned as `allof-overlap`).

Ideas and failing specs are very welcome. A spec that breaks crabspec is the best bug report.

## Development

```sh
cargo test --workspace   # unit tests, fixture specs linted with clippy -D warnings, HTTP conformance tests

# Specs that can't be committed (unlicensed or copyleft real-world APIs) can be checked locally:
CRABSPEC_EXTRA_SPECS=/path/to/specs cargo test --test fixtures -- --ignored
```

- `tests/fixtures/` holds the specs that every change must keep compiling.
- `examples/typespec-petstore` is a full service built from `main.tsp`.
- `examples/laravel` serves a crabspec API from a Laravel for Rust app (outside the workspace: `cd examples/laravel && cargo test`).
- crabspec is regularly run against real TypeSpec projects and OpenAI's API spec; shapes that broke it are reduced into `tests/fixtures/`.

## License

[MIT](LICENSE).
