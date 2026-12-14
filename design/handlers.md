# crabspec handler generation: design

This design is based on reading `docs/{implementing,layout,agents,frameworks,cli,limitations}.md`, `src/{ir,lib,main,scaffold,emit_server,emit_models,ops,spec}.rs`, `src/runtime/rt.rs` and the Paymenter port (`examples/paymenter/src/handlers/invoices.rs`). That port is the hand-written version of what the CRUD generators should produce: filters, sort, include, pagination and JSON:API envelopes on an in-memory store.

---

## 0. Summary of decisions

| Question | Decision |
|---|---|
| Where annotations live | Both places, layered. `x-crabspec-handler` in the spec is the default; `crabspec.handlers.yaml` keyed by operationId overrides it per operation. **Only the manifest can declare and authorize generators.** |
| What core knows about the payload | Nothing. It is passed through to the generator, which validates it. Core only reads `generator` and `mode`. |
| Where generated code goes | One output directory per generator, separate from `src/api/` (e.g. `src/crud/`), with the same `@generated` marker, stale-file and `--check` rules. `src/api/` stays the pure contract. |
| Entry-point contract | Core sets the entry path of every operation (`<out_module>::<tag_module>::<method>`) and the signature shape. The generator must define it or fail with an error. It cannot skip an operation silently. |
| Generated signature | `pub async fn index<S, A>(app: &S, ctx: rt::Ctx<A>, request: XRequest) -> Result<XResponse, <S as XApi>::Error> where S: XApi + <generator's dependency traits>, <S as XApi>::Error: From<rt::Error>` |
| User-owned delegate | `crate::crud::invoices::index(self, ctx, request).await`. Scaffold writes it once. Replacing the body makes the operation custom. |
| Protocol | `crabspec.handlers/v1` JSON on stdin and a JSON response on stdout, after a `describe` handshake. Ships as `v1alpha` until the Laravel generator has proven it. |
| Built-in generator | Yes: `memory`. It is small, runs in-process but through the serialized v1 types, and serves as the conformance test, the example backend and the template for third-party generators. |
| CLI | New `crabspec handlers` subcommand (plus `handlers plan` and `handlers list`). `crabspec scaffold --handlers <manifest>` writes delegates. |

---

## 1. `HandlerPlanV1` schema

### 1.1 Principles

- **Built from the IR but not the IR.** Everything is resolved to what a generator needs to emit code: Rust idents, full Rust type paths, constructor and setter names. A generator should never re-derive crabspec's naming rules (`filter[status]` → `filter_status`, `Option` vs `rt::Presence`, `with_<header>_for_<response>`, raw idents like `r#type`).
- **Structured types plus a rendered string.** Every type comes as `type` (structured, for logic such as "is this filterable") and `rust_type` (exact tokens to paste, already wrapped in `Option`, `rt::Presence` or `Box`).
- **Wire names are the keys that annotations use.** Payloads refer to `filter[status]` or schema property names, never to Rust idents, so annotations survive changes to crabspec's naming.
- **Deterministic.** The order is the spec's order (IndexMap and `preserve_order` are already in use), so the same spec gives the same bytes.

### 1.2 Request (crabspec → generator)

```jsonc
{
  "protocol": "crabspec.handlers/v1",
  "crabspec": { "version": "0.2.0", "runtime": 1 },   // `runtime`: version of rt.rs's public API
  "generator": {
    "alias": "crud",                       // the name in the manifest
    "options": { "pagination_default": 15 }// manifest `generators.crud.options`, opaque
  },
  "crate": {
    "api_path": "crate::api",              // generated contract module
    "out_path": "crate::crud",             // module this generator's files form
    "out_dir": "src/crud",                 // informative; output paths are relative to it
    "handlers_path": "crate::handlers"     // user-owned module (for docs only)
  },
  "api": { "title": "Paymenter admin API", "version": "1.0.0" },
  "security": {
    "schemes": [ { "name": "http", "kind": "bearer", "method": "http" } ],
    "principal": "<S as crate::api::server::Security>::Principal"
  },
  "operations": [ /* only operations assigned to this generator, see 1.3 */ ],
  "all_operations": [                       // short index of every operation, for links and cross-refs
    { "operation_id": "v1.admin.invoices.show", "method": "GET", "path": "/v1/admin/invoices/{invoice}",
      "trait": "InvoicesApi", "method_name": "show" }
  ],
  "models": { /* every model, see 1.4 */ },
  "spec": null                              // the raw normalized OpenAPI document, only if `describe` asked for it
}
```

### 1.3 Operation

```jsonc
{
  "operation_id": "v1.admin.invoices.index",
  "spec_pointer": "/paths/~1v1~1admin~1invoices/get",   // for diagnostics
  "tag": "Invoices",
  "doc": "Paginated set of InvoiceResource",
  "http": { "method": "GET", "path": "/v1/admin/invoices", "route": "/v1/admin/invoices" },
  "trait": {
    "name": "InvoicesApi",
    "path": "crate::api::server::InvoicesApi",
    "module": "invoices"                    // tag module (emit_server::tag_modules)
  },
  "method": { "name": "index", "ident": "index" },   // ident may be `r#type`
  "entry": {                                // where core expects the generated function
    "file": "invoices.rs",
    "function": "index",
    "path": "crate::crud::invoices::index"
  },
  "auth": {
    "ctx": "required",                      // "none" | "required" | "optional"
    "ctx_type": "rt::Ctx<{principal}>",     // as the trait declares it
    "alternatives": [ [ { "scheme": "http", "scopes": [] } ] ],
    "anonymous": false
  },
  "request": {
    "type": "crate::api::server::InvoicesIndexRequest",
    "params": [
      { "name": "filter[status]", "in": "query", "field": "filter_status",
        "type": { "kind": "string" }, "rust_type": "Option<String>",
        "required": false, "default": null, "explode": true,
        "constraints": {}, "doc": null },
      { "name": "per_page", "in": "query", "field": "per_page",
        "type": { "kind": "integer", "bits": 64 }, "rust_type": "i64",
        "required": false, "default": 15, "explode": true,
        "constraints": { "minimum": 1, "maximum": 100 } },
      { "name": "invoice", "in": "path", "field": "invoice",
        "type": { "kind": "integer", "bits": 64 }, "rust_type": "i64", "required": true }
    ],
    "body": null    // or { "field": "body", "content_type": "application/json", "required": true,
                    //      "type": {"kind":"model","name":"InvoicesStoreBody"}, "rust_type": "crate::api::models::InvoicesStoreBody" }
                    // raw bodies: { "content_type": "multipart/form-data", "raw": true, "rust_type": "axum::body::Bytes" }
  },
  "response": {
    "type": "crate::api::server::InvoicesIndexResponse",
    "variants": [
      { "variant": "Ok", "status": { "code": 200 },
        "constructor": { "name": "ok", "args": ["body"] },        // in call order: "status", "body", then required header fields
        "body": { "content_type": "application/json",
                  "type": { "kind": "model", "name": "InvoicesIndexOkBody" },
                  "rust_type": "crate::api::models::InvoicesIndexOkBody" },
        "headers": [] },
      { "variant": "Created", "status": { "code": 201 },
        "constructor": { "name": "created", "args": ["body"] },
        "body": { "...": "..." },
        "headers": [ { "name": "Location", "field": "location", "type": {"kind":"string"},
                       "rust_type": "String", "required": false, "setter": "with_location" } ] },
      { "variant": "ClientError", "status": { "range": 4 },
        "constructor": { "name": "client_error", "args": ["status", "body"] } },
      { "variant": "Other", "status": "default", "constructor": { "name": "other", "args": ["status", "body"] } }
    ]
  },
  "extensions": { "x-laravel-route": "admin.invoices.index" },   // every x-* on the operation, verbatim
  "handler": {                                // the resolved annotation (section 2)
    "generator": "crud",
    "mode": "generated",
    "source": "manifest",                     // "spec" | "manifest"
    "config": { "kind": "index", "model": "Invoice", "filters": { "...": "..." } }   // opaque to core
  }
}
```

### 1.4 Models

```jsonc
"models": {
  "Todo": {
    "path": "crate::api::models::Todo", "doc": null, "kind": "struct",
    "fields": [
      { "name": "id", "field": "id", "type": {"kind":"integer","bits":64}, "rust_type": "i64",
        "required": true, "nullable": false, "boxed": false, "default": null, "constraints": {} },
      { "name": "due_at", "field": "due_at", "type": {"kind":"string","formats":["date-time"]},
        "rust_type": "crate::api::rt::Presence<String>", "required": false, "nullable": true }
    ],
    "additional": null, "closed": false, "extensions": {}
  },
  "Status":  { "kind": "string_enum", "variants": [ { "value": "paid", "variant": "Paid" } ] },
  "Level":   { "kind": "int_enum",    "variants": [ { "value": 1, "variant": "Low" } ] },
  "Pet":     { "kind": "tagged_union", "tag": "kind",
               "variants": [ { "value": "cat", "variant": "Cat", "model": "Cat", "boxed": false } ] },
  "IdOrName":{ "kind": "untagged_union", "variants": [ { "variant": "I64", "type": {"kind":"integer","bits":64} } ] },
  "Kind":    { "kind": "const", "value": "cat" },
  "Ids":     { "kind": "alias", "type": { "kind": "array", "items": {"kind":"integer","bits":64} } },
  "Tree":    { "kind": "newtype", "type": { "...": "..." } }
}
```

There is one entry per `ir::ModelKind`. Types use `{"kind": "string"|"bool"|"integer"(bits)|"number"(bits)|"json"|"model"(name)|"array"(items)|"map"(values)}`. Formats are copied from `Constraints.formats` onto `string`.

**Prerequisite:** the IR does not keep `x-*` extensions today. `src/ops.rs::lower_operations` must keep the operation's `x-*` map (new field `ir::Operation::extensions: IndexMap<String, Value>` plus `spec_pointer`), and `src/lower.rs` the same for models.

### 1.5 Response (generator → crabspec)

```jsonc
{
  "protocol": "crabspec.handlers/v1",
  "files": [
    { "path": "mod.rs",      "contents": "pub mod invoices;\npub use store::*;\nmod store;\n" },
    { "path": "invoices.rs", "contents": "use crate::api::{models, rt, server::*}; ..." },
    { "path": "AGENTS.md",   "contents": "..." }   // optional; core adds its own section
  ],
  "diagnostics": [
    { "severity": "error",   "operation_id": "v1.admin.invoices.index",
      "pointer": "/filters/status/column", "message": "model `Invoice` has no field `state`" },
    { "severity": "warning", "operation_id": "v1.admin.invoices.index",
      "message": "include `userExists` has no relation; ignored" }
  ],
  "setup": [   // one-time user code the generated functions need; printed and listed in AGENTS.md
    { "message": "Let the handlers reach the store",
      "code": "impl crate::crud::HasMemoryStore for App { fn memory_store(&self) -> &crate::crud::MemoryStore { &self.store } }" }
  ],
  "dependencies": [ { "crate": "sqlx", "version": "0.8", "features": ["postgres"] } ]   // advisory
}
```

What core does with the response:
1. Any `error` diagnostic fails the run, and nothing is written.
2. Paths must be relative and normalized, with no `..`, no absolute paths, no symlink escape. Only `.rs` and `.md` files are accepted.
3. Every `.rs` file must parse with `syn::parse_file`. Core reformats it with prettyplease (as `lib.rs::format_tokens` does) so `--check` doesn't depend on the generator's formatting.
4. For every operation in the request, `entry.file` must contain a `pub fn`/`pub async fn` named `entry.function`. This is checked with `syn`. A missing entry is an error: "generator `crud` didn't produce `invoices::index`".
5. Core prepends its own header, `// @generated by crabspec handlers (crud). Do not edit: ...`. Generators never write markers.

### 1.6 Versioning and compatibility

- The `protocol` string is `crabspec.handlers/v<N>`. It ships as `crabspec.handlers/v1alpha` until the Laravel generator has round-tripped the Paymenter port; then it is frozen as `v1`.
- **Within v1 (additive only):** new optional fields; new values in open enums (`type.kind`, `model.kind`, `status`, `auth.ctx`). Generators **must** ignore unknown fields. A generator that meets an unknown kind **in an operation it was asked to generate** must emit an `error` diagnostic, not crash or guess. Core never removes or renames a field, or changes its meaning, within v1.
- **v2** is needed for any removal, rename or change of meaning, including a change to the entry signature contract in 4.1.
- **Negotiation:** `crabspec-gen-x describe` returns `{"name","version","protocols":["crabspec.handlers/v1"],"kinds":[...],"wants":["spec"]?,"config_schema":{...}?}`. Core picks the highest protocol both sides support and fails clearly if there is none.
- `crabspec.runtime` versions the generated `rt`/server API that generator code calls (constructors, `rt::Presence`, `rt::Error::new`). Generators may refuse a runtime they don't know.
- A JSON Schema for the plan is published as `schema/handler-plan-v1.json`. The Rust types go in a small crate `crabspec-plugin` (workspace member `crates/crabspec-plugin`) that core itself uses, so the types can't drift.

---

## 2. Annotation and manifest format

### 2.1 Recommendation: both, layered, with the manifest in charge

- **Manifest (`crabspec.handlers.yaml`, primary).** Real specs are often not the user's to edit. Paymenter's spec is regenerated nightly by Scramble, and annotations in it would be wiped. The Laravel importer also needs a file it can write without touching the spec. The manifest is also the only place a generator can be authorized (section 3.4).
- **Spec annotation (`x-crabspec-handler`, convenience).** Good for TypeSpec-first users (`@extension("x-crabspec-handler", #{ generator: "crud", kind: "show", model: "Todo" })`), and it keeps the annotation next to the operation.
- **Layering rule:** a manifest entry for an operation **replaces** the spec annotation completely; payloads are not deep-merged. `crabspec handlers` prints a note for each operation where this happens. An annotation from the spec whose `generator` isn't declared in the manifest is an error, and nothing runs.

### 2.2 Spec annotation

```yaml
paths:
  /todos/{id}:
    get:
      operationId: Todos_read
      x-crabspec-handler:
        generator: memory        # alias declared in the manifest
        kind: show               # everything except generator/mode is opaque config
        model: Todo
```

### 2.3 Manifest

```yaml
version: 1
spec: openapi.json                 # default SPEC for `crabspec handlers`
api: crate::api                    # same as scaffold --api

generators:
  crud:
    command: crabspec-gen-laravel  # bare name → PATH; or ./tools/gen (relative to this file); never a shell string
    args: []
    version: ">=0.3, <0.4"         # checked against `describe`
    out: src/crud
    module: crate::crud
    options: { connection: default }
  memory:
    builtin: memory
    out: src/memory
    module: crate::memory

operations:
  v1.admin.invoices.index:
    generator: crud
    kind: index
    model: Invoice
    resource: InvoiceResource
    filters:
      id:            { param: "filter[id]", op: in }
      status:        { param: "filter[status]", op: in }
      currency_code: { param: "filter[currency_code]" }
    sorts:   { param: sort, allowed: [id, created_at, updated_at, currency_code], default: id }
    includes:
      param: include
      allowed: { items: { relation: items }, user: { relation: user } }
    pagination: { style: page, page: page, per_page: per_page }
    policy: viewAny
  v1.admin.invoices.show:    { generator: crud, kind: show, model: Invoice, resource: InvoiceResource, policy: view }
  v1.admin.invoices.store:   { generator: crud, kind: store, model: Invoice, policy: create }
  v1.admin.invoices.update:  { generator: crud, kind: update, model: Invoice, policy: update }
  v1.admin.invoices.destroy: { generator: crud, kind: destroy, model: Invoice, policy: delete }
  v1.admin.invoices.export:  { mode: custom }   # overrides a spec annotation; scaffold writes a stub
```

- **Reserved keys** read by core: `generator` and `mode` (`generated` by default, or `custom`). Everything else is `handler.config` in the plan.
- **Operation keys** are `operationId`, or `"get /todos"` when there is none (the same fallback as `ops.rs`). An unknown operation id is an error, which catches typos and operations renamed in the spec.
- **Operation modes:**
  - **generated:** an annotation exists and mode is the default.
  - **custom:** an annotation exists but no function is generated. Scaffold writes a 501 stub that cites the annotation.
  - **stub:** there is no annotation (today's behavior).
- **Phase 4: `resources:` shorthand.** One block that expands to five operation entries sharing `model`, `resource` and `policy`, which maps naturally onto Laravel's `apiResource`.

### 2.4 Shared CRUD vocabulary (convention, not enforced by core)

`docs/handlers-crud.md` documents a recommended payload shape for `kind ∈ {index, show, store, update, destroy}`:
- `model`
- `key` (the path param, default the only path param)
- `filters` (`param`, `op ∈ eq|in|like|gte|lte`, `column`)
- `sorts` (`param`, `allowed`, `default`; `-field` means descending)
- `includes`
- `pagination` (`style: page|offset|cursor`, param names, `default`, `max`)
- `policy`
- `resource`

Generators may extend it. Keeping one vocabulary lets a manifest move from `memory` to `laravel` (or a future `sqlx` generator) with few edits.

---

## 3. Generator protocol and CLI

### 3.1 Commands

```
crabspec handlers [SPEC] [--manifest crabspec.handlers.yaml] [--check] [--only <alias>]
crabspec handlers plan [SPEC] --generator <alias> [--manifest ...]   # prints the plan JSON (for generator authors and debugging)
crabspec handlers list [--manifest ...]                              # aliases, resolved binary paths, describe output, assigned operations
crabspec scaffold SPEC -o src/handlers [--api ...] [--handlers crabspec.handlers.yaml]
```

`handlers` is a separate subcommand rather than a `generate` flag, so that `generate` never runs external code. A later `generate --handlers <manifest>` could run both.

The `handlers` flow:
1. Load the spec and lower it (`lib.rs::lower`).
2. Load the manifest and resolve annotations (new `src/manifest.rs`).
3. Group operations by generator.
4. For each generator: build the plan (new `src/plan.rs`), call `describe`, then `generate`, and validate the response (`src/plugin.rs`).
5. Write, check and remove stale files in its `out` directory.
6. Scan `src/handlers` for delegates that point at entries no longer generated (3.5).

### 3.2 Process contract (like protoc plugins)

- `<cmd> describe` writes describe JSON to stdout.
- `<cmd> generate` reads the request JSON on stdin and writes the response JSON on stdout.
- stderr is forwarded, prefixed with `[crud] `.
- The generator must exit 0 whenever it produced a response, including one that reports errors as diagnostics. A non-zero exit or unparsable output is a hard error, reported with the stderr tail.
- Limits: a timeout (default 120 s, set by `generators.x.timeout`) and a stdout cap (64 MiB).
- The working directory is the manifest's directory. Arguments come from `args` only. No shell.
- **Determinism is required:** the same request must give the same files. The test suite runs the built-in generator twice and compares the output; authors are told to do the same.

### 3.3 Built-in vs external

- `builtin: memory` resolves to `crabspec::handlers::memory::generate(&PlanV1) -> ResponseV1`, run **in-process but through `serde_json::to_string` and `from_str`** of the v1 types. This keeps the schema honest.
- A hidden `crabspec __builtin-generator memory` runs the same code as a subprocess, so the process path is covered by `tests/cli.rs` without shipping an extra binary.
- External generators come from `command` (bare name → PATH, which on Windows means `PATHEXT`), or a path relative to the manifest. If `command` is omitted it defaults to `crabspec-gen-<alias>`.

### 3.4 Security

1. **Nothing in the spec can cause execution.** `x-crabspec-handler.generator` is only an alias, and it must match a `generators:` entry in the local manifest. A vendor spec carrying annotations generates nothing until you declare those generators yourself.
2. A manifest is opt-in: `crabspec handlers` with no manifest does nothing, and `scaffold` without `--handlers` behaves exactly as it does today.
3. Before running a generator, core prints `running crud: /usr/local/bin/crabspec-gen-laravel 0.3.1 (12 operations)`.
4. `version` constraints catch binaries that change underneath you. For locked CI, `command` may name an absolute or project-relative path.
5. There is no shell, no environment injection, and output paths are sanitized (1.5).
6. A generator is code you chose to run, at the trust level of a `build.rs`. The docs say so, and `docs/security.md` gets a section.
7. Spec strings are data. Generators must emit them as string literals or doc comments, never as tokens. Core's `syn` parse catches broken output, not malicious output.

### 3.5 Files, ownership, `--check`

- Each generator owns `out` (e.g. `src/crud/`). The rules are the same as for `src/api/`, so the marker, stale and check functions in `src/main.rs` (`write_files`, `stale_files`, `check_files`, `starts_with_header`) are generalized. `stale_files` currently hard-codes `models/` and `server/`; it should take an "owned dir" description: a recursive walk that only deletes files starting with the header.
- `out` must not overlap `src/api`, the handlers directory or another generator's `out`. Overlap is an error.
- `--check` **runs the generators.** CI therefore needs the generator binary installed. It fails on missing or stale files, on leftovers, and on an `error` diagnostic.
- Core appends an `AGENTS.md` section listing each operation's generator, `kind` and entry path, and explaining how to customize one (4.5).
- Diagnostics print as `error[crud] v1.admin.invoices.index (crabspec.handlers.yaml: operations.v1.admin.invoices.index/filters/status/column): model Invoice has no field state`. The manifest location comes from `source` plus `pointer`; for spec annotations, `spec_pointer` + `/x-crabspec-handler` + `pointer`.
- **Delegate drift check** (only reports, never edits): `handlers` and `scaffold` parse `src/handlers/*.rs` with `syn` and find paths into `out_path`. If an operation now has an entry but its method still matches the scaffold stub (`rt::NotImplemented`), they say so. If a method delegates to an entry that is no longer generated, they say so: "`invoices.rs` `export` calls `crate::crud::invoices::export`, which `crud` no longer generates (mode: custom); write it by hand". This reuses `implemented_methods` in `main.rs`.

---

## 4. How generated code plugs in

### 4.1 Signature contract (owned by core and fixed by the protocol version)

```rust
pub async fn index<S, A>(
    app: &S,
    ctx: crate::api::rt::Ctx<A>,
    request: crate::api::server::InvoicesIndexRequest,
) -> Result<crate::api::server::InvoicesIndexResponse, <S as crate::api::server::InvoicesApi>::Error>
where
    S: crate::api::server::InvoicesApi + /* generator-chosen dependency traits */,
    <S as crate::api::server::InvoicesApi>::Error: From<crate::api::rt::Error>,
    A: Send + /* e.g. Policy bound */,
```

- **The error type is the trait's own `Error`.** The delegate needs no conversion and triggers no clippy lint (`needless_question_mark` or `useless_conversion`). With the default `rt::Error` the bound holds; a custom error type needs `From<rt::Error>`, which is documented. Generator-specific errors, such as ORM errors, are mapped through `rt::Error`'s blanket `From<E: std::error::Error>` or through extra bounds the generator adds.
- **`ctx: Ctx<A>` is generic.** The same function works for `Ctx`, `Ctx<Principal>` and `Ctx<Option<Principal>>`. Policy-aware generators bound `A` themselves, for example `S: InvoicePolicy<A>`.
- **Dependencies go through traits on `S`, chosen by the generator.** Core doesn't care which. Typical shapes:
  - `memory`: `S: HasMemoryStore` (one method, `fn memory_store(&self) -> &MemoryStore`).
  - Laravel: `S: HasDatabase`, or nothing if Laravel for Rust exposes a global connection, plus `S: InvoicePolicy<A>`.
  - sqlx: `S: HasPool<Postgres>`.

  When the impl is missing, the compile error is clear ("`App` doesn't implement `HasMemoryStore`"), and the response's `setup` snippet says how to fix it.
- **The future must be `Send`**, because the trait returns `impl Future + Send`. Generators must not hold `!Send` guards across `.await`, and their dependency traits must return `Send` futures. This goes in the generator author guide; generated test crates catch violations.

### 4.2 Delegate written by scaffold (user-owned `src/handlers/invoices.rs`)

```rust
impl InvoicesApi for App {
    type Error = rt::Error;

    /// `GET /v1/admin/invoices`
    ///
    /// Generated by `crud` (`index` of `Invoice`): `crate::crud::invoices::index`.
    /// Replace this body to write it by hand; call the generated function to wrap it.
    async fn index(&self, ctx: Ctx<Self::Principal>, request: InvoicesIndexRequest) -> Result<InvoicesIndexResponse, Self::Error> {
        crate::crud::invoices::index(self, ctx, request).await
    }

    /// `GET /v1/admin/invoices/export`
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn export(&self, ctx: Ctx<Self::Principal>, request: InvoicesExportRequest) -> Result<InvoicesExportResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("InvoicesApi::export").into())
    }
}
```

Trait methods stay required, so `src/api/server/*` does not change.

### 4.3 Scaffold changes (`src/scaffold.rs`, `src/lib.rs::scaffold`, `src/main.rs::scaffold_files`)

- `ScaffoldOptions` gains `delegates: IndexMap<String /*operation_id*/, Delegate { path: String, generator: String, summary: String }>`. It is computed from the manifest alone, **without running generators**, because core sets entry paths (1.3).
- In `scaffold::files`, the per-method `quote!` picks the delegate body or the stub body. The scaffold's `AGENTS.md` (`scaffold::agent_files`) gains a paragraph on delegates and customizing.
- `ScaffoldFile` gains per-method `delegate: Option<String>`, so `scaffold_files` can report existing files whose stubs could now delegate (the drift check in 3.5).
- **Opt-in later (phase 2):** `crabspec scaffold --adopt-generated` rewrites a method body only when its tokens are identical to the stub scaffold would have written (compared with `syn` and `quote`). It never touches edited code, and it is the one narrowly scoped exception to "never modifies an existing file". The default stays report-only.

### 4.4 Regeneration when annotations change

| Change | Effect |
|---|---|
| Config changes (new filter, new sort) | The function body in `src/crud/` changes; the delegate is untouched. |
| `kind`/`model` changes | Same as above. |
| Operation renamed in the spec | Manifest key unknown → error until the manifest is updated. |
| Annotation removed, or `mode: custom` | The entry function disappears, so the delegate fails to compile. `handlers` and `scaffold` print the drift message naming the file and method. Breaking explicitly is intended. |
| Tag or method renamed (new entry path) | Old file removed as stale, delegate fails to compile, drift message printed. |
| Operation added with an annotation | The function is generated. `scaffold` lists the method as missing, and the message includes the exact delegate line to paste. |

### 4.5 Switching an operation to custom

1. Edit the delegate body; that's all. The generated function stays and can be called as a building block (filter, then post-process). The generated module is `#[allow(dead_code)]`, like `api/`.
2. To also stop generating it, set `mode: custom` in the manifest. This is needed when the generator can no longer handle the annotation, or to keep the build free of unused generated code.

---

## 5. Reference generator: `memory` (recommended)

It is worth shipping because it:
- is the conformance test of `HandlerPlanV1` and the process protocol;
- powers runnable examples and tests without a database (it can replace `examples/paymenter/src/handlers/store.rs` for simple resources and back the `examples/laravel` Todo app);
- shows third-party authors what a generator looks like.

It is kept small:
- **Kinds:** `index`, `show`, `store`, `update`, `destroy`.
- **Storage:** stores the spec's response model directly (`models::Todo`) in `MemoryStore { todos: Table<models::Todo> }` (`RwLock<IndexMap<Key, T>>`), generated in `src/memory/mod.rs`. The key is the `key` path param; integer keys come from a counter, and string keys must be supplied by the body.
- **store/update:** copy body fields to the model by name. A required model field that is missing from the body and has no default is a generation-time error diagnostic. Partial updates use `Option` and `rt::Presence::patch`.
- **index:**
  - Filters `eq`/`in` (comma list) on scalar fields, sorts on scalar fields with `-` for descending, and `page`/`per_page` or `limit`/`offset` pagination.
  - The response body may be `Vec<Model>`, or an object with one array-of-model field and optional others (set to `None`).
  - Anything else, such as JSON:API envelopes or `includes`, is an error diagnostic with a clear message. Those are for richer generators.
- **Not found:** uses the operation's `404` variant if its body can be built (all required fields are strings, for example `message`). Otherwise `Err(rt::Error::new(404, "not found").into())`.
- **Dependency:** `S: HasMemoryStore`, with the `setup` snippet. No `.await` while a lock is held, so futures are `Send`.

Example of generated output (Todo spec):

```rust
// @generated by crabspec handlers (memory). Do not edit: changes are overwritten on regeneration.
use crate::api::{models, rt, server::*};
use super::HasMemoryStore;

pub async fn read<S, A>(app: &S, ctx: rt::Ctx<A>, request: ReadRequest) -> Result<ReadResponse, <S as TodosApi>::Error>
where S: TodosApi + HasMemoryStore, <S as TodosApi>::Error: From<rt::Error>, A: Send {
    let _ = ctx;
    let found = app.memory_store().todos.get(&request.id);
    Ok(match found {
        Some(todo) => ReadResponse::ok(todo),
        None => ReadResponse::not_found(models::NotFound { message: format!("no Todo {}", request.id) }),
    })
}
```

It lives in `src/handlers_gen/memory.rs`. To avoid confusion with the user's `src/handlers/`, the whole new core module is better named `src/plugins/` or `src/handler_gen/`. It can use `quote!` internally and serialize to a string.

---

## 6. Phasing

**Phase 0: refactors with no behavior change.**
- Extract per-operation computed data into a shared "op shape" used by both emitters and the plan builder: request field types (`emit_server::param_ty`, `body_ty`), constructor names and argument order, setter names (`emit_server::response_constructors`'s uniqueness logic), model field shapes (`emit_models::field_def`'s Option/Presence/Box rules). Without this, the plan and the generated code can disagree.
- Generalize the owned-directory writer, stale and check logic in `src/main.rs`.
- Keep `x-*` extensions and spec pointers in the IR (`src/ir.rs`, `src/ops.rs`, `src/lower.rs`).

**Phase 1: smallest useful slice.**
- `HandlerPlanV1` types (`v1alpha`) in `crates/crabspec-plugin`, plus `src/plan.rs` (IR → plan).
- Manifest only (`src/manifest.rs`); `builtin` generators only.
- `crabspec handlers` (`--check`), `handlers plan`, `handlers list`.
- The `memory` generator.
- `scaffold --handlers` writing delegates, and the drift reporting.
- Tests: fixture specs in `tests/fixtures`; build-and-run tests of the generated crates (as the `examples/secured` and `examples/typespec-petstore` workspace members already do); determinism (generate twice).
- Docs: `docs/handlers.md`, plus updates to `layout.md`, `cli.md`, `agents.md` and `implementing.md`.

**Phase 2: external generators.**
- The process runner (`src/plugin.rs`) with `describe`/`generate`, limits, version constraints and the hidden builtin-as-process test path.
- `x-crabspec-handler` spec annotations with manifest override.
- Published JSON Schema plus the `crabspec-plugin` crate on crates.io, and a generator-author guide.
- `scaffold --adopt-generated`.

**Phase 3: Laravel layer, a separate optional project (`crabspec-laravel`).** Nothing Laravel-specific goes into core.
- `crabspec-gen-laravel`: ORM-backed CRUD on Laravel for Rust models, policies and JSON:API resources. It speaks v1.
- `crabspec-laravel import <php-app>`: reads Laravel routes, controllers, Spatie QueryBuilder `allowedFilters`/`allowedSorts`/`allowedIncludes`, FormRequests, Policies, Eloquent models and migrations, and writes the `operations:` (or `resources:`) section of `crabspec.handlers.yaml`, keyed by Scramble's operation ids. The importer could even be written in PHP, since the protocol is language-agnostic.
- Acceptance test: the Paymenter invoices handlers regenerated, with behavior equal to `examples/paymenter/src/handlers/invoices.rs`. Then freeze `crabspec.handlers/v1`.

**Phase 4:** the `resources:` shorthand, `generate --handlers` convenience, and more reference vocabularies.

---

## 7. Risks and open questions

1. **Domain-to-response mapping is the hard part, and it isn't core's problem, but it shapes the plan.** ORM generators must map a database row to `InvoicesIndexOkBody { data, links, meta, included }`. The plan provides full model shapes. The `resource` config (generated mappers vs user-written `From<&Invoice> for InvoiceResource`) is up to each generator. Proving this on Paymenter is why v1 stays alpha until then.
2. **The plan duplicates naming logic.** If it is computed separately from the emitters, it will drift. Phase 0's shared op shape is a requirement, plus a test that compiles a generated crate using every `rust_type`, `constructor` and `setter` from the plan.
3. **`Send` and the trait solver.** Generic `async fn` with `S: XApi + Deps` called from inside `impl XApi for App` should be fine, but `Send` inference through generic store traits fails confusingly. The memory generator and test crates should cover secured, optional-auth and unsecured operations.
4. **A custom error type needs `From<rt::Error>`.** Is that acceptable, or should the entry return `Result<_, rt::Error>` with the delegate written as `.await.map_err(Into::into)`? The recommendation is the former (no lint noise), documented.
5. **CI needs the generator binaries** for `--check`. One alternative is a lock file recording generator versions and output hashes, so `--check` can verify without running anything. Open.
6. **Large specs** (Stripe-scale) mean large plans. Should there be a `describe.wants: ["models:referenced"]` option to send only models reachable from the assigned operations? A full dump is fine for now.
7. **Manifest vs spec precedence:** replace or merge? The design says full replacement plus a printed note. Deep merge seems convenient but makes "what config is in effect" unclear, so `handlers plan` should always show the resolved payload.
8. **Several generators for one tag** produce entries in different modules, which works because entries are per operation. Do two generators need shared support code (e.g. a common pagination helper)? Each owns its own output for now.
9. **Multi-tag operations and ops with odd ids:** entries follow the first-tag module (`tag_modules`) and the method ident, so raw idents (`r#type`) must be handled (`method.ident`).
10. **Should generators get the raw spec?** It is optional through `wants: ["spec"]`. It's an escape hatch, but it couples generators to OpenAPI details crabspec normalizes, so the docs should discourage it.
11. **Generated code may need crates** (sqlx, laravel) that the user's `Cargo.toml` lacks. They are only advisory `dependencies` printed by core. Should core ever edit `Cargo.toml`? Proposed: no.
12. **Generated code is regenerable but runs in production.** A generator upgrade changes behavior silently. Version constraints in the manifest and reviewing `src/crud/` diffs in PRs are the mitigation; the AGENTS.md section should tell agents to review generated diffs, not edit them.
13. **Serde dependency in core:** crabspec only uses `serde_json::Value` today. The plan types need `serde` with `derive`; the manifest loads through `serde-saphyr` → `Value` → typed.

---

### Critical files for implementation
- /Users/stanislavchistenko/git/crabspec/src/scaffold.rs (delegate vs stub bodies, `ScaffoldOptions.delegates`, AGENTS.md text)
- /Users/stanislavchistenko/git/crabspec/src/main.rs (new `handlers` subcommand; generalize `write_files`/`stale_files`/`check_files`; delegate drift check via `implemented_methods`)
- /Users/stanislavchistenko/git/crabspec/src/emit_server.rs (extract shared op shape: `param_ty`, `body_ty`, `response_constructors` naming, `ctx_ty`, `tag_modules`, used by both the emitter and the new `src/plan.rs`)
- /Users/stanislavchistenko/git/crabspec/src/ir.rs and /Users/stanislavchistenko/git/crabspec/src/ops.rs (keep `x-*` extensions and spec pointers on operations and models)
- /Users/stanislavchistenko/git/crabspec/src/lib.rs (wire in the new modules `plan`, `manifest`, `plugin` and the builtin `memory` generator, and expose a `handlers()` entry beside `generate()` and `scaffold()`)
- /Users/stanislavchistenko/git/crabspec/src/emit_models.rs (`field_def`'s Option/Presence/Box rules, shared with the plan's `rust_type`)
---

## Codex review (approved architecture; required changes before implementation)

- Narrow Phase 1:
  - Keep:
    - shared emitted-shape helpers;
    - a manifest-only built-in `memory` generator;
    - `handlers --check`;
    - scaffold delegates;
    - one flat Todo resource end to end, including missing vs. null updates and diagnostics for unsupported shapes.
  - Defer:
    - the plugin crate and the public, versioned protocol;
    - `handlers list`;
    - full delegate-path analysis;
    - filters, sorts and includes;
    - more than one pagination style;
    - broad `x-*` preservation.
- Plan metadata: describe every emitted model shape, or reject the unsupported ones explicitly. Missing today: BoolConst, `has_tag_field`, untagged boxing, `additional_properties`, and `Presence` vs. `Option`.
- Names: compute them over the whole API before filtering by generator (`tag_modules` resolves collisions globally).
- Validation: checking with `syn` that a function exists does not establish the contract. Compiled fixtures covering secured, optional-auth and unsecured operations are required.
- Ownership: specify the semantics explicitly. Keep the existing marker behaviour, define generator-specific headers and the Markdown marker, and validate every generator's output before writing anything.
- `From<rt::Error>`: a requirement of each generator, not of the protocol. `rt::Error`'s blanket `From` impl yields 500. `Error::new` takes a `StatusCode`.
- `--check`: regenerating needs the generator binaries; accept that. Pin the generator artifact and version in CI.
- Precedence: a manifest entry replaces the spec annotation completely (`{mode: custom}` suppresses it). Resolve precedence before checking whether the generator is authorized, and show the effective config and where it came from.
- Never edit the user's `Cargo.toml`. Report the required setup: module declaration, store field, trait impl.
- Before freezing v1, the Laravel acceptance test needs a real database, a policy denial, JSON:API relationships, and context-aware or async resource adapters. Paymenter's mutex store does not prove ORM or policy integration.
- "Framework-agnostic" here means independent of Laravel; it is still Axum-specific by design.
