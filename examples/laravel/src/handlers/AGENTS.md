# Todos: business logic

The files here are yours: `crabspec scaffold` wrote them once and never overwrites them.

- The generated API lives in `crate::api` (its own `AGENTS.md` explains it). Don't edit it; change the spec and regenerate instead.
- Each file here implements one `*Api` trait from `crate::api::server`, one method per operation. Fill in the bodies and keep the signatures.
- Return a variant of the operation's `*Response` enum. Requests arrive parsed and checked against the constraints crabspec enforces (the generated API's `AGENTS.md` lists any it can't); business rules are yours.
- `App` in `mod.rs` is the service: add database pools, clients and configuration as its fields. `router(app)` builds the `axum::Router`.
- After the spec changes, regenerate the API, then run `crabspec scaffold openapi.yaml -o src/handlers` again: it creates files for new tags and lists methods missing from existing files. `cargo build` reports any signature that no longer matches.
