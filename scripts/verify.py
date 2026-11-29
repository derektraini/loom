#!/usr/bin/env python3
"""Loom verification harness (amendment A4: verification honesty).

    scripts/verify.sh m3        # every check of milestones M0..M3
    scripts/verify.sh all

Each check has a feature ID and ends in exactly one of:

    PASS       the check ran and held
    FAIL       the check ran and did not hold
    BLOCKED    a precondition outside the repo is missing; the cause is written down
    DEFERRED   deliberately not built or not run this pass; the cause is written down

A pane existing is never a pass: scene checks only prove a scene renders and carries its keys;
behaviour is proved by the `test` and `real` checks. A test filter that matches zero tests is a
FAIL, not a pass. Real-CLI checks run only with LOOM_REAL=1 (they spend plan usage); otherwise
they are DEFERRED with that cause. A fixture can never turn a blocked live check green.

Results land in evidence/<milestone>/: verify.json, scorecard.md, logs/, scenes/.
The ratchet (scripts/verify.baseline.json) lists checks that passed at an earlier milestone;
one of them failing now is reported as a REGRESSION and fails the run.
"""
import json
import os
import re
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD = Path(os.environ.get("LOOM_BUILD_ROOT", "/Volumes/Mini-External/Development/Builds/loom"))
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", BUILD / "target"))
LOOM = TARGET / "debug" / "loom"
LOOMCTL = TARGET / "debug" / "loomctl"
REAL = os.environ.get("LOOM_REAL") == "1"

# (id, milestone, feature, title, kind, arg)
#   kind "cmd":   shell command, PASS on exit 0
#   kind "test":  cargo test args; PASS on exit 0 with at least one test run
#   kind "scene": scene name; renders light + dark and checks the tree for required keys
#   kind "real":  scripts/smoke_real.sh check id (needs LOOM_REAL=1)
CHECKS = [
    ("M0.build", 0, "infra", "Workspace builds on the private toolchain", "cmd", "cargo build --workspace"),
    ("M0.docs", 0, "infra", "Both plans and both critiques are in docs/design", "cmd", "test -s docs/design/PLAN-loom-fable.md -a -s docs/design/PLAN-local-projects-astra.md -a -s docs/design/CRITIQUE-fable-on-astra.md -a -s docs/design/CRITIQUE-astra-on-fable.md"),
    ("M0.snap", 0, "infra", "Headless snapshot renders and the tree carries the composer", "scene", "conversation"),
    ("M0.bridge", 0, "F2", "A typed message round-trips UI -> hub thread -> bridge queue -> view", "test", "-p loom-app --test ui_smoke a_typed_message_round_trips"),
    ("M0.scenes-build", 0, "infra", "Every fixture scene builds and names its controls", "test", "-p loom-app --test ui_smoke every_scene_builds"),
]

# Keys each scene must contain (flat, stable; see docs/keys.md).
SCENE_KEYS = {
    "empty": ["sidebar-new", "empty-new", "sidebar-providers"],
    "new-project": ["np-name", "np-goal", "np-create", "np-add-repo", "np-disclosure"],
    "conversation": ["composer-input", "composer-send", "conv-list", "entry:1", "entry:2", "thread-card:t-0001", "sidebar-new", "project:checkout-redesign", "overview-toggle"],
    "suggestions": ["suggest:3:start:1", "suggest:3:start-all", "proposal:4:apply", "proposal:4:dismiss"],
    "overview-groups": ["overview-tabs", "group:ready_for_review", "group:waiting_on_you", "group:working", "group:landing", "group:idle", "group:resolved", "thread:t-0001"],
    "thread-open": ["thread-back", "thread-menu", "thread-composer-input", "thread-list", "item:1", "thread-review", "thread-state"],
    "permission": ["perm:req-1:allow", "perm:req-1:allow-session", "perm:req-1:deny", "thread-reason"],
    "context": ["context-add", "context-add-folder", "context-item:f-1", "context-item:f-3"],
    "scheduled": ["sched-new", "sched:s-001", "sched-toggle:s-001"],
    "review": ["review-merge", "review-copy", "review-back", "review-summary", "review-diff"],
    "settings-general": ["settings-tabs", "settings-name", "settings-coord-model", "settings-thread-model", "settings-instructions-input", "settings-instructions-save", "settings-instructions-count", "settings-disclosure"],
    "settings-memory": ["settings-memory-enabled", "settings-memory-file:decisions.md", "settings-memory-input", "settings-memory-undo", "settings-memory-index"],
    "settings-usage": ["settings-usage-row:coordinator", "settings-usage-row:t-0001", "settings-usage-row:total", "settings-usage-5h"],
    "settings-advanced": ["settings-pause", "settings-restart", "settings-archive", "settings-delete", "settings-cli"],
    "paused": ["banner-paused", "banner-resume"],
    "cli-missing": ["banner-cli-missing", "banner-recheck"],
    "route-choice": ["route:9:answer", "route:9:new", "route:9:existing", "banner-restart"],
}


def run(cmd, log, timeout=1800, env=None):
    t0 = time.time()
    e = dict(os.environ)
    e.update(env or {})
    try:
        p = subprocess.run(cmd, shell=True, cwd=ROOT, capture_output=True, text=True, timeout=timeout, env=e)
        out, code = p.stdout + p.stderr, p.returncode
    except subprocess.TimeoutExpired as ex:
        out, code = f"TIMEOUT after {timeout}s\n{ex.stdout or ''}{ex.stderr or ''}", 124
    log.write_text(f"$ {cmd}\n{out}\n[exit {code}, {time.time() - t0:.1f}s]\n")
    return code, out


def png_stats(path):
    """(width, height, distinct sampled byte values). Pure stdlib: enough to tell blank from drawn."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        return 0, 0, 0
    pos, idat, w, h = 8, b"", 0, 0
    while pos < len(data):
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h = struct.unpack(">II", body[:8])
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    stride = len(raw) // max(h, 1)
    seen = set()
    for row in range(0, h, 8):
        seen.update(raw[row * stride + 1:row * stride + stride:7])
    return w, h, len(seen)


def scene_check(name, outdir, log):
    scenes = outdir / "scenes"
    scenes.mkdir(parents=True, exist_ok=True)
    problems, lines = [], []
    for theme in ("light", "dark"):
        png = scenes / f"{name}-{theme}.png"
        tree = scenes / f"{name}.json"
        cmd = f"'{LOOM}' --scene {name} --snap '{png}' --tree '{tree}' --theme {theme} --settle --size 1280x800 --scale 2"
        code, out = run(cmd, log.with_suffix(f".{theme}.log"), timeout=120)
        lines.append(out[-400:])
        if code != 0 or not png.exists():
            problems.append(f"{theme}: render failed (exit {code})")
            continue
        w, h, distinct = png_stats(png)
        if (w, h) != (2560, 1600):
            problems.append(f"{theme}: PNG is {w}x{h}, expected 2560x1600")
        if distinct < 24:
            problems.append(f"{theme}: PNG looks blank ({distinct} distinct sampled values)")
    tree = scenes / f"{name}.json"
    if tree.exists():
        t = json.loads(tree.read_text())
        els = t.get("elements", [])
        keys = {e.get("key") for e in els if e.get("key")}
        missing = [k for k in SCENE_KEYS.get(name, []) if k not in keys]
        if missing:
            problems.append("missing keys: " + ", ".join(missing))
        vw, vh = (t.get("viewport") or [1280.0, 800.0])[:2]
        for e in els:
            k, r = e.get("key"), e.get("rect") or [0, 0, 1, 1]
            if k in SCENE_KEYS.get(name, []):
                if r[2] <= 0 or r[3] <= 0:
                    problems.append(f"{k} has zero area")
                if r[0] < -1 or r[1] < -1 or r[0] + r[2] > vw + 1 or r[1] + r[3] > vh + 1:
                    problems.append(f"{k} is outside the window {r}")
        if t.get("warnings"):
            problems.append(f"{len(t['warnings'])} rune warning(s): {json.dumps(t['warnings'])[:200]}")
    log.write_text("\n".join(lines) + "\n" + "\n".join(problems) + "\n")
    return ("PASS", f"light+dark rendered, {len(SCENE_KEYS.get(name, []))} required keys present") if not problems else ("FAIL", "; ".join(problems))


def test_check(args, log):
    code, out = run(f"cargo test {args}", log)
    ran = sum(int(n) for n in re.findall(r"test result: \w+\. (\d+) passed", out))
    failed = sum(int(n) for n in re.findall(r"(\d+) failed", out))
    if code == 0 and ran > 0 and failed == 0:
        return "PASS", f"{ran} test(s) passed"
    if code == 0 and ran == 0:
        return "FAIL", "the test filter matched no tests"
    tail = [l for l in out.splitlines() if "panicked" in l or "FAILED" in l or l.startswith("error")]
    return "FAIL", (tail[0] if tail else f"exit {code}")[:300]


def real_check(cid, log):
    if not REAL:
        return "DEFERRED", "real-CLI check not run in this pass (set LOOM_REAL=1; it spends plan usage)"
    code, out = run(f"scripts/smoke_real.sh {cid}", log, timeout=600)
    last = next((l for l in reversed(out.splitlines()) if l.startswith(("PASS", "FAIL", "BLOCKED", "DEFERRED"))), "")
    if last:
        status, _, detail = last.partition(" ")
        return status, detail.strip()[:300]
    return "FAIL", f"no verdict line (exit {code})"


def main():
    want = (sys.argv[1] if len(sys.argv) > 1 else "all").lower()
    upto = 99 if want == "all" else int(want.lstrip("m"))
    label = "all" if want == "all" else f"m{upto}"
    outdir = ROOT / "evidence" / label
    logs = outdir / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    deferred = json.loads((ROOT / "scripts" / "deferred.json").read_text()) if (ROOT / "scripts" / "deferred.json").exists() else {}
    baseline_path = ROOT / "scripts" / "verify.baseline.json"
    baseline = set(json.loads(baseline_path.read_text())) if baseline_path.exists() else set()
    only = os.environ.get("LOOM_ONLY")

    results = {}
    for cid, ms, feature, title, kind, arg in CHECKS:
        if ms > upto or (only and not re.search(only, cid)):
            continue
        t0 = time.time()
        log = logs / f"{cid}.log"
        if cid in deferred:
            status, detail = deferred[cid].split(":", 1) if ":" in deferred[cid] else ("DEFERRED", deferred[cid])
            status, detail = status.strip(), detail.strip()
        elif kind == "cmd":
            code, out = run(arg, log)
            status, detail = ("PASS", "exit 0") if code == 0 else ("FAIL", (out.strip().splitlines() or [f"exit {code}"])[-1][:300])
        elif kind == "test":
            status, detail = test_check(arg, log)
        elif kind == "scene":
            status, detail = scene_check(arg, outdir, log)
        elif kind == "real":
            status, detail = real_check(arg, log)
        else:
            status, detail = "FAIL", f"unknown check kind {kind}"
        regression = status == "FAIL" and cid in baseline
        results[cid] = {"status": status, "milestone": ms, "feature": feature, "title": title, "detail": detail, "secs": round(time.time() - t0, 1), "regression": regression}
        print(f"{status:<8} {cid:<26} {title}" + (f"\n         -> {detail}" if status != "PASS" else "") + ("\n         -> REGRESSION: passed at an earlier milestone" if regression else ""), flush=True)

    counts = {s: sum(1 for r in results.values() if r["status"] == s) for s in ("PASS", "FAIL", "BLOCKED", "DEFERRED")}
    summary = {"run": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "milestone": label, "real_cli": REAL, "counts": counts, "results": results}
    if not only:
        (outdir / "verify.json").write_text(json.dumps(summary, indent=2) + "\n")
        rows = ["| Check | Feature | Result | Detail |", "|---|---|---|---|"]
        for cid, r in results.items():
            rows.append(f"| {cid} {r['title']} | {r['feature']} | **{r['status']}** | {r['detail'].replace('|', '/')} |")
        (outdir / "scorecard.md").write_text(f"# Loom verify: {label}\n\nRun {summary['run']} · real CLI checks {'on' if REAL else 'off'} · " + " · ".join(f"{k} {v}" for k, v in counts.items()) + "\n\n" + "\n".join(rows) + "\n")
        if counts["FAIL"] == 0 and want != "all":
            baseline_path.write_text(json.dumps(sorted(baseline | {c for c, r in results.items() if r["status"] == "PASS"}), indent=1) + "\n")
    print(f"\n{label}: " + "  ".join(f"{k} {v}" for k, v in counts.items()))
    sys.exit(1 if counts["FAIL"] else 0)


if __name__ == "__main__":
    main()
