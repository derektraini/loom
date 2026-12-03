#!/usr/bin/env python3
"""Rune pins move in lockstep.

Cargo does not inherit `[patch.crates-io]` from a git dependency, so Loom repeats Rune's patch
table itself. Three files must agree, or a build silently mixes two Rune commits (or links a
published crate where Rune expects its fork):

  1. Cargo.toml              `[workspace.dependencies]` rune / rune-kit / rune-notify and every
                             `[patch.crates-io]` entry: one git URL, one rev.
  2. scripts/rune-Cargo.toml an offline snapshot of upstream Rune's own `[patch.crates-io]` at that
                             rev (written by `scripts/ingest_rune.py bump`). Loom must patch exactly
                             the crates Rune patches.
  3. Cargo.lock              every package whose source is the Rune repo resolves to that rev.

Exit 0 when they agree; otherwise prints one `why=` / `fix=` pair per problem and exits 1.
"""
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
RUNE_URL = "https://github.com/anomalyco/rune"
RUNE_CRATES = ("rune", "rune-kit", "rune-notify")
FIX = "run `scripts/ingest_rune.py bump <rev>` (or edit all three files to one rev)"


def git_pin(entry, where):
    if not isinstance(entry, dict) or "git" not in entry:
        return None, f"{where} is not a git dependency"
    url, rev = entry["git"].rstrip("/"), entry.get("rev")
    if url != RUNE_URL:
        return None, f"{where} points at {url}, not {RUNE_URL}"
    if not rev or not re.fullmatch(r"[0-9a-f]{40}", rev):
        return None, f"{where} has no full 40-character rev"
    return rev, None


def check(root: pathlib.Path = ROOT) -> list[str]:
    problems: list[str] = []
    cargo = tomllib.loads((root / "Cargo.toml").read_text())
    deps = cargo.get("workspace", {}).get("dependencies", {})
    patch = cargo.get("patch", {}).get("crates-io", {})

    revs: dict[str, str] = {}
    for name in RUNE_CRATES:
        if name not in deps:
            problems.append(f"Cargo.toml [workspace.dependencies] has no `{name}`")
            continue
        rev, err = git_pin(deps[name], f"[workspace.dependencies] {name}")
        if err:
            problems.append(f"Cargo.toml {err}")
        else:
            revs[f"dependency {name}"] = rev
    for name, entry in patch.items():
        rev, err = git_pin(entry, f"[patch.crates-io] {name}")
        if err:
            problems.append(f"Cargo.toml {err}")
        else:
            revs[f"patch {name}"] = rev
    distinct = sorted(set(revs.values()))
    if len(distinct) > 1:
        lines = ", ".join(f"{k}@{v[:10]}" for k, v in sorted(revs.items()))
        problems.append(f"Cargo.toml pins more than one Rune rev: {lines}")
    pin = distinct[0] if len(distinct) == 1 else None

    snap_path = root / "scripts" / "rune-Cargo.toml"
    if not snap_path.exists():
        problems.append("scripts/rune-Cargo.toml (the snapshot of Rune's [patch.crates-io]) is missing")
    else:
        snap_text = snap_path.read_text()
        snap = tomllib.loads(snap_text)
        m = re.search(r"^# rune-rev: ([0-9a-f]{40})$", snap_text, re.M)
        if not m:
            problems.append("scripts/rune-Cargo.toml has no `# rune-rev: <sha>` header")
        elif pin and m.group(1) != pin:
            problems.append(f"scripts/rune-Cargo.toml is a snapshot of {m.group(1)[:10]}, Cargo.toml pins {pin[:10]}")
        upstream = set(snap.get("patch", {}).get("crates-io", {}))
        ours = set(patch)
        for name in sorted(upstream - ours):
            problems.append(f"Rune patches `{name}` but Cargo.toml [patch.crates-io] does not")
        for name in sorted(ours - upstream):
            problems.append(f"Cargo.toml patches `{name}` but Rune (scripts/rune-Cargo.toml) does not")

    lock = tomllib.loads((root / "Cargo.lock").read_text())
    lock_revs: dict[str, set[str]] = {}
    for pkg in lock.get("package", []):
        src = pkg.get("source", "")
        if not src.startswith("git+" + RUNE_URL):
            continue
        frag = src.rsplit("#", 1)[-1]
        lock_revs.setdefault(frag, set()).add(pkg["name"])
    if not lock_revs:
        problems.append("Cargo.lock has no package from the Rune repo")
    for rev, names in sorted(lock_revs.items()):
        if pin and rev != pin:
            problems.append(f"Cargo.lock resolves {', '.join(sorted(names))} to {rev[:10]}, Cargo.toml pins {pin[:10]}")
    if len(lock_revs) > 1:
        problems.append(f"Cargo.lock mixes {len(lock_revs)} Rune commits")
    return problems


def main() -> int:
    problems = check()
    if not problems:
        print("rune-pins=ok")
        return 0
    for p in problems:
        print(f"why={p}")
    print(f"fix={FIX}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
