# Changelog

## 0.5.0 — Unreleased

### Added
- Specs split across files: `$ref`s to other local files (YAML or JSON, relative to the file that contains them, at any depth, cycles included) are followed by `generate` (and `--check`), `scaffold` and `handlers`, with the same result as bundling the spec into one file first. Schemas, parameters, responses, request bodies and headers from other files become components named after their pointer's last segment or, for a whole-file `$ref`, the file's stem; a name already taken gets a number (`Pet2`) but keeps its own name as its implicit discriminator value. A root component that is only a `$ref` to another file (`Pet: {$ref: pet.yaml}`) gets that node's content under its own name. Bare discriminator mapping values in another file name that file's schemas. Path items are inlined. Every command that reads the spec prints the other files it read (`$ref`s can point outside its directory); absolute paths are shown as `<absolute path>/name.yaml`, never in full. Remote `$ref`s are never fetched. See [Recipes](docs/recipes.md#specs-split-across-files).
- Library: `crabspec::Spec` (`Spec::load(path)`, `Spec::parse(text)`, `Spec::files()`) and `generate_spec`, `scaffold_spec`, `scaffold_setup_spec`, `handlers_spec`. The text-taking functions are unchanged and still read one document.
- `Diagnostic::file` and, in `--report`, a `file` field on entries about another file of a multi-file spec: `pointer` and the message then point into that file (`schemas/pet.yaml#/properties/tags`). Absent for the spec file itself.

### Changed (breaking)
- Code generated from a spec with `$ref`s to other local files changes: what was `serde_json::Value` (or a skipped parameter, response body or path item) is now typed and validated, so requests that got through before can be rejected and handler signatures change. Those `$ref`s are no longer `external-ref` warnings: `external-ref` is now only for remote `$ref`s (message: "points to a remote document, which crabspec doesn't fetch"), and a missing file or a place missing from a file is a `dangling-ref` that names it.
- `Diagnostic` has a new public field, `file`.
- Single-file specs too (see [Upgrading to 0.5.0](docs/implementing.md#upgrading-to-050-specs-split-across-files-and-allof-aliases)): an `allOf` member that is an alias (a schema that is only a `$ref`, such as `Base: {$ref: '#/components/schemas/Real'}`), or an inline member with a `$ref` next to its own `properties`, now contributes the fields of what it points to. They were left out of the derived struct, so it gains fields (and required ones are enforced). No fixture or example changes.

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
