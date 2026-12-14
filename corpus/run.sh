#!/bin/sh
# Usage: corpus/run.sh <specs_dir> [extra run.py args]
# Runs crabspec over every spec sequentially; writes corpus/results.jsonl and corpus/STATS.md.
set -e
D=$(cd "$(dirname "$0")" && pwd)
SPECS=$1; shift
exec python3 -I "$D/run.py" "$SPECS" --bin "$D/../target/release/crabspec" \
  --results "$D/results.jsonl" --stats "$D/STATS.md" "$@"
