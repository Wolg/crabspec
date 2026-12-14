#!/usr/bin/env python3
"""Compile check on a seeded random sample of specs that generated OK.

usage: compile_sample.py <specs_dir> <results.jsonl> <workdir> [--n 40] [--seed 1]
          [--bin PATH] [--out compile_results.jsonl] [--check-timeout 300]
Generates each sample as a crate under <workdir>/<id>, then runs `cargo check`
one at a time with a shared CARGO_TARGET_DIR and CARGO_BUILD_JOBS=2.
Stops at the first check that exceeds the timeout."""
import argparse, json, os, random, re, subprocess, sys, time
ap = argparse.ArgumentParser()
ap.add_argument("specs"); ap.add_argument("results"); ap.add_argument("work")
ap.add_argument("--n", type=int, default=40); ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--bin", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target/release/crabspec"))
ap.add_argument("--out", default="compile_results.jsonl"); ap.add_argument("--check-timeout", type=int, default=300)
a = ap.parse_args()
ok = sorted(json.loads(l)["id"] for l in open(a.results) if json.loads(l)["status"] == "ok")
sample = random.Random(a.seed).sample(ok, a.n)
env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=os.path.join(a.work, "target"))
os.makedirs(a.work, exist_ok=True)
with open(a.out, "w") as fo:
    for sid in sample:
        crate = os.path.join(a.work, "crates", "c" + re.sub(r"\W", "_", sid))
        spec = os.path.join(a.specs, sid + ".json")
        subprocess.run([a.bin, "generate", spec, "-o", crate], capture_output=True)
        t0 = time.time(); row = {"id": sid, "seed": a.seed}
        try:
            p = subprocess.run(["cargo", "check", "--message-format=short", "--manifest-path", os.path.join(crate, "Cargo.toml")],
                               capture_output=True, text=True, errors="replace", env=env, timeout=a.check_timeout)
            errs = [l for l in p.stderr.splitlines() if re.search(r"\berror(\[E\d+\])?:", l)]
            row["status"] = "compile ok" if p.returncode == 0 else "compile error"
            row["error"] = None if p.returncode == 0 else (errs[0] if errs else p.stderr.strip().splitlines()[-1])[:300]
            row["error_count"] = len(errs)
        except subprocess.TimeoutExpired:
            row["status"] = "check timeout"; row["error"] = None
        row["duration"] = round(time.time() - t0, 1)
        fo.write(json.dumps(row) + "\n"); fo.flush(); print(row, file=sys.stderr)
        if row["status"] == "check timeout": print("stopping early", file=sys.stderr); break
