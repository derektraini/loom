#!/usr/bin/env python3
"""Guardrail: Hub protocol TLA+ spec stays in sync with Rust source and passes TLC.

Default mode (Tier 1, wired into `bin/agent-cli` `STATIC_CHECKS`, ~30 ms):
  1. Reads the pinned Sync commit and Sync digest (SHA-256 over the sorted
     `HUB_PROTOCOL_FILES`) from `.claude/skills/verify-hub-protocol/SKILL.md`
     and `.claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla` and verifies
     both exist and match each other.
  2. Verifies `LoomHubProtocol.cfg` keeps every expected invariant and known open
     finding (never silently weakened).
  3. Compares the working-tree SHA-256 digest of `HUB_PROTOCOL_FILES` against the
     pinned Sync digest (surviving squash-merges, rebase-merges, and single-commit
     PRs where a branch commit SHA never reaches `main`). When drift occurs and
     the Sync commit exists in git, lists the exact changed files via `git diff`.
     Without `--strict`, digest drift prints a clear `WARN` and exits 0 so rebases
     do not fail purely on hash bumps; pass `--strict` to fail closed (exit 1)
     for releases or nightly checks.

TLC mode (`--run-tlc`, wired conditionally into `bin/agent-cli gate` when
`HUB_PROTOCOL_FILES` or `.tla`/`.cfg`/`view.mjs` change):
  1. Invokes the pstack `statechart` `sh` launcher (never `bun`) on
     `LoomHubProtocol.tla` / `LoomHubProtocol.cfg` / `view.mjs` in a temp directory.
     Fails closed if the runner is missing unless `LOOM_ALLOW_MISSING_TLC=1` is set
     explicitly (for CI or contributor machines without pstack/Java).
  2. Verifies state space stays under `MAX_STATES` (100,000) and `Rules not checked`
     is empty.
  3. Verifies every invariant in `EXPECTED_HOLDING_INVARIANTS` holds, no unexpected
     invariant breaks, and ratchets `KNOWN_OPEN_FINDINGS` when a baseline bug is fixed.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

HUB_PROTOCOL_FILES = (
    "crates/loom-core/src/hub/threads.rs",
    "crates/loom-core/src/hub/maint.rs",
    "crates/loom-core/src/hub/mod.rs",
    "crates/loom-core/src/hub/checkpoints.rs",
    "crates/loom-core/src/hub/pr.rs",
    "crates/loom-core/src/thread_fsm.rs",
)

SKILL_REL = ".claude/skills/verify-hub-protocol/SKILL.md"
SPEC_REL = ".claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla"
CFG_REL = ".claude/skills/verify-hub-protocol/spec/LoomHubProtocol.cfg"
VIEW_REL = ".claude/skills/verify-hub-protocol/spec/view.mjs"

TLA_SPEC_FILES = (SPEC_REL, CFG_REL, VIEW_REL)

EXPECTED_HOLDING_INVARIANTS = (
    "TypeOK",
    "SlotCeiling",
    "NoConcurrentPrep",
    "NoConcurrentMerge",
    "NoConcurrentRepoMerge",
    "NoWorkDuringMerge",
    "NoPausedWorker",
    "NoStrandedOutbox",
    "NoStrandedOutboxHealthy",
    "NoUnreconciledSending",
    "NoDeadlock",
)

# Open findings documented in verify-hub-protocol/SKILL.md. When a PR fixes one,
# remove it from here and promote it to EXPECTED_HOLDING_INVARIANTS to lock in the win.
KNOWN_OPEN_FINDINGS = ()

MAX_STATES = 100_000

SKILL_SYNC_RE = re.compile(r"^\s*-\s+\*\*Sync commit:\*\*\s+`([0-9a-f]{7,40})`", re.M)
TLA_SYNC_RE = re.compile(r"^\s*\*\s+Sync commit:\s+([0-9a-f]{7,40})\b", re.M)
SKILL_DIGEST_RE = re.compile(r"^\s*-\s+\*\*Sync digest:\*\*\s+`([0-9a-f]{64})`", re.M)
TLA_DIGEST_RE = re.compile(r"^\s*\*\s+Sync digest:\s+([0-9a-f]{64})\b", re.M)
CFG_INVARIANT_RE = re.compile(r"^\s*INVARIANT\s+([A-Za-z0-9_]+)\b", re.M)


def _git(root, args, timeout=30):
    try:
        p = subprocess.run(
            ["git", *args],
            cwd=str(root),
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return p.returncode, p.stdout or "", p.stderr or ""
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, "", str(e)


def compute_protocol_digest(root=ROOT):
    """Deterministic SHA-256 over sorted HUB_PROTOCOL_FILES paths and exact bytes."""
    root = Path(root)
    h = hashlib.sha256()
    missing = []
    for rel in sorted(HUB_PROTOCOL_FILES):
        p = root / rel
        if not p.is_file():
            missing.append(rel)
            continue
        data = p.read_bytes()
        h.update(rel.encode("utf-8"))
        h.update(b"\0")
        h.update(str(len(data)).encode("ascii"))
        h.update(b"\0")
        h.update(data)
        h.update(b"\0")
    if missing:
        return None, missing
    return h.hexdigest(), []


def parse_sync_commits(root=ROOT):
    root = Path(root)
    skill_path = root / SKILL_REL
    spec_path = root / SPEC_REL
    skill_sha = None
    spec_sha = None
    if skill_path.is_file():
        m = SKILL_SYNC_RE.search(skill_path.read_text(errors="ignore"))
        if m:
            skill_sha = m.group(1)
    if spec_path.is_file():
        m = TLA_SYNC_RE.search(spec_path.read_text(errors="ignore"))
        if m:
            spec_sha = m.group(1)
    return skill_sha, spec_sha


def parse_sync_digests(root=ROOT):
    root = Path(root)
    skill_path = root / SKILL_REL
    spec_path = root / SPEC_REL
    skill_digest = None
    spec_digest = None
    if skill_path.is_file():
        m = SKILL_DIGEST_RE.search(skill_path.read_text(errors="ignore"))
        if m:
            skill_digest = m.group(1)
    if spec_path.is_file():
        m = TLA_DIGEST_RE.search(spec_path.read_text(errors="ignore"))
        if m:
            spec_digest = m.group(1)
    return skill_digest, spec_digest


def parse_cfg_invariants(root=ROOT):
    cfg_path = Path(root) / CFG_REL
    if not cfg_path.is_file():
        return set()
    return set(CFG_INVARIANT_RE.findall(cfg_path.read_text(errors="ignore")))


def check_sync(root=ROOT, strict=False):
    root = Path(root)
    issues = []
    warnings = []

    skill_sha, spec_sha = parse_sync_commits(root)
    if not skill_sha:
        issues.append({
            "kind": "missing_sync_commit",
            "file": SKILL_REL,
            "detail": f"missing `- **Sync commit:** \\`<sha>\\`` in {SKILL_REL}",
        })
    if not spec_sha:
        issues.append({
            "kind": "missing_sync_commit",
            "file": SPEC_REL,
            "detail": f"missing `* Sync commit: <sha>` in {SPEC_REL}",
        })
    if skill_sha and spec_sha and skill_sha != spec_sha:
        issues.append({
            "kind": "sync_commit_mismatch",
            "file": SKILL_REL,
            "detail": f"SKILL.md Sync commit ({skill_sha[:12]}) != LoomHubProtocol.tla ({spec_sha[:12]})",
        })

    skill_digest, spec_digest = parse_sync_digests(root)
    if not skill_digest:
        issues.append({
            "kind": "missing_sync_digest",
            "file": SKILL_REL,
            "detail": f"missing `- **Sync digest:** \\`<sha256>\\`` in {SKILL_REL} (run `python3 scripts/check_tla_sync.py --print-digest`)",
        })
    if not spec_digest:
        issues.append({
            "kind": "missing_sync_digest",
            "file": SPEC_REL,
            "detail": f"missing `* Sync digest: <sha256>` in {SPEC_REL} (run `python3 scripts/check_tla_sync.py --print-digest`)",
        })
    if skill_digest and spec_digest and skill_digest != spec_digest:
        issues.append({
            "kind": "sync_digest_mismatch",
            "file": SKILL_REL,
            "detail": f"SKILL.md Sync digest ({skill_digest[:12]}) != LoomHubProtocol.tla ({spec_digest[:12]})",
        })

    cfg_invs = parse_cfg_invariants(root)
    required_cfg = (set(EXPECTED_HOLDING_INVARIANTS) - {"NoDeadlock"}) | set(KNOWN_OPEN_FINDINGS)
    missing_cfg = sorted(required_cfg - cfg_invs)
    if missing_cfg:
        issues.append({
            "kind": "missing_cfg_invariants",
            "file": CFG_REL,
            "detail": f"{CFG_REL} is missing invariant(s): {', '.join(missing_cfg)}",
        })

    sync_sha = skill_sha if (skill_sha and skill_sha == spec_sha) else None
    pinned_digest = skill_digest if (skill_digest and skill_digest == spec_digest) else None
    actual_digest, missing_protocol_files = compute_protocol_digest(root)
    changed_files = []

    if missing_protocol_files:
        issues.append({
            "kind": "missing_protocol_file",
            "file": missing_protocol_files[0],
            "files": missing_protocol_files,
            "detail": f"missing HUB_PROTOCOL_FILES file(s): {', '.join(missing_protocol_files)}",
        })
    elif pinned_digest and actual_digest != pinned_digest:
        # Enrich with git diff filenames when Sync commit is present in this repo's history.
        if sync_sha:
            rc_rev, _, _ = _git(root, ["rev-parse", "--verify", f"{sync_sha}^{{commit}}"])
            if rc_rev == 0:
                rc_diff, diff_out, _ = _git(root, ["diff", "--name-only", sync_sha, "--", *HUB_PROTOCOL_FILES])
                if rc_diff == 0:
                    changed_files = [l.strip() for l in diff_out.splitlines() if l.strip()]
        who = (
            f"{len(changed_files)} HUB_PROTOCOL_FILES file(s) changed ({', '.join(changed_files)})"
            if changed_files
            else f"HUB_PROTOCOL_FILES content digest drifted (pinned {pinned_digest[:12]}, actual {actual_digest[:12]})"
        )
        drift_item = {
            "kind": "hub_protocol_drift",
            "file": changed_files[0] if changed_files else HUB_PROTOCOL_FILES[0],
            "files": changed_files or list(HUB_PROTOCOL_FILES),
            "detail": (
                f"{who}. Update LoomHubProtocol.tla if protocol behavior changed, run "
                "`python3 scripts/check_tla_sync.py --run-tlc`, and update Sync commit and "
                f"Sync digest (`python3 scripts/check_tla_sync.py --print-digest`) in {SKILL_REL} and {SPEC_REL}."
            ),
        }
        if strict:
            issues.append(drift_item)
        else:
            warnings.append(drift_item)

    return {
        "ok": not issues,
        "strict": bool(strict),
        "sync_commit": sync_sha,
        "sync_digest": pinned_digest,
        "actual_digest": actual_digest,
        "changed_files": changed_files,
        "issues": issues,
        "warnings": warnings,
    }


def _version_key(path):
    # Extract numeric version components from pstack/<ver>/skills/... for proper semver sorting.
    parts = re.findall(r"\d+", str(path))
    return tuple(int(p) for p in parts)


def find_statechart_runner(home=None):
    override = os.environ.get("LOOM_STATECHART_BIN")
    if override:
        p = Path(override).expanduser()
        if p.is_file():
            return p
    home_dir = Path(home) if home is not None else Path.home()
    candidates = list(home_dir.glob(".claude/plugins/cache/*/pstack/*/skills/statechart/scripts/statechart"))
    if candidates:
        candidates.sort(key=_version_key)
        return candidates[-1]
    which = shutil.which("statechart")
    return Path(which) if which else None


def parse_statechart_report(text):
    states = None
    m_states = re.search(r"TLC reached ([0-9,]+) states", text)
    if m_states:
        states = int(m_states.group(1).replace(",", ""))

    holds = []
    m_holds = re.search(r"^## Rules that hold\s*\n([^\n#]+)", text, re.M)
    if m_holds:
        holds = [s.strip() for s in m_holds.group(1).split(",") if s.strip()]

    not_checked = []
    m_nc = re.search(r"^## Rules not checked\s*\n([^\n#]+)", text, re.M)
    if m_nc:
        not_checked = [s.strip() for s in m_nc.group(1).split(",") if s.strip()]

    breaks = re.findall(r"^## ([A-Za-z0-9_]+) breaks\b", text, re.M)

    return {
        "states": states,
        "holds": holds,
        "breaks": breaks,
        "not_checked": not_checked,
    }


def evaluate_tlc_report(parsed, max_states=MAX_STATES, expected_holding=EXPECTED_HOLDING_INVARIANTS, known_open=KNOWN_OPEN_FINDINGS):
    issues = []
    states = parsed.get("states")
    holds = parsed.get("holds") or []
    breaks = parsed.get("breaks") or []
    not_checked = parsed.get("not_checked") or []

    if states is None or (not holds and not breaks):
        issues.append({
            "kind": "tlc_parse_failed",
            "detail": "could not parse TLC state count and rule results from statechart report",
        })
        return {"ok": False, "issues": issues, **parsed}

    if states > max_states:
        issues.append({
            "kind": "state_cap_exceeded",
            "detail": f"TLC reached {states:,} states (cap is {max_states:,}); keep SYMMETRY Perms and bounded counters",
        })

    if not_checked:
        issues.append({
            "kind": "rules_not_checked",
            "detail": f"TLC left rule(s) unchecked: {', '.join(not_checked)}",
        })

    holds_set = set(holds)
    breaks_set = set(breaks)
    known_set = set(known_open)

    missing_holding = [r for r in expected_holding if r not in holds_set]
    if missing_holding:
        issues.append({
            "kind": "invariant_failed",
            "detail": f"expected-holding invariant(s) did not hold: {', '.join(missing_holding)}",
        })

    unexpected_breaks = [r for r in breaks if r not in known_set]
    if unexpected_breaks:
        issues.append({
            "kind": "unexpected_break",
            "detail": f"unexpected invariant violation(s): {', '.join(unexpected_breaks)}",
        })

    fixed_open = [r for r in known_open if r in holds_set and r not in breaks_set]
    if fixed_open:
        issues.append({
            "kind": "stale_known_finding",
            "detail": (
                f"known baseline finding(s) now hold: {', '.join(fixed_open)} — "
                "promote them from KNOWN_OPEN_FINDINGS to EXPECTED_HOLDING_INVARIANTS in "
                f"scripts/check_tla_sync.py and update {SKILL_REL} Baseline"
            ),
        })

    return {
        "ok": not issues,
        "states": states,
        "holds": holds,
        "breaks": breaks,
        "not_checked": not_checked,
        "issues": issues,
    }


def _allow_missing_tlc():
    return os.environ.get("LOOM_ALLOW_MISSING_TLC", "").strip().lower() in ("1", "true", "yes")


def run_tlc(root=ROOT, runner=None, timeout=120, allow_missing_runner=None):
    root = Path(root)
    runner_path = Path(runner) if runner is not None else find_statechart_runner()
    if runner_path is None or not runner_path.is_file():
        allow = _allow_missing_tlc() if allow_missing_runner is None else bool(allow_missing_runner)
        if allow:
            return {
                "ok": True,
                "skipped": True,
                "why": "statechart_runner_not_found",
                "runner": None,
                "issues": [],
            }
        return {
            "ok": False,
            "runner": None,
            "issues": [{
                "kind": "statechart_runner_not_found",
                "detail": (
                    "pstack statechart runner not found; install pstack, set "
                    "LOOM_STATECHART_BIN=/path/to/statechart, or pass LOOM_ALLOW_MISSING_TLC=1 "
                    "on machines without pstack/Java"
                ),
            }],
        }

    spec = root / SPEC_REL
    cfg = root / CFG_REL
    view = root / VIEW_REL
    for p in (spec, cfg, view):
        if not p.is_file():
            return {
                "ok": False,
                "runner": str(runner_path),
                "issues": [{
                    "kind": "missing_spec_file",
                    "detail": f"missing TLA+ file: {p.relative_to(root)}",
                }],
            }

    with tempfile.TemporaryDirectory(prefix="loom-tla-check-") as td:
        out_dir = Path(td) / "hub-check"
        cmd = [
            "/bin/sh",
            str(runner_path),
            str(spec),
            "--config",
            str(cfg),
            "--view",
            str(view),
            "--out",
            str(out_dir),
        ]
        try:
            proc = subprocess.run(cmd, cwd=str(root), capture_output=True, text=True, timeout=timeout)
        except (OSError, subprocess.TimeoutExpired) as e:
            return {
                "ok": False,
                "runner": str(runner_path),
                "issues": [{"kind": "tlc_exec_error", "detail": f"statechart runner failed: {e}"}],
            }

        report_path = out_dir / "report.md"
        report_text = report_path.read_text(errors="ignore") if report_path.is_file() else (proc.stdout + "\n" + proc.stderr)
        parsed = parse_statechart_report(report_text)
        res = evaluate_tlc_report(parsed)
        res["runner"] = str(runner_path)
        res["exit_code"] = proc.returncode
        if not res["ok"] and parsed["states"] is None:
            tail = (proc.stderr or proc.stdout).strip().splitlines()[-5:]
            if tail:
                res["issues"][0]["detail"] += f" ({' | '.join(tail)[:200]})"
        return res


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this repo)")
    ap.add_argument("--print-digest", action="store_true", help="print the current SHA-256 Sync digest for HUB_PROTOCOL_FILES")
    ap.add_argument("--run-tlc", action="store_true", help="run TLC via pstack statechart launcher and validate invariants")
    ap.add_argument("--strict", action="store_true", help="fail closed (exit 1) on HUB_PROTOCOL_FILES digest drift")
    ap.add_argument("--timeout", type=int, default=120, help="TLC timeout in seconds (default: 120)")
    ap.add_argument("--json", action="store_true", help="emit one JSON object on stdout")
    args = ap.parse_args(argv)

    if args.print_digest:
        digest, missing = compute_protocol_digest(args.root)
        if missing:
            print(f"tla_sync: missing HUB_PROTOCOL_FILES: {', '.join(missing)}", file=sys.stderr)
            sys.exit(1)
        if args.json:
            print(json.dumps({"ok": True, "digest": digest}))
        else:
            print(digest)
        sys.exit(0)

    if args.run_tlc:
        res = run_tlc(root=args.root, timeout=args.timeout)
        if args.json:
            print(json.dumps(res))
        elif res["ok"] and res.get("skipped"):
            print("tla_tlc: skipped (statechart runner not found; allowed via LOOM_ALLOW_MISSING_TLC=1)")
        elif res["ok"]:
            print(
                f"tla_tlc: ok ({res['states']:,} states, "
                f"{len(res['holds'])} holding invariants, "
                f"{len(res['breaks'])} known baseline finding(s))"
            )
        else:
            print(f"tla_tlc: failed ({len(res['issues'])} issue(s)):")
            for it in res["issues"]:
                print(f"  [{it['kind']}] {it['detail']}")
        sys.exit(0 if res["ok"] else 1)

    res = check_sync(root=args.root, strict=args.strict)
    if args.json:
        print(json.dumps(res))
    elif res["ok"] and res["warnings"]:
        w = res["warnings"][0]
        print(f"tla_sync: WARN ({len(res['warnings'])} drift warning(s); pass --strict to fail closed): {w['detail']}")
        for extra in res["warnings"][1:]:
            print(f"  WARN [{extra['kind']}] {extra['detail']}")
    elif res["ok"]:
        sha = (res["sync_commit"] or "")[:12]
        dig = (res["sync_digest"] or "")[:12]
        print(f"tla_sync: ok (HUB_PROTOCOL_FILES match digest {dig}, sync commit {sha}; {len(parse_cfg_invariants(args.root))} cfg invariants)")
    else:
        print(f"tla_sync: failed ({len(res['issues'])} issue(s)):")
        for it in res["issues"]:
            print(f"  [{it['kind']}] {it['detail']}")
        for w in res["warnings"]:
            print(f"  WARN [{w['kind']}] {w['detail']}")
    sys.exit(0 if res["ok"] else 1)


if __name__ == "__main__":
    main()
