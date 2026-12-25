# crabspec documentation

crabspec turns an OpenAPI 3.0/3.1/3.2 document, or a TypeSpec design compiled to OpenAPI, into an Axum server. The spec is the contract: crabspec generates the routing, parsing, validation and typed responses, and you (or your coding agent) write one `async fn` per operation.

## Start here

- [Getting started](getting-started.md): install, generate, scaffold, serve. With TypeSpec, plain Axum or Laravel for Rust.
- [Implementing the API](implementing.md): the traits, request structs, response enums, errors and state.
- [Generated handlers](handlers.md): CRUD bodies generated from a manifest (`crabspec handlers`), in memory for now.
- [The generated client](client.md): a typed async client (`--client`) that shares the server's request and response types.
- [Tutorial](tutorial.md): a secured API end to end: authentication, a merge-patch `PATCH`, errors in your own shape, the client, `--check` in CI.

## Reference

- [How schemas become Rust types](types.md)
- [Validation and error responses](validation.md)
- [Security schemes](security.md)
- [Project layout and regeneration](layout.md)
- [Command line](cli.md)

## Guides

- [Working with coding agents](agents.md)
- [Porting a Laravel API to Rust](laravel.md): spec from Scramble, FormRequest rules, Laravel-shaped errors, forms and uploads, `crabspec diff` in CI
- [Frameworks: Axum and Laravel for Rust](frameworks.md)
- [Observability: routes, tracing and metrics](observability.md)
- [Recipes](recipes.md): API reference page, tracing and OpenTelemetry, client retries, Prism, Swagger 2.0, multi-file specs, Schemathesis
- [Limitations](limitations.md)
