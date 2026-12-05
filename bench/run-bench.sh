#!/usr/bin/env bash
# Runs the same load against the generated and handwritten servers, DURATION per endpoint.
# Reports requests/sec, p99 latency and server CPU seconds per 100k successful requests.
set -euo pipefail
cd "$(dirname "$0")"
DURATION=${DURATION:-8s}
C=${C:-64}
cpu_secs() { ps -o cputime= -p "$1" | python3 -I -c 'import sys; p=sys.stdin.read().strip().replace(".",":").split(":"); p=[float(x) for x in p]; print(sum(v*m for v,m in zip(reversed(p[:-1]),(1,60,3600)))+p[-1]/100)'; }
run() {
  local name=$1 port=$2 method=$3 path=$4 body=${5:-}
  local args=(-c "$C" --no-tui -m "$method")
  [[ -n $body ]] && args+=(-d "$body" -T application/json)
  oha -z 1s "${args[@]}" "http://127.0.0.1:$port$path" >/dev/null
  local before; before=$(cpu_secs "$PID")
  local out; out=$(oha -z "$DURATION" --output-format json "${args[@]}" "http://127.0.0.1:$port$path")
  local after; after=$(cpu_secs "$PID")
  python3 -I -c '
import json,sys
d=json.loads(sys.argv[1]); name,ep=sys.argv[2],sys.argv[3]; cpu=float(sys.argv[5])-float(sys.argv[4])
ok=sum(v for k,v in d["statusCodeDistribution"].items() if k.startswith("2"))
total=sum(d["statusCodeDistribution"].values())
rps=d["summary"]["requestsPerSec"]; p99=d["latencyPercentiles"]["p99"]*1000
print(f"{name:12} {ep:18} rps={rps:>8.0f}  p99={p99:6.2f}ms  cpu/100k={cpu/max(ok,1)*1e5:5.2f}s  2xx={ok}/{total}")
' "$out" "$name" "$method ${path%%\?*}" "$before" "$after"
}
for srv in openapi-generator:3001 crabspec:3003 handwritten:3002; do
  name=${srv%%:*}; port=${srv##*:}
  ./target/release/$name & PID=$!
  trap 'kill $PID 2>/dev/null || true' EXIT
  sleep 1
  run "$name" "$port" GET "/v2/pets?limit=20"
  run "$name" "$port" GET "/v2/pets/7"
  run "$name" "$port" POST "/v2/pets" '{"name":"rex","tag":"good dog with a long description of what he likes"}'
  kill "$PID"; wait "$PID" 2>/dev/null || true
done
