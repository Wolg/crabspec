# Laravel → Rust: the RealWorld API, ported with crabspec

**Work in progress.**

This repo takes a real Laravel API, [TheoMeunier/realworld-laravel](https://github.com/TheoMeunier/realworld-laravel) (Laravel 13, Postgres, JWT), and ports it to Rust in full with crabspec. The same HTTP test suite then checks both.

- `laravel/`: the original app (MIT, see `laravel/LICENSE`), pinned at the commit in `UPSTREAM_COMMIT`. Changes on top of it are in this repo's history: the RealWorld routes upstream gets wrong or leaves out, and [Scramble](https://scramble.dedoc.co) to export its OpenAPI spec.
- `rust/`: the port. crabspec generates the server from the Laravel app's spec: routing, validation, typed requests and responses. The handlers are written by hand on sqlx, against the same Postgres schema.
- `tests/hurl/`: the [RealWorld](https://github.com/gothinkster/realworld) API suite (MIT, see `tests/LICENSE-REALWORLD`). CI runs it against both apps.
