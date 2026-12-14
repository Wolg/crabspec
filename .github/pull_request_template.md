<!-- Thanks! A few things that keep review quick: -->

**What and why:**

- [ ] `cargo fmt -p crabspec --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
- [ ] Generated examples are regenerated if the output changed (`examples_are_up_to_date` tells you how)
- [ ] Docs in `docs/` updated if behaviour changed
