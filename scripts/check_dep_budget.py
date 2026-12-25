#!/usr/bin/env python3
"""Guardrail: ratchet Cargo.lock crate count and duplicate versions against a baseline JSON.

Prevents silent dependency sprawl and version-duplication creep:
  - `max_crates`: total `[[package]]` entries in `Cargo.lock`
  - `max_duplicate_crates`: number of crate names resolved to >1 version
  - `max_duplicate_versions`: total extra versions across duplicated crates (`sum(count - 1)`)

Any increase above the checked-in baseline (`scripts/dep_budget.baseline.json`) fails.
To intentionally update the baseline after reviewing a dependency change, run:
    python3 scripts/check_dep_budget.py --update
"""
import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path

try:
    import tomllib
except ImportError:  # pragma: no cover - Python < 3.11 fallback
    tomllib = None

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_LOCK = ROOT / "Cargo.lock"
DEFAULT_BASELINE = ROOT / "scripts/dep_budget.baseline.json"

PKG_RE = re.compile(r'\[\[package\]\]\s*\nname\s*=\s*"([^"]+)"\s*\nversion\s*=\s*"([^"]+)"')


def parse_cargo_lock(lock_path=DEFAULT_LOCK):
    """Parse Cargo.lock and return dependency count metrics."""
    text = Path(lock_path).read_text(encoding="utf-8")
    if tomllib is not None:
        data = tomllib.loads(text)
        pkgs = [(p["name"], p["version"]) for p in data.get("package", [])]
    else:
        pkgs = PKG_RE.findall(text)

    counts = Counter(name for name, _ in pkgs)
    duplicates = {}
    for name, count in sorted(counts.items()):
        if count > 1:
            duplicates[name] = sorted(v for n, v in pkgs if n == name)

    return {
        "crates": len(pkgs),
        "unique_crates": len(counts),
        "duplicate_crates": len(duplicates),
        "duplicate_versions": sum(len(vs) - 1 for vs in duplicates.values()),
        "duplicates": duplicates,
    }


def check_budget(lock_path=DEFAULT_LOCK, baseline_path=DEFAULT_BASELINE):
    """Compare Cargo.lock metrics against the checked-in baseline JSON."""
    lock_path = Path(lock_path)
    baseline_path = Path(baseline_path)
    if not lock_path.is_file():
        return {"ok": False, "errors": [f"missing lockfile: {lock_path}"]}
    if not baseline_path.is_file():
        return {"ok": False, "errors": [f"missing baseline: {baseline_path}"]}

    metrics = parse_cargo_lock(lock_path)
    try:
        baseline = json.loads(baseline_path.read_text(encoding="utf-8"))
    except ValueError as e:
        return {"ok": False, "errors": [f"invalid baseline JSON ({baseline_path}): {e}"], "metrics": metrics}

    errors = []
    checks = [
        ("crates", "max_crates", "total Cargo.lock crate count"),
        ("duplicate_crates", "max_duplicate_crates", "duplicated crate names"),
        ("duplicate_versions", "max_duplicate_versions", "extra duplicate crate versions"),
    ]
    can_tighten = []
    for key, max_key, label in checks:
        if max_key not in baseline or not isinstance(baseline[max_key], int):
            errors.append(f"baseline missing integer `{max_key}`")
            continue
        actual = metrics[key]
        limit = baseline[max_key]
        if actual > limit:
            errors.append(
                f"{label} grew from {limit} to {actual} (+{actual - limit}); "
                "trim dependencies or intentionally bump scripts/dep_budget.baseline.json with --update"
            )
        elif actual < limit:
            can_tighten.append(f"{max_key}:{limit}->{actual}")

    return {
        "ok": len(errors) == 0,
        "metrics": {
            "crates": metrics["crates"],
            "unique_crates": metrics["unique_crates"],
            "duplicate_crates": metrics["duplicate_crates"],
            "duplicate_versions": metrics["duplicate_versions"],
        },
        "baseline": baseline,
        "errors": errors,
        "can_tighten": can_tighten,
    }


def write_baseline(lock_path=DEFAULT_LOCK, baseline_path=DEFAULT_BASELINE):
    metrics = parse_cargo_lock(lock_path)
    data = {
        "max_crates": metrics["crates"],
        "max_duplicate_crates": metrics["duplicate_crates"],
        "max_duplicate_versions": metrics["duplicate_versions"],
    }
    Path(baseline_path).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return data


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--lock", default=str(DEFAULT_LOCK), help="path to Cargo.lock")
    ap.add_argument("--baseline", default=str(DEFAULT_BASELINE), help="path to baseline JSON")
    ap.add_argument("--update", action="store_true", help="update baseline JSON from current Cargo.lock")
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args(argv)

    if args.update:
        data = write_baseline(args.lock, args.baseline)
        if args.json:
            print(json.dumps({"ok": True, "updated": data}))
        else:
            print(f"dep_budget: updated {args.baseline} ({data})")
        return 0

    res = check_budget(args.lock, args.baseline)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1
    if not res["ok"]:
        print(f"dep_budget: {len(res['errors'])} budget error(s):")
        for e in res["errors"]:
            print(f"  {e}")
        return 1
    m = res["metrics"]
    b = res["baseline"]
    hint = f" (can tighten: {', '.join(res['can_tighten'])})" if res["can_tighten"] else ""
    print(
        f"dep_budget: ok (crates={m['crates']}/{b['max_crates']}, "
        f"dup_crates={m['duplicate_crates']}/{b['max_duplicate_crates']}, "
        f"dup_versions={m['duplicate_versions']}/{b['max_duplicate_versions']}){hint}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
