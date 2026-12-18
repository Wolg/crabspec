# Command line

## `crabspec generate`

```
crabspec generate <SPEC> -o <OUT> [--module] [--name <NAME>] [--format-types <LIST>] [--client | --client-only] [--check] [--strict] [--report <PATH>]
```

Generates the server (and, with `--client`, a client; with `--client-only`, only a client) from an OpenAPI 3.0/3.1 document (YAML or JSON).

| Option | |
|---|---|
| `<SPEC>` | The OpenAPI file. For TypeSpec, the file `tsp compile` emits. `$ref`s to other local files are followed, relative to the file that contains them; remote `$ref`s are never fetched. A `$ref` may point outside the spec's directory (`../..`, an absolute path, through a symlink): it is followed like any other, so every command that reads the spec (`generate`, `scaffold`, `handlers`) prints the other files it read, relative to the spec's directory. Absolute paths are never shown or written: they appear as `<absolute path>/name.yaml`. See [Specs split across files](recipes.md#specs-split-across-files). |
| `-o, --out <OUT>` | Output directory. |
| `--module` | Write a module (`mod.rs` and friends) to embed in an existing crate. Without it, crabspec writes a whole crate with its own `Cargo.toml`. |
| `--name <NAME>` | Crate name for a whole crate. Defaults to the output directory's name. |
| `--format-types <LIST>` | String formats to generate as Rust types instead of validated `String`s, comma-separated: `chrono` or `time` (`date-time`, `date`), `uuid`, `ip` (`ipv4`, `ipv6` as `std::net` types), `bytes` (`byte` as `Vec<u8>`). Your crate needs the chosen crates; see [Types](types.md#string-formats). Off by default. |
| `--client` | Also generate `client/`: a typed async client built on `reqwest` that sends the server's `*Request` types and returns its `*Response` enums. A whole crate gets `reqwest` in its `Cargo.toml`; in module mode crabspec prints the line to add. Off by default. See [The generated client](client.md). |
| `--client-only` | Generate only the client: `client/` (with the `*Request` and `*Response` types), `models/` and `rt.rs`, without `server/` and without `axum`. A whole crate gets `reqwest`, `http` and `bytes` in its `Cargo.toml`; in module mode crabspec prints the lines to add. Can't be combined with `--client`. See [Client only](client.md#client-only). |
| `--check` | Write nothing; fail if the generated code is stale. For CI. Pass the same options as when generating (`--module`, `--name`, `--format-types`, `--client`, `--client-only`): with different ones the code counts as stale, and crabspec says which `--format-types` the code on disk was generated with. |

| `--strict` | Fail (exit code 1) and write nothing if any diagnostic weakens the contract: an impact of `ignored-constraint`, `lost-type`, `rejects-valid-input` or `skipped-operation` (see [Diagnostics](#diagnostics)). Diagnostics with impact `other` (notes about the spec, dependencies to add in module mode) don't fail it. Works with `--check`: the strict check runs first. Not recorded in the generated `AGENTS.md`, so it doesn't make the code stale. |
| `--report <PATH>` | Write the diagnostics as JSON to `PATH` (`-` for stdout). Written before `--strict` and `--check` decide, so it is there when they fail. Not recorded in the generated `AGENTS.md`. |

Warnings (patterns that can't be enforced, unsupported schemes, ambiguous unions) are printed and also listed in the generated `AGENTS.md`. The command that generated the code is recorded there too, with its options; `--format-types` is also recorded at the top of the generated `mod.rs` (or `lib.rs`).

### Diagnostics

Each warning is a diagnostic with a stable `code`, the JSON Pointer of the place in the spec when crabspec knows it, and an `impact`. `--report` writes them as an array, in the order they are printed:

```json
[
  {
    "code": "external-ref",
    "pointer": "/paths/~1things/post/requestBody/content/application~1json/schema/$ref",
    "impact": "lost-type",
    "message": "#/paths/~1things/post/requestBody/content/application~1json/schema: `$ref: https://example.com/other.yaml#/components/schemas/Thing` points to a remote document, which crabspec doesn't fetch; the schema is typed as any JSON and not validated"
  }
]
```

`pointer` is `null` when crabspec doesn't know the place. For a problem in another file of a [spec split across files](recipes.md#specs-split-across-files), the entry has a `file` too (relative to the spec's directory, e.g. `schemas/pet.yaml`) and `pointer` is into that file; the message names it the same way (`schemas/pet.yaml#/properties/tags: ...`). Entries for the spec file itself have no `file`. The message is the text printed after `warning:`; don't parse it.

| `impact` | Meaning | Fails `--strict` |
|---|---|---|
| `ignored-constraint` | A constraint isn't checked: invalid input can get through. | yes |
| `lost-type` | A type is weakened, typically to `serde_json::Value` or raw bytes. | yes |
| `rejects-valid-input` | Input the spec allows is rejected (e.g. null items in an array). | yes |
| `skipped-operation` | An operation, callback or webhook isn't generated. | yes |
| `other` | Notes: spec mistakes crabspec works around, dependencies to add. | no |

Codes for references, callbacks and keywords:

| `code` | |
|---|---|
| `external-ref` | A remote `$ref` (`https://example.com/x.yaml#/...`), which crabspec never fetches: a schema becomes `serde_json::Value`; a parameter or header is skipped; a response or request body loses its content; a path item's operations aren't generated. Bundle the spec first: see [Recipes](recipes.md#specs-split-across-files). (A library caller using `crabspec::generate` with spec text, which has no file to resolve against, gets it for `$ref`s to local files too.) |
| `dangling-ref` | A `$ref` to a place that isn't in the document, to a file that doesn't exist, or to a place missing from an existing file (the message says which); handled like `external-ref`. |
| `callbacks-ignored` | An operation's `callbacks`: nothing is generated for them. |
| `webhooks-ignored` | The document's `webhooks`: nothing is generated for them. |
| `unsupported-keyword` | A schema keyword that changes what is valid but that crabspec doesn't implement: `not`, `if`/`then`/`else`, `dependentRequired`, `dependentSchemas`, `dependencies`, `prefixItems`, `additionalItems`, `unevaluatedItems`, `unevaluatedProperties` (next to `additionalProperties`; alone it is read as `additionalProperties`), `contains`, `minContains`, `maxContains`, `propertyNames`, `patternProperties`, `minProperties`, `maxProperties` (`ignored-constraint`), and `$dynamicRef`, `$recursiveRef` (`lost-type`). Annotations (`description`, `title`, `example`, `deprecated`, `x-*`, ...) aren't reported. |

The other codes: `pattern-unsupported`, `multiple-of-invalid`, `union-inline-members`, `union-untagged`, `union-duplicate-tag`, `oneof-ambiguous` (an untagged `oneOf` whose variants can match the same value; replaces `union-untagged` for that union), `allof-overlap` (an `allOf` member redefines a property and drops or loosens an earlier definition's constraint; a stricter redefinition is fine), `enum-integer-range` (an integer enum with values beyond `i64`: the type is kept, the enum isn't enforced) (`ignored-constraint`); `enum-null-only`, `enum-mixed-types`, `raw-request-body`, `responses-missing` (`lost-type`); `union-nullable-member`, `array-nullable-items` (nullable items of a parameter or response-header array; arrays in bodies support them since 0.4.0), `security-scheme-unsupported`, `security-scheme-unknown` (`rejects-valid-input`); `parameter-location-unsupported`, `response-key-unrecognised`, `response-header-invalid` (`ignored-constraint`); `path-segment-malformed`, `path-parameter-duplicate`, `path-segment-multiple-parameters`, `route-conflict`, `route-invalid` (`skipped-operation`); `enum-value-unmatchable`, `union-tag-mismatch`, `default-null-disallowed`, `default-unused`, `parameter-default-unused`, `head-response-body`, `path-parameter-not-required`, `deep-object-misplaced`, `path-fragment`, `path-parameter-not-in-path`, `path-parameter-missing`, `module-dependency` (`other`).

## `crabspec scaffold`

```
crabspec scaffold <SPEC> -o <OUT> [--api <PATH>] [--handlers <MANIFEST>]
```

Writes the handler files you own: `mod.rs`, one file per tag, `AGENTS.md` and `CLAUDE.md`.

| Option | |
|---|---|
| `<SPEC>` | The same spec passed to `generate`. |
| `-o, --out <OUT>` | Output directory, such as `src/handlers`. |
| `--api <PATH>` | Rust path to the generated module from this crate. Default: `crate::api`. |
| `--handlers <MANIFEST>` | A [handlers manifest](handlers.md): operations it assigns to a generator get a one-line delegate to the generated function instead of a stub, and a new `mod.rs` gets the generator's `App` field and trait impl. |

Existing files are never overwritten. If rustfmt is installed, new files are formatted with it.

## `crabspec handlers`

```
crabspec handlers [SPEC] [--manifest <MANIFEST>] [--check]
```

Generates handler bodies for the operations a [handlers manifest](handlers.md) assigns to a generator, into each generator's `out` directory.

| Option | |
|---|---|
| `[SPEC]` | The spec. Default: the manifest's `spec`, relative to the manifest. |
| `--manifest <MANIFEST>` | Default: `crabspec.handlers.yaml`. Output directories are relative to it. |
| `--check` | Write nothing; fail if a generated file is missing, differs, or would be removed. |

Every generator must succeed before anything is written. The command prints what your crate needs (the module declaration, the `App` field and trait impl); it never edits `Cargo.toml` or your files.

See [Project layout and regeneration](layout.md) for what each command writes and keeps.
