# Contributing

Thanks for helping. The most useful contribution is **a spec crabspec gets wrong**: open an issue with the "A spec crabspec gets wrong" template, ideally with the smallest piece of the spec that shows the problem.

## Development

```sh
cargo test --workspace                                # unit, CLI, fixture and example tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt -p crabspec --check                         # generated code is formatted by prettyplease, not rustfmt
```

- Fixture specs live in `tests/fixtures/`. Each one is generated, compiled and clippy-checked with `-D warnings`; add one for anything you fix.
- If your change alters generated output, the `examples_are_up_to_date` test fails and prints the command that regenerates the committed examples.
- `corpus/` runs crabspec over every OpenAPI 3.x spec in APIs.guru (`corpus/README.md`). It's slow-ish and needs network; run it for changes to parsing or lowering.
- On small machines, `CARGO_BUILD_JOBS=2` keeps memory in check.

## Pull requests

- Keep them focused; one change per PR.
- Say what changes for users, and update `docs/` when behaviour changes.
- CI must pass. Maintainers squash-merge.

By contributing you agree that your contributions are licensed under the MIT license, like the rest of the project. Please follow the [code of conduct](CODE_OF_CONDUCT.md).
