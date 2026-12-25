# Roadmap

What comes next, and what 1.0 means. Priorities follow what adopters hit: a spec that breaks crabspec, or a gap that blocks a migration, moves to the top. [Open an issue](https://github.com/Wolg/crabspec/issues) with the spec (or the smallest part of it that shows the problem).

## Next

- **Streaming uploads to the handler**: a multipart file handed over as a stream (to pass it to object storage without a temporary file), and the client sending a file from disk.
- **Typed event data**: OpenAPI 3.2's `itemSchema` for `text/event-stream`, so `rt::sse` and the client's `<method>_events` carry the spec's type.
- **Schema keywords still reported, not enforced**: `prefixItems`, `contains`, `patternProperties`, `if`/`then`/`else`, and `not`/`propertyNames` beyond the checked forms, in order of how often the [corpus](corpus/STATS.md) uses them.
- **Colliding keywords**: merge (rather than drop) the `additionalProperties`/`items` that `allOf` members, or a nullable union and its member, both define.
- **A benchmark on Linux**, on dedicated hardware, against tuned hand-written Axum and OpenAPI Generator's `rust-axum`, replacing the laptop numbers.

## Later

- Remote `$ref`s (fetched once, pinned in `crabspec.json`).
- Callbacks: a typed client for the requests a callback describes.
- Pagination helpers on the client, from link headers and cursor fields.

## 1.0 criteria

crabspec reaches 1.0 when all of these hold:

1. **Used in production** by at least three teams other than the author's, with their feedback in the issue tracker.
2. **Stable generated API for two minor releases**: the handler shape, the request and response types' names and fields, `rt::Error`, `Security` and the router functions don't change across two consecutive minor releases.
3. **The corpus stays clean**: every APIs.guru spec generates without a crash or an error, and a sample of at least 100 generated crates passes `cargo check` and `clippy -D warnings`.
4. **No known contract gap without a diagnostic**: everything the generated server doesn't enforce is reported when generating (today `allof-overlap` can stay silent).
5. **Documented upgrade path**: every breaking change since 0.6 has upgrade notes, and `crabspec diff` covers the spec changes that break generated code.

After 1.0, generated code changes only in a major release, except to fix a validation bug (accepting what the spec forbids), which is called out in the changelog.
