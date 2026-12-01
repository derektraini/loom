#!/usr/bin/env python3
"""scripts/phase2_status.py N EXIT NOTE: write milestone PN's row in STATUS.md from
evidence/pN/verify.json, so the row can only say what the harness produced."""
import json
import sys

n, code, note = sys.argv[1], int(sys.argv[2]), sys.argv[3] if len(sys.argv) > 3 else ""
v = json.load(open(f"evidence/p{n}/verify.json"))
c = v["counts"]
mine = {k: r for k, r in v["results"].items() if r["milestone"] == 10 + int(n)}
bad = [k for k, r in mine.items() if r["status"] in ("BLOCKED", "DEFERRED")]
failed = [k for k, r in v["results"].items() if r["status"] == "FAIL"]
state = "DONE" if code == 0 and not bad else ("DONE with gaps" if code == 0 else "FAILING")
own = {s: sum(1 for r in mine.values() if r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
summary = (
    f"P{n} checks: PASS {own['PASS']} · FAIL {own['FAIL']} · BLOCKED {own['BLOCKED']} · DEFERRED {own['DEFERRED']}. "
    f"Whole ladder at this tag: PASS {c['PASS']} · FAIL {c['FAIL']} · BLOCKED {c['BLOCKED']} · DEFERRED {c['DEFERRED']}"
)
if bad:
    summary += " (" + "; ".join(f"{k}: {mine[k]['status']}" for k in bad) + ")"
if failed:
    summary += " FAILED: " + ", ".join(failed)
lines = open("docs/history/STATUS-phases-1-4.md").read().splitlines()
for i, line in enumerate(lines):
    if line.startswith(f"| P{n} "):
        name = line.split("|")[1].strip()
        lines[i] = f"| {name} | {state} | [scorecard](evidence/p{n}/scorecard.md) · [scenes](evidence/p{n}/scenes/) | {summary}. {note} |"
open("STATUS.md", "w").write("\n".join(lines) + "\n")
