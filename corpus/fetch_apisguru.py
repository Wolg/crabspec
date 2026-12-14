#!/usr/bin/env python3
"""Download the preferred version of every OpenAPI 3.x API from APIs.guru.
usage: fetch_apisguru.py <list.json> <outdir> [manifest.jsonl]
Specs are saved as <outdir>/<id>.json (id has ':' and '/' replaced by '__')."""
import json, sys, time, urllib.request, urllib.parse, os
lst, out = sys.argv[1], sys.argv[2]
manifest = sys.argv[3] if len(sys.argv) > 3 else os.path.join(out, "..", "manifest.jsonl")
os.makedirs(out, exist_ok=True)
data = json.load(open(lst))
rows = []
for api_id, api in sorted(data.items()):
    v = api["versions"][api["preferred"]]
    ver = v.get("openapiVer", "")
    fid = api_id.replace(":", "__").replace("/", "__")
    row = {"id": api_id, "file": fid + ".json", "openapiVer": ver}
    if not ver.startswith("3."):
        row["status"] = "not supported (Swagger 2.0)" if ver.startswith("2.") else "other"
    else:
        dest = os.path.join(out, fid + ".json")
        if os.path.exists(dest) and os.path.getsize(dest) > 0:
            row["status"] = "downloaded"
        else:
            try:
                req = urllib.request.Request(urllib.parse.quote(v["swaggerUrl"], safe=":/?&=%"), headers={"User-Agent": "crabspec-corpus/1.0"})
                with urllib.request.urlopen(req, timeout=30) as r:
                    body = r.read(512 * 1024 * 1024)
                open(dest, "wb").write(body)
                row["status"] = "downloaded"
            except Exception as e:
                row["status"] = "download failed"; row["error"] = str(e)[:100]
            time.sleep(0.2)
    rows.append(row)
with open(manifest, "w") as f:
    for r in rows: f.write(json.dumps(r) + "\n")
from collections import Counter
print(Counter(r["status"] for r in rows))
