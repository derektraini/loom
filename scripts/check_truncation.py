#!/usr/bin/env python3
"""One truncation system (phase 4, R2): every text the app cuts short goes through
crates/loom-app/src/trunc.rs, in one of its three modes (middle, end, wrap).

Fails on any of these in crates/loom-app/src outside trunc.rs:

    .truncate()  .truncate_middle()  .truncate_head()  .truncate_fade()  .max_lines(
    model::clip(  or a bare clip( imported from loom_core::model

Hard character clipping of display strings is a fourth truncation style: pass the whole
string and let the component cut it to the room there is. (`clip` stays in loom-core for
prompt assembly.)

ALLOW lists the lines that genuinely cannot go through the component, each with its reason.
"""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
src = root / "crates" / "loom-app" / "src"
component = src / "trunc.rs"

banned = re.compile(r"\.truncate(_middle|_head|_fade)?\(|\.max_lines\(|\bmodel::clip\(|(?<![\w.:])clip\(")
imports_clip = re.compile(r"use\s+loom_core::model::\{[^}]*\bclip\b|use\s+loom_core::model::clip\b")

# (path relative to the repository, a fragment of the line) -> why it cannot go through trunc.rs
ALLOW: dict[tuple[str, str], str] = {}

bad = []
files = sorted(src.rglob("*.rs"))
if not files or not component.is_file():
    print("truncation scanned 0 Rust files under crates/loom-app/src (or trunc.rs is missing): the folder moved or the glob is wrong, so the check would pass without checking anything")
    sys.exit(1)
for f in files:
    if f == component:
        continue
    rel = str(f.relative_to(root))
    for n, line in enumerate(f.read_text().splitlines(), 1):
        code = line.split("//")[0]
        hit = banned.search(code) or imports_clip.search(code)
        if not hit:
            continue
        if any(rel == p and frag in line for (p, frag) in ALLOW):
            continue
        bad.append(f"{rel}:{n}: {line.strip()[:110]}")
if bad:
    print("text cut outside crates/loom-app/src/trunc.rs (use trunc::middle / end / end_lines / wrap):")
    print("\n".join(bad))
    sys.exit(1)
print("every text cut in crates/loom-app/src goes through trunc.rs")
