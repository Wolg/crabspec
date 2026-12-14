# crabspec documentation

crabspec turns an OpenAPI 3.0/3.1 document, or a TypeSpec design compiled to OpenAPI, into an Axum server. The spec is the contract: crabspec generates the routing, parsing, validation and typed responses, and you (or your coding agent) write one `async fn` per operation.

## Start here

- [Getting started](getting-started.md): install, generate, scaffold, serve. With TypeSpec, plain Axum or Laravel for Rust.
- [Implementing the API](implementing.md): the traits, request structs, response enums, errors and state.
- [Generated handlers](handlers.md): CRUD bodies generated from a manifest (`crabspec handlers`), in memory for now.
- [The generated client](client.md): a typed async client (`--client`) that shares the server's request and response types.

## Reference

- [How schemas become Rust types](types.md)
- [Validation and error responses](validation.md)
- [Security schemes](security.md)
- [Project layout and regeneration](layout.md)
- [Command line](cli.md)

## Guides

- [Working with coding agents](agents.md)
- [Frameworks: Axum and Laravel for Rust](frameworks.md)
- [Observability: routes, tracing and metrics](observability.md)
- [Limitations](limitations.md)
