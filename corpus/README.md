# Real-world spec corpus

Data source: [APIs.guru](https://apis.guru) `https://api.apis.guru/v2/list.json`, fetched 2026-12-14.
Only each API's preferred version is used. OpenAPI 3.x specs are run; Swagger 2.0 specs are counted as
"not supported (Swagger 2.0)". Spec files are NOT committed (licenses vary); `manifest.jsonl` lists ids and status only.

## Reproduce

    cargo build --release
    mkdir -p /tmp/corpus/specs && curl -o /tmp/corpus/list.json https://api.apis.guru/v2/list.json
    python3 -I corpus/fetch_apisguru.py /tmp/corpus/list.json /tmp/corpus/specs corpus/manifest.jsonl
    corpus/run.sh /tmp/corpus/specs --manifest corpus/manifest.jsonl     # writes results.jsonl, STATS.md
    python3 -I corpus/compile_sample.py /tmp/corpus/specs corpus/results.jsonl /tmp/corpus/work \
        --n 40 --seed 1 --out corpus/compile_results.jsonl              # cargo check, one crate at a time

Statuses: ok (exit 0; warning count recorded), rejected (non-zero exit, error message, no panic),
crash (`panicked at` in stderr or killed by signal), timeout (60 s per spec, no memory cap: macOS does not enforce `ulimit -v`).
Run one cargo command at a time on small machines (`CARGO_BUILD_JOBS=2`). Note that the live APIs.guru list changes over time.
