#!/usr/bin/env python3
"""Hard rule (Derek, 2026-11-29): no ASCII or text glyphs as visuals anywhere in the app.

Fails if the app's sources use a spinner / loader / indeterminate-progress component, or carry
a string literal made of the characters glyph art is drawn with (braille, block and shade
elements, box drawing, geometric shapes, or classic bar-slash-dash spinner frames).
Indeterminate state is drawn by `dither.rs` as geometry and is always paired with words."""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
src = root / "crates" / "loom-app" / "src"
component = re.compile(r"\b(Spinner|Loader|ProgressCircle)\b|Progress::new\(\s*None|ButtonVariant::Loading")
glyph = re.compile("[─-▟■-◿⠀-⣿]")
frames = re.compile(r'"[|/\\-]{2,}"|\[\s*"[|/\\-]"\s*,')
bad = []
files = sorted(src.rglob("*.rs"))
if not files:
    print("no_glyph_visuals scanned 0 Rust files under crates/loom-app/src: the folder moved or the glob is wrong, so the check would pass without checking anything")
    sys.exit(1)
for f in files:
    for n, line in enumerate(f.read_text().splitlines(), 1):
        code = line.split("//")[0]
        for what, rx in (("indeterminate component", component), ("glyph-art character", glyph), ("spinner frames", frames)):
            if rx.search(code):
                bad.append(f"{f.relative_to(root)}:{n}: {what}: {line.strip()[:100]}")
print("\n".join(bad) if bad else "no text-glyph visuals in crates/loom-app/src")
sys.exit(1 if bad else 0)
