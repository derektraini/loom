#!/usr/bin/env python3
"""Render one fixture scene headless and assert things about its element tree.

    scripts/scene_assert.py SCENE [--size WxH] [--themes light,dark] [--name NAME] ASSERTION...

Phase 4 uses this for acceptance that a scene check (keys present, PNG drawn) cannot state:
"this sentence is on screen exactly once", "no decision buttons outside the thread panel",
"every icon-only control has a tooltip", "nothing in the strip crosses its right edge". The
renders land in evidence/phase4/scenes/ as <name>-<theme>.png + <name>.json, so the same run
that proves the rule leaves the picture of it.

Assertions (KEY is an element key; a `*` makes it a glob over keys):

    has:KEY               at least one element has that key
    absent:KEY            no element has that key
    count:KEY=N           exactly N elements match
    text:KEY~WORDS        some element matching KEY shows text containing WORDS
    says:WORDS=N          exactly N visible text elements contain WORDS (N may be 0)
    help:KEY              every element matching KEY carries a non-empty tooltip (help)
    inside:KEY<OUTER      every element matching KEY lies within the rect of OUTER
    expr:PYTHON           a Python expression that must be truthy. In scope: els (list of
                          element dicts), el(key), rect(key) -> [x, y, w, h], keys(glob),
                          texts(glob) -> [str], shown(words) -> count, vw, vh

Exit 0 when every assertion holds in every theme; otherwise each failure is printed and the
exit code is 1. A scene that fails to render is a failure, never a skip.
"""
import fnmatch
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The build folder, as scripts/env.sh chooses it: the environment, else this worktree's own
# `.loom-target`, else `<checkout>/target`. Without the middle step a run from a shell that has not
# sourced env.sh would quietly render with another checkout's binary.
_own = ROOT / ".loom-target"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or (_own.read_text().strip() if _own.exists() else ROOT / "target"))
LOOM = TARGET / "debug" / "loom"
OUT = ROOT / "evidence" / "phase4" / "scenes"


def visible(e):
    r = e.get("rect") or [0, 0, 0, 0]
    return r[2] > 0 and r[3] > 0 and e.get("opacity", 1.0) > 0.01 and not e.get("exiting")


def check(tree, assertion):
    els = [e for e in tree.get("elements", [])]
    vw, vh = (tree.get("viewport") or [1280.0, 800.0])[:2]

    def keys(glob):
        return [e for e in els if e.get("key") and fnmatch.fnmatchcase(e["key"], glob)]

    def el(key):
        m = keys(key)
        return m[0] if m else None

    def rect(key):
        e = el(key)
        return e["rect"] if e else None

    def under(glob):
        """Elements matching the glob and everything drawn inside them (by path)."""
        roots = [e["path"] for e in keys(glob)]
        return [e for e in els if any(e.get("path") == p or (e.get("path") or "").startswith(p + "/") for p in roots)]

    def texts(glob):
        return [e["text"] for e in under(glob) if e.get("text") and visible(e)]

    def shown(words):
        return sum(1 for e in els if e.get("text") and words in e["text"] and visible(e))

    kind, _, arg = assertion.partition(":")
    if kind == "has":
        return bool(keys(arg)) or f"no element with key {arg}"
    if kind == "absent":
        found = [e["key"] for e in keys(arg)]
        return not found or f"{arg} is present: {found[:6]}"
    if kind == "count":
        key, _, n = arg.rpartition("=")
        got = len(keys(key))
        return got == int(n) or f"{key}: {got} element(s), expected {n}"
    if kind == "text":
        key, _, words = arg.partition("~")
        got = texts(key)
        return any(words in t for t in got) or f"{key} does not say {words!r} (it says {got[:6]})"
    if kind == "says":
        words, _, n = arg.rpartition("=")
        got = shown(words)
        return got == int(n) or f"{words!r} is on screen {got} time(s), expected {n}"
    if kind == "help":
        m = keys(arg)
        if not m:
            return f"no element with key {arg}"
        bare = [e["key"] for e in m if not (e.get("help") or "").strip()]
        return not bare or f"no tooltip on: {bare[:8]}"
    if kind == "inside":
        key, _, outer = arg.partition("<")
        o = rect(outer)
        if not o:
            return f"no element with key {outer}"
        m = [e for e in keys(key) if visible(e)]
        if not m:
            return f"no visible element with key {key}"
        out = [e["key"] for e in m if e["rect"][0] < o[0] - 0.5 or e["rect"][1] < o[1] - 0.5 or e["rect"][0] + e["rect"][2] > o[0] + o[2] + 0.5 or e["rect"][1] + e["rect"][3] > o[1] + o[3] + 0.5]
        return not out or f"outside {outer}: {out[:6]}"
    if kind == "expr":
        try:
            ok = eval(arg, {"els": els, "el": el, "rect": rect, "keys": keys, "texts": texts, "shown": shown, "under": under, "visible": visible, "vw": vw, "vh": vh})
        except Exception as ex:  # an assertion that cannot be evaluated has not held
            return f"expr raised {type(ex).__name__}: {ex}"
        return bool(ok) or f"expr is false: {arg}"
    return f"unknown assertion kind {kind!r}"


def main():
    args = sys.argv[1:]
    if not args or args[0].startswith("-"):
        print(__doc__)
        sys.exit(2)
    scene, size, themes, name, assertions = args[0], "1280x800", ["light", "dark"], None, []
    i = 1
    while i < len(args):
        if args[i] == "--size":
            size, i = args[i + 1], i + 2
        elif args[i] == "--themes":
            themes, i = args[i + 1].split(","), i + 2
        elif args[i] == "--name":
            name, i = args[i + 1], i + 2
        else:
            assertions.append(args[i])
            i += 1
    name = name or (scene if size == "1280x800" else f"{scene}-{size}")
    index_path = os.environ.get("LOOM_SCENE_INDEX")
    scene_index = {}
    if index_path and Path(index_path).is_file():
        try:
            scene_index = json.loads(Path(index_path).read_text())
        except (OSError, ValueError):
            scene_index = {}
    OUT.mkdir(parents=True, exist_ok=True)
    failures = []
    for theme in themes:
        idx_key = f"{scene}|{size}|{theme}"
        pre = Path(scene_index[idx_key]) if idx_key in scene_index else None
        if pre is not None and pre.is_file():
            tree = pre
        else:
            png, tree = OUT / f"{name}-{theme}.png", OUT / f"{name}-{theme}.json"
            cmd = [str(LOOM), "--scene", scene, "--snap", str(png), "--tree", str(tree), "--theme", theme, "--settle", "--size", size, "--scale", "2"]
            p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=120)
            if p.returncode != 0 or not png.exists() or not tree.exists():
                failures.append(f"{theme}: render failed (exit {p.returncode}) {(p.stdout + p.stderr)[-300:]}")
                continue
        t = json.loads(tree.read_text())
        if t.get("warnings"):
            failures.append(f"{theme}: {len(t['warnings'])} rune warning(s): {json.dumps(t['warnings'])[:200]}")
        for a in assertions:
            r = check(t, a)
            if r is not True:
                failures.append(f"{theme}: {a}: {r}")
    if failures:
        print(f"{scene} ({size}): {len(failures)} failure(s)")
        for f in failures:
            print("  " + f)
        sys.exit(1)
    print(f"{scene} ({size}): {len(assertions)} assertion(s) hold in {', '.join(themes)}")


if __name__ == "__main__":
    main()
