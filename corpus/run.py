#!/usr/bin/env python3
"""Run `crabspec generate` over a directory of specs and classify the outcome.

usage: run.py <specs_dir> [--bin PATH] [--timeout 60] [--results results.jsonl]
              [--stats STATS.md] [--manifest manifest.jsonl] [--meta KEY=VAL ...]

Statuses: ok (exit 0, warnings counted), rejected (non-zero exit, error message,
no panic), crash (panic / killed by signal), timeout.
Specs are processed sequentially. Generated output goes to a temp dir that is
deleted after each spec."""
import argparse, json, os, re, shutil, subprocess, sys, tempfile, time, resource
from collections import Counter, defaultdict

METHODS = {"get", "put", "post", "delete", "options", "head", "patch", "trace"}

def count_ops(path):
    try:
        d = json.load(open(path))
        return sum(1 for p in (d.get("paths") or {}).values() if isinstance(p, dict)
                   for k in p if k in METHODS)
    except Exception:
        return None

def categorize(msg):
    m = re.sub(r"`[^`]*`|'[^']*'|\"[^\"]*\"", "X", msg)
    m = re.sub(r"(/[\w.{}\-]+)+", "PATH", m)
    m = re.sub(r"\b\d+\b", "N", m)
    return m.strip()[:110]

def run_one(binp, spec, timeout):
    out = tempfile.mkdtemp(prefix="crabcorpus-")
    t0 = time.time()
    try:
        p = subprocess.run([binp, "generate", spec, "-o", os.path.join(out, "crate"), "--name", "corpus_crate"],
                           capture_output=True, text=True, errors="replace",
                           timeout=timeout, stdin=subprocess.DEVNULL)
        dur = time.time() - t0
        err = p.stderr
        rc = p.returncode
    except subprocess.TimeoutExpired:
        return {"status": "timeout", "duration": round(time.time() - t0, 2), "warnings": 0, "error": None}, out
    lines = [l for l in err.splitlines() if l.strip()]
    warns = sum(1 for l in lines if l.startswith("warning"))
    r = {"duration": round(dur, 2), "warnings": warns, "error": None}
    if "panicked at" in err or rc < 0:
        r["status"] = "crash"
        r["error"] = next((l for l in lines if "panicked at" in l), f"signal {-rc}")
        i = lines.index(r["error"]) if r["error"] in lines else -1
        if i >= 0 and i + 1 < len(lines): r["error"] += " | " + lines[i + 1]
    elif rc == 0:
        r["status"] = "ok"
    else:
        r["status"] = "rejected"
        errs = [l for l in lines if not l.startswith("warning")]
        r["error"] = (errs[0] if errs else "(no message)")[:300]
    return r, out

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("specs"); ap.add_argument("--bin", default=os.path.join(os.path.dirname(__file__), "..", "target/release/crabspec"))
    ap.add_argument("--timeout", type=int, default=60)
    ap.add_argument("--results", default="results.jsonl"); ap.add_argument("--stats", default="STATS.md")
    ap.add_argument("--manifest"); ap.add_argument("--meta", nargs="*", default=[])
    a = ap.parse_args()
    files = sorted(f for f in os.listdir(a.specs) if f.endswith((".json", ".yaml", ".yml")))
    # optional rlimit on the child's memory (best effort; RLIMIT_AS is not enforced on macOS)
    rows = []
    t_start = time.time()
    with open(a.results, "w") as fo:
        for i, f in enumerate(files, 1):
            spec = os.path.join(a.specs, f)
            r, out = run_one(a.bin, spec, a.timeout)
            shutil.rmtree(out, ignore_errors=True)
            row = {"id": re.sub(r"\.(json|ya?ml)$", "", f), "ops": count_ops(spec), **r}
            row = {k: row[k] for k in ("id", "ops", "status", "warnings", "error", "duration")}
            rows.append(row); fo.write(json.dumps(row) + "\n"); fo.flush()
            if i % 100 == 0: print(f"{i}/{len(files)}", file=sys.stderr)
    total_time = time.time() - t_start
    write_stats(a, rows, total_time)

def write_stats(a, rows, total_time):
    c = Counter(r["status"] for r in rows)
    n = len(rows)
    L = ["# Corpus statistics", ""]
    for kv in a.meta: L.append(f"- {kv.replace('=', ': ', 1)}")
    extra = Counter()
    versions = {}
    if a.manifest and os.path.exists(a.manifest):
        for l in open(a.manifest):
            m = json.loads(l)
            s = m["status"]
            if s != "downloaded": extra[s] += 1
            versions[re.sub(r"\.(json|ya?ml)$", "", m["file"])] = "Swagger 2.0" if m.get("openapiVer", "").startswith("2.") else "OpenAPI 3.x"
    by_version = Counter((versions.get(r["id"], "OpenAPI 3.x"), r["status"]) for r in rows)
    L += [f"- Timeout per spec: {a.timeout} s; total run time: {total_time:.0f} s", "", "## Totals", "",
          f"**{n} specs: {c['ok']} generated, {c['rejected']} rejected with an error message, "
          f"{c['crash']} crashes, {c['timeout']} timeouts.**", ""]
    for v in ("OpenAPI 3.x", "Swagger 2.0"):
        total = sum(k for (ver, _), k in by_version.items() if ver == v)
        if total:
            L.append(f"- {v}: {total} specs, {by_version[(v, 'ok')]} generated, {by_version[(v, 'rejected')]} rejected, "
                     f"{by_version[(v, 'crash')]} crashes, {by_version[(v, 'timeout')]} timeouts.")
    L += ["", "| status | count |", "|---|---|"]
    for k in ("ok", "rejected", "crash", "timeout"): L.append(f"| {k} | {c[k]} |")
    for k, v in sorted(extra.items()): L.append(f"| {k} (not run) | {v} |")
    ok = [r for r in rows if r["status"] == "ok"]
    L += ["", f"Generated specs: {sum(1 for r in ok if r['warnings'])} with warnings "
          f"({sum(r['warnings'] for r in ok)} warnings total), {sum(1 for r in ok if not r['warnings'])} clean.",
          f"Operations in generated specs: {sum(r['ops'] or 0 for r in ok)}.", "",
          "## Rejection reasons (grouped)", "", "| count | reason | example spec |", "|---|---|---|"]
    g = defaultdict(list)
    for r in rows:
        if r["status"] == "rejected": g[categorize(r["error"])].append(r)
    for k, v in sorted(g.items(), key=lambda kv: -len(kv[1]))[:25]:
        L.append(f"| {len(v)} | `{k.replace('|', '/')}` | {v[0]['id']} |")
    L += ["", "## Crashes", ""]
    cr = [r for r in rows if r["status"] == "crash"]
    L += [f"- `{r['id']}`: {r['error']}" for r in cr] or ["None."]
    to = [r for r in rows if r["status"] == "timeout"]
    if to: L += ["", "## Timeouts", ""] + [f"- `{r['id']}`" for r in to]
    open(a.stats, "w").write("\n".join(L) + "\n")
    print("\n".join(L[:14]))

main()
