#!/usr/bin/env python3
"""Release binary-size ratchet for `loom` and `loomctl`.

Measures release binaries in `$CARGO_TARGET_DIR/release/` (or `<repo>/target/release/`)
against `scripts/size.baseline.json` and fails if any binary grows by more than
`max_growth_pct` (+2%) OR `max_growth_bytes` (+512 KiB) without an explicit baseline update.

Usage:
    python3 scripts/check_binary_size.py                  # check existing release binaries
    python3 scripts/check_binary_size.py --build          # build release binaries first, then check
    python3 scripts/check_binary_size.py --update-baseline  # record current release sizes as baseline
    python3 scripts/check_binary_size.py --json           # machine-readable JSON output
"""
import argparse
import json
import math
import os
import shlex
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BASELINE = ROOT / "scripts" / "size.baseline.json"
DEFAULT_MAX_GROWTH_PCT = 2.0
DEFAULT_MAX_GROWTH_BYTES = 512 * 1024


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


def fmt_mb(num_bytes):
    return f"{num_bytes / (1024 * 1024):.2f} MiB"


def fmt_delta(delta_bytes, baseline_bytes):
    sign = "+" if delta_bytes >= 0 else "-"
    abs_b = abs(delta_bytes)
    pct = (delta_bytes / baseline_bytes * 100.0) if baseline_bytes > 0 else 0.0
    if abs_b >= 1024 * 1024:
        human = f"{abs_b / (1024 * 1024):.2f} MiB"
    elif abs_b >= 1024:
        human = f"{abs_b / 1024:.1f} KiB"
    else:
        human = f"{abs_b} B"
    return f"{sign}{human} ({pct:+.2f}%)"


def check_sizes(baseline_data, target_dir):
    """Compare release binaries in `target_dir/release/` against `baseline_data`.

    Pure filesystem read (no cargo invocation). Returns a structured result dict.
    """
    max_pct = float(baseline_data.get("max_growth_pct", DEFAULT_MAX_GROWTH_PCT))
    max_abs = int(baseline_data.get("max_growth_bytes", DEFAULT_MAX_GROWTH_BYTES))
    profile = str(baseline_data.get("profile", "release"))
    binaries = baseline_data.get("binaries", {})
    if not isinstance(binaries, dict) or not binaries:
        return {
            "ok": False,
            "error": "baseline has no `binaries` entries",
            "results": [],
        }

    release_dir = Path(target_dir) / profile
    rows = []
    ok = True

    for name, spec in binaries.items():
        base_bytes = int(spec["bytes"])
        build_cmd = spec.get("build") or f"cargo build --release -p {name}"
        bin_path = release_dir / name
        if not bin_path.is_file():
            ok = False
            rows.append({
                "binary": name,
                "ok": False,
                "status": "missing",
                "path": str(bin_path),
                "baseline_bytes": base_bytes,
                "actual_bytes": None,
                "delta_bytes": None,
                "delta_pct": None,
                "detail": f"missing release binary at {bin_path}; run `{build_cmd}` or pass `--build`",
            })
            continue

        actual_bytes = bin_path.stat().st_size
        delta_bytes = actual_bytes - base_bytes
        delta_pct = (delta_bytes / base_bytes * 100.0) if base_bytes > 0 else 0.0
        pct_limit_bytes = math.floor(base_bytes * (max_pct / 100.0))
        allowed_growth = min(pct_limit_bytes, max_abs)
        exceeded = delta_bytes > allowed_growth

        if exceeded:
            ok = False
            reasons = []
            if delta_bytes > pct_limit_bytes:
                reasons.append(f"+{delta_pct:.2f}% > +{max_pct:.2f}%")
            if delta_bytes > max_abs:
                reasons.append(f"+{delta_bytes} B > +{max_abs} B ({max_abs // 1024} KiB)")
            detail = (
                f"{name}: {actual_bytes:,} B ({fmt_mb(actual_bytes)}) vs baseline {base_bytes:,} B "
                f"[{fmt_delta(delta_bytes, base_bytes)}] exceeds ceiling ({'; '.join(reasons)})"
            )
            status = "regressed"
        else:
            detail = (
                f"{name}: {actual_bytes:,} B ({fmt_mb(actual_bytes)}) vs baseline {base_bytes:,} B "
                f"[{fmt_delta(delta_bytes, base_bytes)}, limit +{allowed_growth:,} B]"
            )
            status = "ok"

        rows.append({
            "binary": name,
            "ok": not exceeded,
            "status": status,
            "path": str(bin_path),
            "baseline_bytes": base_bytes,
            "actual_bytes": actual_bytes,
            "delta_bytes": delta_bytes,
            "delta_pct": round(delta_pct, 3),
            "allowed_growth_bytes": allowed_growth,
            "detail": detail,
        })

    return {
        "ok": ok,
        "max_growth_pct": max_pct,
        "max_growth_bytes": max_abs,
        "target_dir": str(target_dir),
        "results": rows,
    }


def build_binaries(baseline_data, root=ROOT):
    """Run each binary's declared release build command sequentially."""
    binaries = baseline_data.get("binaries", {})
    for name, spec in binaries.items():
        build_cmd = spec.get("build")
        if not build_cmd:
            continue
        argv = shlex.split(build_cmd)
        proc = subprocess.run(argv, cwd=root)
        if proc.returncode != 0:
            raise RuntimeError(f"build failed for `{name}` (exit {proc.returncode}): {build_cmd}")


def update_baseline(baseline_path, baseline_data, target_dir):
    profile = str(baseline_data.get("profile", "release"))
    release_dir = Path(target_dir) / profile
    updated = json.loads(json.dumps(baseline_data))
    for name, spec in updated.get("binaries", {}).items():
        bin_path = release_dir / name
        if not bin_path.is_file():
            raise RuntimeError(
                f"cannot update baseline: missing {bin_path}; run `{spec.get('build', 'cargo build --release')}` first"
            )
        spec["bytes"] = bin_path.stat().st_size
    Path(baseline_path).write_text(json.dumps(updated, indent=2) + "\n")
    return updated


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--baseline", default=str(DEFAULT_BASELINE), help="path to size.baseline.json")
    ap.add_argument("--target-dir", default=None, help="override cargo target dir")
    ap.add_argument("--build", action="store_true", help="build release binaries before measuring")
    ap.add_argument("--update-baseline", action="store_true", help="write current release sizes to baseline")
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args()

    baseline_path = Path(args.baseline)
    if not baseline_path.is_file():
        msg = f"missing baseline file: {baseline_path}"
        if args.json:
            print(json.dumps({"ok": False, "error": msg}))
        else:
            print(f"FAIL: {msg}", file=sys.stderr)
        return 1

    baseline_data = json.loads(baseline_path.read_text())
    target_dir = resolve_target_dir(ROOT, args.target_dir)

    if args.build:
        try:
            build_binaries(baseline_data, ROOT)
        except RuntimeError as e:
            if args.json:
                print(json.dumps({"ok": False, "error": str(e)}))
            else:
                print(f"FAIL: {e}", file=sys.stderr)
            return 1

    if args.update_baseline:
        try:
            updated = update_baseline(baseline_path, baseline_data, target_dir)
        except RuntimeError as e:
            if args.json:
                print(json.dumps({"ok": False, "error": str(e)}))
            else:
                print(f"FAIL: {e}", file=sys.stderr)
            return 1
        if args.json:
            print(json.dumps({"ok": True, "updated": str(baseline_path), "baseline": updated}))
        else:
            print(f"updated {baseline_path}:")
            for name, spec in updated["binaries"].items():
                print(f"  {name}: {spec['bytes']:,} B ({fmt_mb(spec['bytes'])})")
        return 0

    report = check_sizes(baseline_data, target_dir)
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        for row in report.get("results", []):
            tag = "OK" if row["ok"] else "FAIL"
            print(f"{tag}: {row['detail']}")
        if not report["ok"]:
            print(
                "hint: if size growth is intentional, run `python3 scripts/check_binary_size.py --update-baseline`",
                file=sys.stderr,
            )
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
