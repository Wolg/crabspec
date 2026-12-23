# Getting started

This page takes a spec to a running server. The examples use a small Todo API; the full version is [`examples/laravel/openapi.yaml`](../examples/laravel/openapi.yaml).

## Install

```sh
cargo install crabspec            # from crates.io, compiled
cargo binstall crabspec           # a prebuilt binary (cargo-binstall)
mise use -g github:Wolg/crabspec  # a prebuilt binary, pinned per project with mise
```

Prebuilt binaries for Linux (x86_64, arm64), macOS (Intel, Apple silicon) and Windows are attached to each [GitHub release](https://github.com/Wolg/crabspec/releases), with SHA-256 sums.

## The short way: a new crate

```sh
crabspec new openapi.yaml todo-server
cd todo-server && cargo run     # serves on 127.0.0.1:3000
```

Every route answers `501` until its handler is written; routes the spec protects answer `401` until you write `impl Security` in `src/handlers/mod.rs`.

This does steps 1, 2 and 4 below in a fresh crate, with the dependencies already in its `Cargo.toml`. Then fill in the handlers in `src/handlers` (step 3). To add the API to a crate you already have, follow the steps.

## 1. Generate the API

Inside your crate, generate a module from the spec:

```sh
crabspec generate openapi.yaml -o src/api --module
```

Add the module and the dependencies the generated code uses (crabspec reads your `Cargo.toml` and names any that are missing):

```rust
// src/lib.rs (or main.rs)
pub mod api;
```

```toml
# Cargo.toml
[dependencies]
axum = "0.8"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
serde_path_to_error = "0.1"
regex = "1"        # only if the spec uses `pattern`; crabspec tells you
# With `--format-types chrono,uuid` (off by default), the crates you chose; crabspec tells you:
# chrono = { version = "0.4", default-features = false }
# uuid = { version = "1", default-features = false }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

To generate a standalone crate instead, leave out `--module`: `crabspec generate openapi.yaml -o todos-api` writes a `Cargo.toml` too.

### From TypeSpec

crabspec reads TypeSpec's OpenAPI output, so compile first:

```sh
npx tsp compile .
crabspec generate tsp-output/@typespec/openapi3/openapi.yaml -o src/api --module
```

## 2. Scaffold the handlers

```sh
crabspec scaffold openapi.yaml -o src/handlers
```

This writes the files you own, once:

- `src/handlers/mod.rs`: `App` (your service state), `router(app)`, and `impl Security` if the spec has security schemes.
- `src/handlers/<tag>.rs`: `impl <Tag>Api for App`, with a stub for every operation in that tag.
- `AGENTS.md` and `CLAUDE.md`: instructions for coding agents.

Add `pub mod handlers;` next to `pub mod api;`.

Every stub answers `501 Not Implemented`, so the server compiles and runs before you write any logic. The trait requires every method, so when the spec later adds an operation, `cargo build` points at it.

## 3. Fill in a handler

```rust
impl TodosApi for App {
    type Error = rt::Error;

    async fn read(&self, _ctx: Ctx, request: ReadRequest) -> Result<ReadResponse, Self::Error> {
        Ok(match self.db.find(request.id).await? {
            Some(todo) => ReadResponse::ok(todo),
            None => ReadResponse::not_found(NotFound { message: "no such todo".into() }),
        })
    }
}
```

`request.id` is already an `i64` that passed the spec's checks. `ReadResponse` only has the variants the spec defines, so a successful response with an undocumented status doesn't compile. See [Implementing the API](implementing.md).

## 4. Serve it

### With Axum

```rust
// src/main.rs
#[tokio::main]
async fn main() -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(listener, my_crate::handlers::router(my_crate::handlers::App::default())).await
}
```

### Inside Laravel for Rust

[Laravel for Rust](https://github.com/laravel/rust) is built on Axum, so the generated router mounts with one route. Laravel keeps its middleware and pages; crabspec owns everything under `/api`:

```rust
use laravel::prelude::*;
use tower::ServiceExt;

fn api(route: &mut Router) {
    let api = axum::Router::new().nest("/api", handlers::router(handlers::App::default()));
    route.any("/{*path}", move |request: axum::extract::Request| {
        let api = api.clone();
        async move { api.oneshot(request).await.unwrap_or_else(|never| match never {}) }
    });
}

// in your Application::configure():  .with_routing(|routing, _| { routing.api(api); })
```

Add `tower = { version = "0.5", features = ["util"] }` for `oneshot`. The complete, tested app is [`examples/laravel`](../examples/laravel); see also [Frameworks](frameworks.md).

## 5. When the spec changes

```sh
crabspec generate openapi.yaml -o src/api --module   # rewrites the generated module
crabspec scaffold openapi.yaml -o src/handlers       # creates new tag files, lists new methods
cargo build                                          # points at every signature that changed
```

In CI, `crabspec check src/api` (or `crabspec generate ... --check`) fails when the generated code is stale. See [Project layout and regeneration](layout.md).

## Next

- The [tutorial](tutorial.md) continues with authentication, a merge-patch `PATCH`, errors in your own shape and the generated client, on a tested example.
- [Recipes](recipes.md): serve the spec and an API reference, tracing, client retries, mock servers and fuzzing.
