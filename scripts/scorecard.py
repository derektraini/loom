#!/usr/bin/env python3
"""Keep REPORT.md's scorecards in step with the verify run they describe.

    scripts/scorecard.py --write   # regenerate the blocks between the SCORECARD markers
    scripts/scorecard.py --check   # exit 1 unless every check in the blocks matches verify.json

REPORT.md has four generated blocks, all from evidence/all/verify.json, so the report cannot
claim a result the harness did not produce:

- SCORECARD: the whole ladder (M0-M10 and, since phase 2, P1-P5);
- PHASE2-SCORECARD: the phase-2 checks alone (milestones P1-P5), with their own counts;
- PHASE3-SCORECARD: the phase-3 checks alone (milestones Q1-Q5), with their own counts;
- PHASE4-SCORECARD: the phase-4 checks alone (milestones R1-R6), with their own counts.

(--check tolerates the M10.report row itself still running.)"""
import json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BEGIN, END = "<!-- SCORECARD:BEGIN -->", "<!-- SCORECARD:END -->"
BEGIN2, END2 = "<!-- PHASE2-SCORECARD:BEGIN -->", "<!-- PHASE2-SCORECARD:END -->"
BEGIN3, END3 = "<!-- PHASE3-SCORECARD:BEGIN -->", "<!-- PHASE3-SCORECARD:END -->"
BEGIN4, END4 = "<!-- PHASE4-SCORECARD:BEGIN -->", "<!-- PHASE4-SCORECARD:END -->"
FEATURES = [
    ("F1", "Create / open projects"), ("F2", "Conversation and routing"), ("F3", "Worker threads"),
    ("F4", "Overview and review"), ("F5", "Instructions and memory"), ("F6", "Context library"),
    ("F7", "Models and providers"), ("F8", "Usage and limits"), ("F9", "Project management"),
    ("F10", "Schedules and notifications"), ("A1", "Dispatch safety"), ("A2", "Usage truth"),
    ("A3", "Executable resolution"), ("A4", "Verification honesty / routing fallback"), ("infra", "Build and harness"),
    ("T1", "Phase 2 · Activity strip + dither field"), ("T2", "Phase 2 · Usage-limit park and resume"), ("T3", "Phase 2 · Composer send modes"),
    ("T4", "Phase 2 · Checkpoints and revert"), ("T5", "Phase 2 · Diff line annotation"),
    ("U1", "Phase 3 · Same-thread provider handoff"), ("U2", "Phase 3 · Fan-out compare"), ("U3", "Phase 3 · Session import"),
    ("U4", "Phase 3 · Prompt library and merge-blocking todos"), ("U5", "Phase 3 · Project icons and notification path"),
    ("V1", "Phase 4 · Truth on the surface"), ("V2", "Phase 4 · Text integrity"), ("V3", "Phase 4 · Say it once"),
    ("V4", "Phase 4 · Interaction rules"), ("V5", "Phase 4 · Language, settings, icons, light"), ("V6", "Phase 4 · Space and navigation"),
]
PHASE2_FIRST, PHASE2_LAST = 11, 15  # milestones P1..P5 are 11..15 in scripts/verify.py
PHASE3_FIRST, PHASE3_LAST = 16, 20  # milestones Q1..Q5 are 16..20
PHASE4_FIRST, PHASE4_LAST = 21, 26  # milestones R1..R6 are 21..26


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


def phase(v, first, last):
    res = {c: r for c, r in v["results"].items() if first <= r["milestone"] <= last}
    counts = {s: sum(1 for r in res.values() if r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
    return res, counts


def render_phase(v, n, letter, first, last):
    res, counts = phase(v, first, last)
    source = f"Phase {n} checks only ({letter}1-{letter}{last - first + 1}), from the same run of `evidence/all/verify.json` ({v['run']}, real-CLI checks {'on' if v['real_cli'] else 'off'}): "
    return table(res, source, counts)


def render_phase2(v):
    return render_phase(v, 2, "P", PHASE2_FIRST, PHASE2_LAST)


def render_phase3(v):
    return render_phase(v, 3, "Q", PHASE3_FIRST, PHASE3_LAST)


def render_phase4(v):
    return render_phase(v, 4, "R", PHASE4_FIRST, PHASE4_LAST)


def claims(block):
    return dict(re.findall(r"\| `([^`]+)` [^|]*\| [^|]* \| \*\*(\w+)\*\* \|", block))


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "--check"
    path = os.path.join(ROOT, "docs", "history", "REPORT-phases-1-4.md")
    v = load()
    if not os.path.exists(path):
        print("docs/history/REPORT-phases-1-4.md does not exist")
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
        if BEGIN3 in text and END3 in text:
            text = text[:text.index(BEGIN3) + len(BEGIN3)] + "\n" + render_phase3(v) + "\n" + text[text.index(END3):]
        if BEGIN4 in text and END4 in text:
            text = text[:text.index(BEGIN4) + len(BEGIN4)] + "\n" + render_phase4(v) + "\n" + text[text.index(END4):]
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
    # Each phase block must say the same things, and cover every check of its phase.
    for n, (b, e, first, last) in {2: (BEGIN2, END2, PHASE2_FIRST, PHASE2_LAST), 3: (BEGIN3, END3, PHASE3_FIRST, PHASE3_LAST), 4: (BEGIN4, END4, PHASE4_FIRST, PHASE4_LAST)}.items():
        if b not in text or e not in text:
            continue
        block = text[text.index(b):text.index(e)]
        claimed_n = claims(block)
        bad += [f"{c} (phase-{n} block): report says {s}, verify says {status(c)}" for c, s in claimed_n.items() if status(c) != s]
        res, counts = phase(v, first, last)
        missing += [f"{c} (phase-{n} block)" for c in res if c not in claimed_n]
        want = f"**PASS {counts['PASS']} · FAIL {counts['FAIL']} · BLOCKED {counts['BLOCKED']} · DEFERRED {counts['DEFERRED']}**"
        if claimed_n and want not in block:
            bad.append(f"phase-{n} block's totals do not read {want}")
    if bad or missing:
        print("; ".join(bad + [f"not in report: {m}" for m in missing]))
        sys.exit(1)
    print(f"REPORT.md scorecards match verify.json ({len(claimed)} checks)")


if __name__ == "__main__":
    main()
