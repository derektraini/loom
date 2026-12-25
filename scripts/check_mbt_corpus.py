#!/usr/bin/env python3
"""Deterministic MBT corpus replay against `tools/tear-hub-host`.

Replays every shrunk `tpbt1_` token in `fixtures/mbt-corpus.json` with
`tear test --replay <token> --twice --json` and verifies:
  1. Both replays complete and produce identical exchanges (`identical == true`).
  2. The token is not stale against the current action grammar (`staleToken == false`).
  3. Entries with `"expect": "pass"` pass (`status == "pass"`).
  4. Entries with `"expect": "known_fail"` reproduce their declared invariant; once fixed,
     the script fails with a ratchet prompt to flip `"expect"` to `"pass"`.
  5. Every op in `must_reach` has an effect in at least one replay (see `observed_ops`). This
     guards the pinned corpus only, not random campaigns.

Usage:
    python3 scripts/check_mbt_corpus.py --build          # build fakeagent + tear-hub-host, then replay
    python3 scripts/check_mbt_corpus.py                  # replay using existing binaries (builds if missing)
    python3 scripts/check_mbt_corpus.py --no-build       # never invoke cargo (fail if binaries missing)
    python3 scripts/check_mbt_corpus.py --json           # machine-readable JSON output
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import glob
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_CORPUS = ROOT / "fixtures" / "mbt-corpus.json"
# Standard skip/defer exit code recognized by scripts/verify.py (`cmd` checks -> DEFERRED).
EXIT_DEFERRED = 77


def resolve_target_dir(root=ROOT, override=None):
    if override:
        return Path(override)
    env_dir = os.environ.get("CARGO_TARGET_DIR")
    if env_dir:
        return Path(env_dir)
    own = root / ".loom-target"
    if own.is_file():
        return Path(own.read_text().strip())
    return root / "target"


def find_tear_cmd(override=None, npx_cache_root=None):
    """Resolve a local, offline `@anomaly/tear` CLI argv.

    Never falls back to `npx -y @anomaly/tear`, so offline/sandboxed environments and fresh
    runners never attempt a network download or hang waiting on npm.
    """
    if override:
        return [override]
    env_bin = os.environ.get("LOOM_TEAR_BIN")
    if env_bin:
        return [env_bin]
    on_path = shutil.which("tear")
    if on_path:
        return [on_path]
    cache_root = Path(npx_cache_root) if npx_cache_root is not None else (Path.home() / ".npm" / "_npx")
    candidates = sorted(
        (Path(p) for p in glob.glob(str(cache_root / "*" / "node_modules" / ".bin" / "tear"))),
        key=lambda p: p.stat().st_mtime if p.exists() else 0,
        reverse=True,
    )
    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return [str(cand)]
    return None


def clean_git_env(base_env=None):
    env = dict(os.environ if base_env is None else base_env)
    for k in list(env):
        if k == "GIT_CONFIG_COUNT" or k.startswith("GIT_CONFIG_KEY_") or k.startswith("GIT_CONFIG_VALUE_"):
            env.pop(k, None)
    env["GIT_CONFIG_GLOBAL"] = "/dev/null"
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    return env


def resolve_host_bin(corpus, target_dir, root=ROOT):
    bin_name = corpus.get("host_bin", "tear-hub-host")
    candidates = [
        Path(target_dir) / "debug" / bin_name,
        root / "tools" / "tear-hub-host" / "target" / "debug" / bin_name,
    ]
    for p in candidates:
        if p.is_file():
            return p
    return candidates[0]


def host_arg_without_spaces(host_bin, root=ROOT):
    """`tear --host` splits on whitespace, so pass a space-free relative path or symlink."""
    try:
        rel = os.path.relpath(host_bin, root)
        if " " not in rel:
            return rel, None
    except ValueError:
        pass
    if " " not in str(host_bin):
        return str(host_bin), None
    td = tempfile.TemporaryDirectory(prefix="loom-mbt-host-")
    link = Path(td.name) / host_bin.name
    os.symlink(host_bin, link)
    return str(link), td


def evaluate_replay(entry, payload, returncode):
    """Validate one `tear test --replay <token> --twice --json` response against `entry`."""
    eid = entry.get("id", "<unnamed>")
    expect = entry.get("expect", "pass")
    want_inv = entry.get("invariant")

    if not isinstance(payload, dict):
        return {
            "id": eid,
            "ok": False,
            "status": "error",
            "detail": f"{eid}: invalid JSON response from tear (exit {returncode})",
        }

    replays = payload.get("replays")
    identical = payload.get("identical")
    stale = payload.get("staleToken")
    status = payload.get("status")
    failure = payload.get("failure") or {}
    failed_inv = (failure.get("kind") or {}).get("name")

    if replays != 2 or identical is not True:
        return {
            "id": eid,
            "ok": False,
            "status": "nondeterministic",
            "detail": f"{eid}: replay was not deterministic (replays={replays}, identical={identical})",
        }
    if stale is True:
        return {
            "id": eid,
            "ok": False,
            "status": "stale_token",
            "detail": f"{eid}: token is stale against current tear-hub-host action grammar",
        }

    if expect == "pass":
        if status == "pass" and returncode == 0:
            return {
                "id": eid,
                "ok": True,
                "status": "pass",
                "detail": f"{eid}: passed deterministically (2/2 identical)",
            }
        return {
            "id": eid,
            "ok": False,
            "status": "regressed",
            "detail": f"{eid}: expected pass, got {status} (invariant={failed_inv or 'unknown'})",
        }

    if expect == "known_fail":
        if status == "pass":
            return {
                "id": eid,
                "ok": False,
                "status": "fixed_ratchet",
                "detail": f"{eid}: known_fail now PASSES — flip `expect` to `\"pass\"` in fixtures/mbt-corpus.json",
            }
        if want_inv and failed_inv != want_inv:
            return {
                "id": eid,
                "ok": False,
                "status": "wrong_invariant",
                "detail": f"{eid}: expected known_fail invariant `{want_inv}`, got `{failed_inv}`",
            }
        return {
            "id": eid,
            "ok": True,
            "status": "known_fail",
            "detail": f"{eid}: reproduced known_fail `{failed_inv or 'failure'}` deterministically (2/2 identical)",
        }

    return {
        "id": eid,
        "ok": False,
        "status": "bad_expect",
        "detail": f"{eid}: unknown expect value `{expect}` (use `pass` or `known_fail`)",
    }


def build_binaries(corpus, target_dir, root=ROOT):
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    manifest = corpus.get("host_manifest", "tools/tear-hub-host/Cargo.toml")
    cmds = [
        ["cargo", "build", "-p", "loom-fakeagent", "--bin", "fakeagent"],
        ["cargo", "build", "--manifest-path", manifest],
    ]
    for cmd in cmds:
        proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True)
        if proc.returncode != 0:
            tail = (proc.stderr or proc.stdout or "").strip().splitlines()[-8:]
            raise RuntimeError(f"build failed ({' '.join(cmd)}): " + " | ".join(tail))


# Ops that do nothing on a project without a thread.
NEEDS_THREAD = {
    "merge",
    "pause",
    "resume",
    "stop_thread",
    "crash_and_recover",
    "crash_mid_send",
    "start_thread_fail_prep",
}


def observed_ops(payload):
    """The `op`s that had an effect in a `tear test --replay --json` payload.

    An op counts only when the Hub accepted it, it had a thread to act on, `merge` reached
    `Landing` or `Resolved`, `resume` followed a paused project, and `inject_eio` led to a fault
    that fired.
    """
    if not isinstance(payload, dict):
        return set()
    pairs = []
    for item in payload.get("steps") or []:
        step, reply = item["step"], item["reply"]
        pairs.extend(zip(step["round"], reply) if "round" in step else [(step, reply)])
    fault_fired = any(reply.get("injected_faults", 0) > 0 for _, reply in pairs)
    ops = set()
    status = None
    for action, reply in pairs:
        op = action["op"]
        before, status = status, reply.get("project_status")
        if reply.get("ok") is False:
            continue
        if op in NEEDS_THREAD and not (reply.get("thread_count") or reply.get("threads")):
            continue
        if op == "merge" and reply.get("target_state") not in ("Landing", "Resolved"):
            continue
        if op == "resume" and before != "paused":
            continue
        if op == "inject_eio" and not fault_fired:
            continue
        ops.add(op)
    return ops


def evaluate_reachability(corpus_data, payloads):
    """Verify corpus-wide `Sometimes` reachability for every op listed in `must_reach`."""
    required = list(corpus_data.get("must_reach") or [])
    if not required:
        return {"ok": True, "required": [], "hit": [], "missing": []}
    hit = set()
    for payload in payloads:
        hit.update(observed_ops(payload))
    missing = [op for op in required if op not in hit]
    return {
        "ok": not missing,
        "required": required,
        "hit": sorted(hit),
        "missing": missing,
    }


def run_corpus(corpus_data, tear_cmd, host_bin, fakeagent_bin, root=ROOT, timeout=60):
    entries = corpus_data.get("entries", [])
    if not isinstance(entries, list) or not entries:
        return {"ok": False, "error": "corpus has no entries", "results": []}

    host_arg, tmp_dir = host_arg_without_spaces(Path(host_bin), root)
    env = clean_git_env()
    env["LOOM_FAKEAGENT_BIN"] = str(Path(fakeagent_bin).resolve())

    def replay_one(entry):
        test_id = entry["test"]
        token = entry["token"]
        cmd = [
            *tear_cmd,
            "test",
            "--host",
            host_arg,
            "--test",
            test_id,
            "--replay",
            token,
            "--twice",
            "--json",
        ]
        try:
            proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return (
                {
                    "id": entry.get("id", "<unnamed>"),
                    "ok": False,
                    "status": "timeout",
                    "detail": f"{entry.get('id', '<unnamed>')}: timed out after {timeout}s",
                },
                None,
            )

        payload = None
        raw = proc.stdout.strip()
        if raw:
            try:
                payload = json.loads(raw)
            except ValueError:
                payload = None
        row = evaluate_replay(entry, payload, proc.returncode)
        if not row["ok"] and payload is None and proc.stderr.strip():
            row["detail"] += f" ({proc.stderr.strip().splitlines()[0][:120]})"
        return (row, payload)

    try:
        with ThreadPoolExecutor(max_workers=min(len(entries), 4)) as ex:
            pairs = list(ex.map(replay_one, entries))
    finally:
        if tmp_dir is not None:
            tmp_dir.cleanup()

    rows = [r for r, _ in pairs]
    payloads = [p for _, p in pairs]
    reach = evaluate_reachability(corpus_data, payloads)
    ok = all(r["ok"] for r in rows) and reach["ok"]

    return {
        "ok": ok,
        "count": len(rows),
        "failed": sum(1 for r in rows if not r["ok"]),
        "reachability": reach,
        "results": rows,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--corpus", default=str(DEFAULT_CORPUS), help="path to mbt-corpus.json")
    ap.add_argument("--target-dir", default=None, help="override cargo target dir")
    ap.add_argument("--tear-bin", default=None, help="override path to tear CLI")
    ap.add_argument("--build", action="store_true", help="build fakeagent and tear-hub-host before replay")
    ap.add_argument("--no-build", action="store_true", help="never invoke cargo even if binaries are missing")
    ap.add_argument(
        "--allow-missing-tear",
        action="store_true",
        help="exit 77 (DEFERRED) instead of failing when no local tear CLI is installed",
    )
    ap.add_argument("--timeout", type=int, default=60, help="seconds per token replay")
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args()

    corpus_path = Path(args.corpus)
    if not corpus_path.is_file():
        msg = f"missing corpus file: {corpus_path}"
        if args.json:
            print(json.dumps({"ok": False, "error": msg}))
        else:
            print(f"FAIL: {msg}", file=sys.stderr)
        return 1

    # Check for a local tear CLI before building tear-hub-host so offline/fresh runners defer
    # immediately without spending build time or touching npm.
    tear_cmd = find_tear_cmd(args.tear_bin)
    if not tear_cmd:
        msg = "local tear CLI not found (install `@anomaly/tear` or set LOOM_TEAR_BIN; no network fallback)"
        if args.allow_missing_tear:
            if args.json:
                print(json.dumps({"ok": True, "deferred": True, "reason": msg}))
            else:
                print(f"DEFERRED: {msg}")
            return EXIT_DEFERRED
        if args.json:
            print(json.dumps({"ok": False, "error": msg}))
        else:
            print(f"FAIL: {msg}", file=sys.stderr)
        return 1

    corpus_data = json.loads(corpus_path.read_text())
    target_dir = resolve_target_dir(ROOT, args.target_dir)
    fakeagent_bin = target_dir / "debug" / "fakeagent"
    host_bin = resolve_host_bin(corpus_data, target_dir, ROOT)

    need_build = args.build or (not args.no_build and (not fakeagent_bin.is_file() or not host_bin.is_file()))
    if need_build:
        try:
            build_binaries(corpus_data, target_dir, ROOT)
        except RuntimeError as e:
            if args.json:
                print(json.dumps({"ok": False, "error": str(e)}))
            else:
                print(f"FAIL: {e}", file=sys.stderr)
            return 1
        host_bin = resolve_host_bin(corpus_data, target_dir, ROOT)

    if not fakeagent_bin.is_file() or not host_bin.is_file():
        msg = f"missing binaries (fakeagent={fakeagent_bin.is_file()}, host={host_bin.is_file()}); pass --build"
        if args.json:
            print(json.dumps({"ok": False, "error": msg}))
        else:
            print(f"FAIL: {msg}", file=sys.stderr)
        return 1

    report = run_corpus(corpus_data, tear_cmd, host_bin, fakeagent_bin, ROOT, timeout=args.timeout)
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        for row in report.get("results", []):
            tag = "OK" if row["ok"] else "FAIL"
            print(f"{tag}: {row['detail']}")
        reach = report.get("reachability") or {}
        if reach.get("required") and not reach.get("ok", True):
            print(f"FAIL: missing must_reach ops: {', '.join(reach.get('missing', []))}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
