# Command line

## `crabspec generate`

```
crabspec generate <SPEC> -o <OUT> [--module] [--name <NAME>] [--format-types <LIST>] [--check]
```

Generates the server from an OpenAPI 3.0/3.1 document (YAML or JSON).

| Option | |
|---|---|
| `<SPEC>` | The OpenAPI file. For TypeSpec, the file `tsp compile` emits. |
| `-o, --out <OUT>` | Output directory. |
| `--module` | Write a module (`mod.rs` and friends) to embed in an existing crate. Without it, crabspec writes a whole crate with its own `Cargo.toml`. |
| `--name <NAME>` | Crate name for a whole crate. Defaults to the output directory's name. |
| `--format-types <LIST>` | String formats to generate as Rust types instead of validated `String`s, comma-separated: `chrono` or `time` (`date-time`, `date`), `uuid`, `ip` (`ipv4`, `ipv6` as `std::net` types), `bytes` (`byte` as `Vec<u8>`). Your crate needs the chosen crates; see [Types](types.md#string-formats). Off by default. |
| `--check` | Write nothing; fail if the generated code is stale. For CI. Pass the same options as when generating (`--module`, `--name`, `--format-types`): with different ones the code counts as stale, and crabspec says which `--format-types` the code on disk was generated with. |

Warnings (patterns that can't be enforced, unsupported schemes, ambiguous unions) are printed and also listed in the generated `AGENTS.md`. The command that generated the code is recorded there too, with its options; `--format-types` is also recorded at the top of the generated `mod.rs` (or `lib.rs`).

## `crabspec scaffold`

```
crabspec scaffold <SPEC> -o <OUT> [--api <PATH>]
```

Writes the handler files you own: `mod.rs`, one file per tag, `AGENTS.md` and `CLAUDE.md`.

| Option | |
|---|---|
| `<SPEC>` | The same spec passed to `generate`. |
| `-o, --out <OUT>` | Output directory, such as `src/handlers`. |
| `--api <PATH>` | Rust path to the generated module from this crate. Default: `crate::api`. |

Existing files are never overwritten. If rustfmt is installed, new files are formatted with it.

See [Project layout and regeneration](layout.md) for what each command writes and keeps.
