#!/usr/bin/env python3
"""loom-core (and the crates it builds on) never depend on Rune.

The model, hub and protocol code must stay UI-free so it can be tested without a window, run in
`loomctl` and the launchd runner, and be reasoned about on its own. This walks the resolved
dependency graph in Cargo.lock (normal, build and dev edges alike) from `loom-core`,
`loom-engine` and `loom-fakeagent`, and fails if any Rune crate, Rune fork or GPU/windowing crate
is reachable. It also fails on a `rune` / `rune_kit` path in their sources, which would otherwise
only surface as a compile error once someone added the dependency.
"""
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
MODEL_CRATES = ("loom-core", "loom-engine", "loom-fakeagent")
FORBIDDEN = re.compile(r"^(rune(-.*)?|wgpu(-.*)?|naga|winit|parley(_.*)?|accesskit(_.*)?|sctk-adwaita)$")
SOURCE_REF = re.compile(r"\b(rune|rune_kit|rune_notify)::")


def graph():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    deps = {}
    for pkg in lock["package"]:
        deps.setdefault(pkg["name"], set()).update(d.split(" ")[0] for d in pkg.get("dependencies", []))
    return deps


def check() -> list[str]:
    deps, problems = graph(), []
    for root in MODEL_CRATES:
        seen, stack, parent = {root}, [root], {}
        while stack:
            n = stack.pop()
            for d in deps.get(n, ()):
                if d in seen:
                    continue
                seen.add(d)
                parent[d] = n
                if FORBIDDEN.match(d):
                    chain, c = [d], d
                    while c in parent:
                        c = parent[c]
                        chain.append(c)
                    problems.append(f"{root} reaches {d}: {' -> '.join(reversed(chain))}")
                else:
                    stack.append(d)
    for crate in MODEL_CRATES:
        for f in sorted((ROOT / "crates" / crate).rglob("*.rs")):
            for i, line in enumerate(f.read_text(errors="ignore").splitlines(), 1):
                if SOURCE_REF.search(line) and not line.lstrip().startswith("//"):
                    problems.append(f"{f.relative_to(ROOT)}:{i} names a Rune path")
    return problems


def main() -> int:
    problems = check()
    if not problems:
        print("model-no-rune=ok")
        return 0
    for p in problems:
        print(f"why={p}")
    print("fix=keep UI types in loom-app; pass plain data across the bridge")
    return 1


if __name__ == "__main__":
    sys.exit(main())
