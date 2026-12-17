# Changelog

## 0.4.1 — 2026-12-17

Documentation and examples; the generator is unchanged.

### Added
- [Tutorial](docs/tutorial.md): a secured API end to end, on `examples/secured`: authentication, a merge-patch `PATCH` with `rt::Presence` and stored state, errors rendered as the API's own `ApiError` with `router_with_problems` and declared in the spec, the generated client (`--client`) decoding them, tested in process and over localhost, and `--check` catching a spec change.
- [Recipes](docs/recipes.md): serving the spec and a pinned Scalar API reference; `TraceLayer` spans with the operation id and OpenTelemetry export (the example's `otel` feature); a client `Transport` over `reqwest-middleware`/`reqwest-retry` that keeps the response size limit and retries only replay-safe methods and keeps query API keys out of errors and spans; Prism mocks; Swagger 2.0 conversion; bundling multi-file specs; Schemathesis. The Rust recipes are code in `examples/secured`, tested in CI.
- CI: a bounded Schemathesis run against the secured example's implemented operations, and clippy with the example's `otel` feature.

## 0.4.0 — 2026-12-17

### Changed (breaking)
- Constraints on a request body's root schema are enforced: arrays (`minItems`, `maxItems`, `uniqueItems`, item constraints), maps (value constraints), scalars (`minLength`, `pattern`, `format`, `minimum`, `multipleOf`, ...) and `$ref`'d aliases with their own constraints. A body that breaks them, accepted before, is a `422` with paths `body`, `body[3]`, `body.key`. See [docs/validation.md](docs/validation.md#what-is-checked).
- Nullable array items and map values (`type: [T, "null"]`, `nullable: true`, `anyOf` with null) are `Vec<Option<T>>` / `HashMap<String, Option<T>>`; `null` items, rejected before, are accepted. Item constraints apply to the other items and `uniqueItems` treats `null` as a value. Arrays in parameters and response headers keep `T` items (still `array-nullable-items`).
- `format: uint64` is `u64` instead of `i64`, so values above `i64::MAX` are accepted; fields, parameters and defaults change type.
- New diagnostics that can make `--strict` fail: `allof-overlap` (an `allOf` member redefines a property and drops or loosens an earlier definition's constraint; stricter bounds, narrower enums and types don't count), `enum-integer-range` (an integer `enum` with values beyond `i64`, such as `uint64` ones, is no longer cast into wrong values: the type is kept and the enum is reported as not enforced) and `oneof-ambiguous` (an untagged `oneOf` whose variants can match the same value: objects without a distinguishing required property, integer vs number, a free-form object beside another). `oneof-ambiguous` replaces `union-untagged` for the unions it flags.
- `rt`: `check_integer`, `check_multiple_of_integer` and `check_integer_multiple_of` take `impl Into<i128>`; new `json_body_with`. See [Upgrading](docs/implementing.md#upgrading-to-040-requests-that-are-now-rejected-or-typed-differently).

## 0.3.1 — 2026-12-16

### Added
- Diagnostics: every warning now has a stable code, the JSON Pointer of its place in the spec (when known) and an impact (`ignored-constraint`, `lost-type`, `rejects-valid-input`, `skipped-operation`, `other`). The printed text and the generated `AGENTS.md` are unchanged. See [docs/cli.md](docs/cli.md#diagnostics).
- `crabspec generate --strict`: fails, writing nothing, if any diagnostic weakens the contract. Works with `--check`.
- `crabspec generate --report <PATH>`: writes the diagnostics as a JSON array of `{code, pointer, impact, message}` (`-` for stdout).
- Client: responses are limited to 32 MiB by default, error bodies included, and read incrementally; a longer one fails with the new `ClientError::ResponseTooLarge`. Set the limit with `Client::with_max_response_size`.

### Fixed
- Contract losses that were silent are now warnings (and listed under "Not enforced" in `AGENTS.md`): `$ref`s to other files and `$ref`s to places missing from the document (both became `serde_json::Value`, or dropped a parameter, response body or path item), operation `callbacks` and top-level `webhooks` (nothing generated), and schema keywords crabspec doesn't implement (`not`, `if`/`then`/`else`, `dependentRequired`, `dependentSchemas`, `prefixItems`, `contains`, `propertyNames`, `patternProperties`, `minProperties`/`maxProperties` and others). Output is otherwise unchanged.
- Client: `ReqwestTransport` read response bodies without a bound.

## 0.3.0 — 2026-12-16

### Added
- `--client-only`: generates the typed client with its request and response types, the models and the validation runtime, without `server/` and without an `axum` dependency (the crate depends on `reqwest`, `http` and `bytes`). Raw response bodies are `bytes::Bytes`. See [docs/client.md](docs/client.md#client-only).

### Changed
- The generated `rt.rs` is assembled from a framework-free core (validation and serde helpers) and the server runtime; its contents are the same, in a different order.
- Tags named `http`, `bytes` or `reqwest` get a renamed module, so they don't shadow those crates.

## 0.2.0 — 2026-12-15

### Added
- `--client`: generates a typed async client (reqwest) next to the server, sharing its request and response types. Calls look like `client.pets().read(req).await` and return the same response enums the server uses. Supports every parameter style, JSON and raw bodies, typed formats, and bearer, API-key and basic credentials. A `Transport` trait lets tests call an in-process `axum::Router` without a network. See [docs/client.md](docs/client.md).
  - Safe defaults: no redirects, no `Referer`, credentials redacted from `Debug`/`Display` and errors, `.`/`..`/empty path parameters rejected, cookie values limited to RFC 6265 octets.

### Changed
- HEAD operations: a response body declared in the spec is dropped from the generated types, with a warning (HTTP forbids a body on HEAD responses).

## 0.1.0 — 2026-12-14

First release.
