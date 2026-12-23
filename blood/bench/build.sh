#!/bin/bash
# Builds the release bench-core: --opt 3, ThinLTO and PGO. build.sh OUT [CORE_DIR]
# Training inputs come only from the demo data, never from bench/fixtures.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$1
demo=${2:-$here/../core}/testdata/demo.json
export PATH="$HOME/.blood/bin:$PATH"
flags=(--release --opt 3 --lto thin)
tmp=$(mktemp -d)
mkdir "$tmp/in"

python3 -I - "$demo" "$tmp/in" <<'PY'
import json, sys
demo, out = sys.argv[1], sys.argv[2]
prs = json.load(open(demo))["prs"]
def put(name, text):
    open(out + "/" + name, "w").write(text)
put("list.json", json.dumps([e["pr"] for e in prs] * 4, separators=(",", ":")))
big = max(prs, key=lambda e: len(json.dumps(e["detail"])))
put("detail.json", json.dumps({"data": {"repository": {"pullRequest": big["detail"]}}}, separators=(",", ":")))
patch = "".join(e.get("patch", "") for e in prs)
put("diff.patch", patch)
put("body.md", "\n\n".join(e["detail"].get("body") or "" for e in prs))
lines = patch.split("\n")
pairs = []
for a, b in zip(lines, lines[1:]):
    if a[:1] == "-" and b[:1] == "+" and a[:3] != "---":
        pairs += [a[1:], b[1:]]
put("pairs.txt", "\n".join(pairs))
PY

cd "$here"
blood build -o "$tmp/train" "${flags[@]}" --pgo "generate=$tmp/raw" >/dev/null
run() { "$tmp/train" "$1" "$tmp/in/$2" 20 >/dev/null; }
run list_decode list.json
run filter_sort list.json
run strip_json list.json
run detail_decode detail.json
run diff_parse diff.patch
run highlight diff.patch
run strip_text diff.patch
run markdown body.md
run word_diff pairs.txt
"$(xcrun -f llvm-profdata)" merge -o "$tmp/all.profdata" "$tmp/raw"/*.profraw
blood build -o "$out" "${flags[@]}" --pgo "use=$tmp/all.profdata" 2>&1 | grep -v "pgo:\|re-collect"
rm -rf "${tmp:?}"
