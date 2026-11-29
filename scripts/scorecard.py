#!/usr/bin/env python3
"""Keep REPORT.md's scorecard in step with the verify run it describes.

    scripts/scorecard.py --write   # regenerate the block between the SCORECARD markers
    scripts/scorecard.py --check   # exit 1 unless every check in the block matches verify.json

The block is generated from evidence/all/verify.json, so the report cannot claim a result the
harness did not produce. (--check tolerates the M10.report row itself still running.)"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BEGIN, END = "<!-- SCORECARD:BEGIN -->", "<!-- SCORECARD:END -->"
FEATURES = [
    ("F1", "Create / open projects"), ("F2", "Conversation and routing"), ("F3", "Worker threads"),
    ("F4", "Overview and review"), ("F5", "Instructions and memory"), ("F6", "Context library"),
    ("F7", "Models and providers"), ("F8", "Usage and limits"), ("F9", "Project management"),
    ("F10", "Schedules and notifications"), ("A1", "Dispatch safety"), ("A2", "Usage truth"),
    ("A3", "Executable resolution"), ("A4", "Verification honesty / routing fallback"), ("infra", "Build and harness"),
    ("T1", "Phase 2 · Activity strip + dither field"), ("T2", "Phase 2 · Usage-limit park and resume"), ("T3", "Phase 2 · Composer send modes"),
    ("T4", "Phase 2 · Checkpoints and revert"), ("T5", "Phase 2 · Diff line annotation"),
]


def load():
    path = os.path.join(ROOT, "evidence", "all", "verify.json")
    return json.load(open(path)) if os.path.exists(path) else None


def render(v):
    res = v["results"]
    c = v["counts"]
    out = [f"Generated from `evidence/all/verify.json` (run {v['run']}, real-CLI checks {'on' if v['real_cli'] else 'off'}): "
           f"**PASS {c['PASS']} · FAIL {c['FAIL']} · BLOCKED {c['BLOCKED']} · DEFERRED {c['DEFERRED']}**.", ""]
    out += ["| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |", "|---|---|---|---|---|---|"]
    for fid, name in FEATURES:
        rows = [r for r in res.values() if r["feature"] == fid]
        if rows:
            n = lambda s: sum(1 for r in rows if r["status"] == s)
            out.append(f"| {fid} {name} | {len(rows)} | {n('PASS')} | {n('FAIL')} | {n('BLOCKED')} | {n('DEFERRED')} |")
    out += ["", "| Check | Feature | Result | Detail |", "|---|---|---|---|"]
    for cid, r in res.items():
        detail = "" if r["status"] == "PASS" and not cid.split(".")[1].startswith("real") else r["detail"].replace("|", "/")
        out.append(f"| `{cid}` {r['title']} | {r['feature']} | **{r['status']}** | {detail} |")
    return "\n".join(out)


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "--check"
    path = os.path.join(ROOT, "REPORT.md")
    v = load()
    if not os.path.exists(path):
        print("REPORT.md does not exist")
        sys.exit(1)
    text = open(path).read()
    if BEGIN not in text or END not in text:
        print("REPORT.md has no scorecard markers")
        sys.exit(1)
    if mode == "--write":
        if not v:
            print("no evidence/all/verify.json yet")
            sys.exit(1)
        new = text[:text.index(BEGIN) + len(BEGIN)] + "\n" + render(v) + "\n" + text[text.index(END):]
        open(path, "w").write(new)
        print("scorecard written")
        return
    block = text[text.index(BEGIN):text.index(END)]
    claimed = dict(re.findall(r"\| `([^`]+)` [^|]*\| [^|]* \| \*\*(\w+)\*\* \|", block))
    if not claimed:
        print("REPORT.md scorecard is empty (run scripts/scorecard.py --write after verify all)")
        # The first `verify all` runs before the scorecard can exist; that is not a mismatch.
        sys.exit(0 if not v else 1)
    if not v:
        print("no evidence/all/verify.json to compare against")
        sys.exit(1)
    bad = [f"{c}: report says {s}, verify says {v['results'].get(c, {}).get('status', 'absent')}" for c, s in claimed.items() if c != "M10.report" and v["results"].get(c, {}).get("status") != s]
    missing = [c for c in v["results"] if c not in claimed]
    if bad or missing:
        print("; ".join(bad + [f"not in report: {m}" for m in missing]))
        sys.exit(1)
    print(f"REPORT.md scorecard matches verify.json ({len(claimed)} checks)")


if __name__ == "__main__":
    main()
