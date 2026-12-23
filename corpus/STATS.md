# Corpus statistics

> Run on 2026-12-14, before Swagger 2.0 support: the 1,008 Swagger 2.0 specs below weren't run then. crabspec reads them since 0.6.0; this page is updated when the corpus is run again (`corpus/run.sh`).

- Timeout per spec: 60 s; total run time: 135 s

## Totals

**1520 OpenAPI 3.x specs: 1520 generated, 0 rejected with an error message, 0 crashes, 0 timeouts.**

| status | count |
|---|---|
| ok | 1520 |
| rejected | 0 |
| crash | 0 |
| timeout | 0 |
| download failed (not run) | 1 |
| not supported (Swagger 2.0) (not run) | 1008 |

Generated specs: 756 with warnings (42010 warnings total), 764 clean.
Operations in generated specs: 102153.

## Rejection reasons (grouped)

| count | reason | example spec |
|---|---|---|

## Crashes

None.

## Compile sample

40 generated crates (seed 1, `compile_sample.py --n 40 --seed 1`), `cargo check` one at a time: **40 compile, 0 fail.**
