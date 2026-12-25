# RealWorld Conduit API: business logic

The files here are yours: `crabspec scaffold` wrote them once and never overwrites them.

- The generated API lives in `crate::api` (its own `AGENTS.md` explains it). Don't edit it; change the spec and regenerate instead.
- Each file here implements one `*Api` trait from `crate::api::server`, one method per operation. Fill in the bodies and keep the signatures.
- Return a variant of the operation's `*Response` enum. Requests arrive parsed and checked against the constraints crabspec enforces (the generated API's `AGENTS.md` lists any it can't); business rules are yours.
- `App` in `mod.rs` is the service: add database pools, clients and configuration as its fields. `router(app)` builds the `axum::Router`.
- `mod.rs` also implements `Security`: one method per scheme in the spec. Until you write them, every credential is rejected: operations that require authentication answer 401, while operations that also allow anonymous access still serve anonymous callers (`ctx.auth` is `None`). The `User` you return arrives in handlers as `ctx.auth`.
- After the spec changes, regenerate the API, then run `crabspec scaffold ../tests/realworld-openapi.yml -o src/handlers` again: it creates files for new tags and lists methods missing from existing files. `cargo build` reports any signature that no longer matches.
