# Changelog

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
