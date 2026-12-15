# Command line

## `crabspec generate`

```
crabspec generate <SPEC> -o <OUT> [--module] [--name <NAME>] [--format-types <LIST>] [--client | --client-only] [--check]
```

Generates the server (and, with `--client`, a client; with `--client-only`, only a client) from an OpenAPI 3.0/3.1 document (YAML or JSON).

| Option | |
|---|---|
| `<SPEC>` | The OpenAPI file. For TypeSpec, the file `tsp compile` emits. |
| `-o, --out <OUT>` | Output directory. |
| `--module` | Write a module (`mod.rs` and friends) to embed in an existing crate. Without it, crabspec writes a whole crate with its own `Cargo.toml`. |
| `--name <NAME>` | Crate name for a whole crate. Defaults to the output directory's name. |
| `--format-types <LIST>` | String formats to generate as Rust types instead of validated `String`s, comma-separated: `chrono` or `time` (`date-time`, `date`), `uuid`, `ip` (`ipv4`, `ipv6` as `std::net` types), `bytes` (`byte` as `Vec<u8>`). Your crate needs the chosen crates; see [Types](types.md#string-formats). Off by default. |
| `--client` | Also generate `client/`: a typed async client built on `reqwest` that sends the server's `*Request` types and returns its `*Response` enums. A whole crate gets `reqwest` in its `Cargo.toml`; in module mode crabspec prints the line to add. Off by default. See [The generated client](client.md). |
| `--client-only` | Generate only the client: `client/` (with the `*Request` and `*Response` types), `models/` and `rt.rs`, without `server/` and without `axum`. A whole crate gets `reqwest`, `http` and `bytes` in its `Cargo.toml`; in module mode crabspec prints the lines to add. Can't be combined with `--client`. See [Client only](client.md#client-only). |
| `--check` | Write nothing; fail if the generated code is stale. For CI. Pass the same options as when generating (`--module`, `--name`, `--format-types`, `--client`, `--client-only`): with different ones the code counts as stale, and crabspec says which `--format-types` the code on disk was generated with. |

Warnings (patterns that can't be enforced, unsupported schemes, ambiguous unions) are printed and also listed in the generated `AGENTS.md`. The command that generated the code is recorded there too, with its options; `--format-types` is also recorded at the top of the generated `mod.rs` (or `lib.rs`).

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
