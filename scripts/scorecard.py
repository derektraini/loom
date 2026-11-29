#!/usr/bin/env python3
"""Keep REPORT.md's scorecards in step with the verify run they describe.

    scripts/scorecard.py --write   # regenerate the blocks between the SCORECARD markers
    scripts/scorecard.py --check   # exit 1 unless every check in the blocks matches verify.json

REPORT.md has two generated blocks, both from evidence/all/verify.json, so the report cannot
claim a result the harness did not produce:

- SCORECARD: the whole ladder (M0-M10 and, since phase 2, P1-P5);
- PHASE2-SCORECARD: the phase-2 checks alone (milestones P1-P5), with their own counts.

(--check tolerates the M10.report row itself still running.)"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BEGIN, END = "<!-- SCORECARD:BEGIN -->", "<!-- SCORECARD:END -->"
BEGIN2, END2 = "<!-- PHASE2-SCORECARD:BEGIN -->", "<!-- PHASE2-SCORECARD:END -->"
FEATURES = [
    ("F1", "Create / open projects"), ("F2", "Conversation and routing"), ("F3", "Worker threads"),
    ("F4", "Overview and review"), ("F5", "Instructions and memory"), ("F6", "Context library"),
    ("F7", "Models and providers"), ("F8", "Usage and limits"), ("F9", "Project management"),
    ("F10", "Schedules and notifications"), ("A1", "Dispatch safety"), ("A2", "Usage truth"),
    ("A3", "Executable resolution"), ("A4", "Verification honesty / routing fallback"), ("infra", "Build and harness"),
    ("T1", "Phase 2 · Activity strip + dither field"), ("T2", "Phase 2 · Usage-limit park and resume"), ("T3", "Phase 2 · Composer send modes"),
    ("T4", "Phase 2 · Checkpoints and revert"), ("T5", "Phase 2 · Diff line annotation"),
]
PHASE2_FIRST = 11  # milestones P1..P5 are 11..15 in scripts/verify.py


def load():
    path = os.path.join(ROOT, "evidence", "all", "verify.json")
    return json.load(open(path)) if os.path.exists(path) else None


def table(res, source, counts):
    out = [source + f"**PASS {counts['PASS']} · FAIL {counts['FAIL']} · BLOCKED {counts['BLOCKED']} · DEFERRED {counts['DEFERRED']}**.", ""]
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


def render(v):
    source = f"Generated from `evidence/all/verify.json` (run {v['run']}, real-CLI checks {'on' if v['real_cli'] else 'off'}): "
    return table(v["results"], source, v["counts"])


def render_phase2(v):
    res = {c: r for c, r in v["results"].items() if r["milestone"] >= PHASE2_FIRST}
    counts = {s: sum(1 for r in res.values() if r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
    source = f"Phase 2 checks only (P1-P5), from the same run of `evidence/all/verify.json` ({v['run']}, real-CLI checks {'on' if v['real_cli'] else 'off'}): "
    return table(res, source, counts)


def claims(block):
    return dict(re.findall(r"\| `([^`]+)` [^|]*\| [^|]* \| \*\*(\w+)\*\* \|", block))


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
        text = text[:text.index(BEGIN) + len(BEGIN)] + "\n" + render(v) + "\n" + text[text.index(END):]
        if BEGIN2 in text and END2 in text:
            text = text[:text.index(BEGIN2) + len(BEGIN2)] + "\n" + render_phase2(v) + "\n" + text[text.index(END2):]
        open(path, "w").write(text)
        print("scorecards written")
        return
    claimed = claims(text[text.index(BEGIN):text.index(END)])
    if not claimed:
        print("REPORT.md scorecard is empty (run scripts/scorecard.py --write after verify all)")
        # The first `verify all` runs before the scorecard can exist; that is not a mismatch.
        sys.exit(0 if not v else 1)
    if not v:
        print("no evidence/all/verify.json to compare against")
        sys.exit(1)
    status = lambda c: v["results"].get(c, {}).get("status", "absent")
    bad = [f"{c}: report says {s}, verify says {status(c)}" for c, s in claimed.items() if c != "M10.report" and status(c) != s]
    missing = [c for c in v["results"] if c not in claimed]
    # The phase-2 block must say the same things, and cover every phase-2 check.
    if BEGIN2 in text and END2 in text:
        block2 = text[text.index(BEGIN2):text.index(END2)]
        claimed2 = claims(block2)
        bad += [f"{c} (phase-2 block): report says {s}, verify says {status(c)}" for c, s in claimed2.items() if status(c) != s]
        missing += [f"{c} (phase-2 block)" for c, r in v["results"].items() if r["milestone"] >= PHASE2_FIRST and c not in claimed2]
        counts2 = {s: sum(1 for r in v["results"].values() if r["milestone"] >= PHASE2_FIRST and r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
        want = f"**PASS {counts2['PASS']} · FAIL {counts2['FAIL']} · BLOCKED {counts2['BLOCKED']} · DEFERRED {counts2['DEFERRED']}**"
        if claimed2 and want not in block2:
            bad.append(f"phase-2 block's totals do not read {want}")
    if bad or missing:
        print("; ".join(bad + [f"not in report: {m}" for m in missing]))
        sys.exit(1)
    print(f"REPORT.md scorecards match verify.json ({len(claimed)} checks)")


if __name__ == "__main__":
    main()
