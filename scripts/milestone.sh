#!/bin/bash
# scripts/milestone.sh N "note": run verify mN (with real-CLI checks), and if nothing FAILs,
# record the row in STATUS.md, commit, and tag mN. BLOCKED/DEFERRED checks do not stop the tag;
# they are listed in the scorecard with their causes.
set -u
cd "$(dirname "$0")/.."
N="$1"; NOTE="${2:-}"
LOOM_REAL="${LOOM_REAL:-1}" scripts/verify.sh "m$N" > "/tmp/loom-verify-m$N.log" 2>&1
CODE=$?
tail -3 "/tmp/loom-verify-m$N.log"
python3 - "$N" "$CODE" "$NOTE" <<'PY'
import json, re, sys
n, code, note = sys.argv[1], int(sys.argv[2]), sys.argv[3]
v = json.load(open(f"evidence/m{n}/verify.json"))
c = v["counts"]
mine = {k: r for k, r in v["results"].items() if r["milestone"] == int(n)}
bad = [k for k, r in mine.items() if r["status"] in ("BLOCKED", "DEFERRED")]
state = "DONE" if code == 0 and not bad else ("DONE with gaps" if code == 0 else "FAILING")
summary = f"PASS {c['PASS']} · FAIL {c['FAIL']} · BLOCKED {c['BLOCKED']} · DEFERRED {c['DEFERRED']}"
if bad:
    summary += " (" + "; ".join(f"{k}: {mine[k]['status']}" for k in bad) + ")"
lines = open("docs/history/STATUS-phases-1-4.md").read().splitlines()
for i, l in enumerate(lines):
    if l.startswith(f"| M{n} "):
        name = l.split("|")[1].strip()
        lines[i] = f"| {name} | {state} | [scorecard](evidence/m{n}/scorecard.md) · [scenes](evidence/m{n}/scenes/) | {summary}. {note} |"
open("STATUS.md", "w").write("\n".join(lines) + "\n")
PY
[ $CODE -eq 0 ] || { echo "m$N: verify has failures; not tagging"; exit 1; }
git add -A
git commit -q -m "M$N: verify green

$(tail -1 /tmp/loom-verify-m$N.log)
$NOTE

Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
git tag -f "m$N" >/dev/null
echo "m$N tagged at $(git rev-parse --short HEAD)"
