#!/usr/bin/env python3
"""Every icon-only button says what it is (phase 4, R4.14).

An icon-only control is made in one place, `theme::icon_button(k, icon, label)` in
crates/loom-app/src/theme.rs, which sets the label as both the accessible name and the
tooltip. This lint fails on:

    a bare `IconButton::new(` anywhere in crates/loom-app/src outside that constructor
    the constructor itself no longer setting both `.label(` and `.help(`

Custom icon-only pressables (the sidebar's dots, the icon picker's tiles)
carry `.help` directly; the scene checks assert those with `help:KEY`.
"""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
src = root / "crates" / "loom-app" / "src"
theme = src / "theme.rs"
bare = re.compile(r"\bIconButton::new\(")

bad = []
files = sorted(src.rglob("*.rs"))
if not files or not theme.is_file():
    print("tooltips scanned 0 Rust files under crates/loom-app/src (or theme.rs is missing): the folder moved or the glob is wrong, so the check would pass without checking anything")
    sys.exit(1)
for f in files:
    rel = str(f.relative_to(root))
    inside = False
    for n, line in enumerate(f.read_text().splitlines(), 1):
        code = line.split("//")[0]
        if f == theme and re.search(r"\bpub fn icon_button\b", code):
            inside = True
        if bare.search(code):
            if f == theme and inside:
                if ".label(" not in code or ".help(" not in code:
                    bad.append(f"{rel}:{n}: the constructor must set both .label( and .help(: {line.strip()[:110]}")
            else:
                bad.append(f"{rel}:{n}: {line.strip()[:110]}")
        if inside and code.startswith("}"):
            inside = False
if bad:
    print("icon-only buttons made outside theme::icon_button (which sets the label and the tooltip):")
    print("\n".join(bad))
    sys.exit(1)
print("every icon-only button in crates/loom-app/src is made by theme::icon_button (label and tooltip)")
