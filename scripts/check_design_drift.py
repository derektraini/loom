#!/usr/bin/env python3
"""One-way drift check: Rust UI source of truth (theme.rs, rail.rs, lib.rs) -> DESIGN.md.

Reads concrete token values from Rust and checks that DESIGN.md documents the same numbers.
No code generation; fails with an actionable mismatch list when code changes leave DESIGN.md behind.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
THEME = ROOT / "crates/loom-app/src/theme.rs"
RAIL = ROOT / "crates/loom-app/src/rail.rs"
LIB = ROOT / "crates/loom-app/src/lib.rs"
DESIGN = ROOT / "DESIGN.md"


def _fmt_num(val):
    return str(int(val)) if float(val).is_integer() else f"{float(val):g}"


def _must_match(text, pattern, label):
    m = re.search(pattern, text, re.S)
    if not m:
        raise RuntimeError(f"could not parse {label} from source")
    return m


def main():
    theme_src = THEME.read_text()
    rail_src = RAIL.read_text()
    lib_src = LIB.read_text()
    design = DESIGN.read_text()

    m_fm = re.match(r"^---\n(.*?)\n---\n", design, re.S)
    front = m_fm.group(1) if m_fm else ""
    errors = []

    def expect(cond, msg):
        if not cond:
            errors.append(msg)

    # 1. Font families (UI sans, mono, and editorial serif)
    m = _must_match(theme_src, r'pub const FAMILIES:\s*\(&str,\s*&str\)\s*=\s*\("([^"]+)",\s*"([^"]+)"\)', "FAMILIES")
    sans, mono = m.group(1), m.group(2)
    expect(sans in front and mono in front, f"DESIGN.md frontmatter missing font families ({sans!r}, {mono!r}) from theme.rs")
    m_serif = _must_match(theme_src, r'pub const SERIF_FAMILY:\s*&str\s*=\s*"([^"]+)"', "SERIF_FAMILY")
    serif = m_serif.group(1)
    expect(serif in front, f"DESIGN.md frontmatter missing SERIF_FAMILY ({serif!r}) from theme.rs")

    # 2. Radii (k.radius.md / k.radius.lg / PANE_RADIUS -> rounded.md / rounded.lg / rounded.pane)
    for field in ("md", "lg"):
        m = _must_match(theme_src, rf"k\.radius\.{field}\s*=\s*([0-9.]+)\s*;", f"k.radius.{field}")
        px = _fmt_num(float(m.group(1)))
        expect(re.search(rf'(?m)^\s*{field}:\s*"{px}px"', front), f"DESIGN.md rounded.{field} does not match theme.rs k.radius.{field} ({px}px)")
    m_pane = _must_match(theme_src, r"pub const PANE_RADIUS:\s*f32\s*=\s*([0-9.]+)\s*;", "PANE_RADIUS")
    pane_px = _fmt_num(float(m_pane.group(1)))
    expect(re.search(rf'(?m)^\s*pane:\s*"{pane_px}px"', front), f"DESIGN.md rounded.pane does not match theme.rs PANE_RADIUS ({pane_px}px)")

    # 3. Scrim alphas (dark in dark_pass(), light in light_pass() -> scrim-dark / scrim-light)
    scrims = re.findall(r"c\.scrim\s*=\s*Color::BLACK\.alpha\(([0-9.]+)\)", theme_src)
    if len(scrims) >= 2:
        dark_a, light_a = float(scrims[0]), float(scrims[1])
        dark_hex = f"#000000{round(dark_a * 255):02x}"
        light_hex = f"#000000{round(light_a * 255):02x}"
        expect(re.search(rf'(?m)^\s*scrim-dark:\s*"{dark_hex}"', front), f"DESIGN.md scrim-dark does not match theme.rs dark alpha {dark_a} ({dark_hex})")
        expect(re.search(rf'(?m)^\s*scrim-light:\s*"{light_hex}"', front), f"DESIGN.md scrim-light does not match theme.rs light alpha {light_a} ({light_hex})")
        dark_pct = _fmt_num(round(dark_a * 100))
        light_pct = _fmt_num(round(light_a * 100))
        expect(f"{dark_pct}% black in dark theme" in design, f"DESIGN.md prose missing '{dark_pct}% black in dark theme' from theme.rs")
        expect(f"{light_pct}% black in light theme" in design, f"DESIGN.md prose missing '{light_pct}% black in light theme' from theme.rs")
    else:
        errors.append("could not find both dark and light c.scrim alphas in theme.rs")

    # 4. SCROLL_FADE (caught drift in ae13326)
    m = _must_match(theme_src, r"pub const SCROLL_FADE:\s*f32\s*=\s*([0-9.]+)\s*;", "SCROLL_FADE")
    sf = _fmt_num(float(m.group(1)))
    expect(re.search(rf"theme::SCROLL_FADE`\s*\({sf}\s*pt\)", design), f"DESIGN.md SCROLL_FADE does not match theme.rs SCROLL_FADE ({sf} pt)")

    # 5. Aizome Indigo ladder and Warm Linen Dark/Light hex tokens (theme.rs -> DESIGN.md frontmatter).
    for name in ("DEEP", "CORE", "BRIGHT", "SOFT", "PALE"):
        m = _must_match(theme_src, rf'pub const {name}:\s*&str\s*=\s*"(#[0-9a-f]{{6}})"', f"indigo::{name}")
        token_name = f"indigo-{name.lower()}"
        val = m.group(1)
        expect(re.search(rf'(?m)^\s*{token_name}:\s*"{val}"', front), f"DESIGN.md {token_name} does not match theme.rs ({val})")
    for mod_name, mappings in (
        (
            "linen_dark",
            (
                ("FRAME", "frame-dark"),
                ("PAGE", "page-dark"),
                ("CARD", "card-dark"),
                ("BUBBLE", "raised-dark"),
                ("LIFTED", "lifted-dark"),
                ("INK", "ink-dark"),
                ("MUTED", "ink-muted-dark"),
                ("FAINT", "ink-faint-dark"),
            ),
        ),
        (
            "linen_light",
            (
                ("SIDEBAR", "sidebar-light"),
                ("PAGE", "page-light"),
                ("CARD", "card-light"),
                ("BUBBLE", "raised-light"),
                ("LIFTED", "lifted-light"),
                ("INK", "ink-light"),
                ("MUTED", "ink-muted-light"),
                ("FAINT", "ink-faint-light"),
            ),
        ),
    ):
        m_mod = _must_match(theme_src, rf"pub mod {mod_name} \{{([^}}]+)\}}", mod_name)
        mod_body = m_mod.group(1)
        for const_name, token_name in mappings:
            m = _must_match(mod_body, rf'pub const {const_name}:\s*&str\s*=\s*"(#[0-9a-f]{{6}})"', f"{mod_name}::{const_name}")
            val = m.group(1)
            expect(re.search(rf'(?m)^\s*{token_name}:\s*"{val}"', front), f"DESIGN.md {token_name} does not match theme.rs ({val})")
    # Translucent seams in dark_pass and light_pass (ink.alpha(...) -> 8-digit hex in DESIGN.md).
    for token_name, hex_ink, pattern in (
        ("card-edge-dark", "eceae6", r"fn dark_pass[\s\S]*?c\.border_weak = ink\.alpha\(([0-9.]+)\)"),
        ("hairline-dark", "eceae6", r"fn dark_pass[\s\S]*?c\.border_base = ink\.alpha\(([0-9.]+)\)"),
        ("card-edge-light", "232220", r"fn light_pass[\s\S]*?c\.border_weak = ink\.alpha\(([0-9.]+)\)"),
        ("hairline-light", "232220", r"fn light_pass[\s\S]*?c\.border_base = ink\.alpha\(([0-9.]+)\)"),
    ):
        m = _must_match(theme_src, pattern, token_name)
        val = f"#{hex_ink}{round(float(m.group(1)) * 255):02x}"
        expect(re.search(rf'(?m)^\s*{token_name}:\s*"{val}"', front), f"DESIGN.md {token_name} does not match theme.rs ({val})")

    # 6. Motion tokens
    m = _must_match(theme_src, r"pub const EASE_OUT:\s*Easing\s*=\s*Easing::cubic\(([^)]+)\)", "EASE_OUT")
    ease_nums = [_fmt_num(float(x.strip())) for x in m.group(1).split(",")]
    ease_str = f"({', '.join(ease_nums)})"
    expect(ease_str in design, f"DESIGN.md missing EASE_OUT curve {ease_str} from theme.rs")

    for const, unit in (("PRESS", "ms"), ("CARD", "ms"), ("LAUNCH", "ms"), ("MATERIALIZE", "ms")):
        m = _must_match(theme_src, rf"pub const {const}:\s*f(?:32|64)\s*=\s*([0-9.]+)\s*;", const)
        ms = _fmt_num(round(float(m.group(1)) * 1000))
        expect(f"{ms} {unit}" in design, f"DESIGN.md missing {const} duration ({ms} {unit}) from theme.rs")

    for const in ("PRESS_SCALE", "ENTER_SCALE"):
        m = _must_match(theme_src, rf"pub const {const}:\s*f32\s*=\s*([0-9.]+)\s*;", const)
        val = m.group(1)
        expect(val in design, f"DESIGN.md missing {const} ({val}) from theme.rs")

    # 7. Window & pane geometry (lib.rs + rail.rs)
    m = _must_match(lib_src, r"pub const SIZE:\s*\(f32,\s*f32\)\s*=\s*\(([0-9.]+),\s*([0-9.]+)\)", "SIZE")
    sw, sh = _fmt_num(float(m.group(1))), _fmt_num(float(m.group(2)))
    expect(f"{sw} × {sh}" in design, f"DESIGN.md missing window SIZE ({sw} × {sh}) from lib.rs")

    m = _must_match(lib_src, r"min_size:\s*Some\(\(([0-9.]+),\s*([0-9.]+)\)\)", "min_size")
    mw, mh = _fmt_num(float(m.group(1))), _fmt_num(float(m.group(2)))
    expect(f"{mw} × {mh}" in design, f"DESIGN.md missing min_size ({mw} × {mh}) from lib.rs")

    m = _must_match(rail_src, r"pub const SIDEBAR:\s*\(f32,\s*f32,\s*f32\)\s*=\s*\(([0-9.]+),\s*([0-9.]+),\s*([0-9.]+)\)", "SIDEBAR")
    sb_d, sb_min, sb_max = (_fmt_num(float(x)) for x in m.groups())
    expect(f"{sb_d} pt (resizable from {sb_min} to {sb_max})" in design, f"DESIGN.md Sidebar bounds do not match rail.rs ({sb_d}, {sb_min}..{sb_max})")

    m = _must_match(rail_src, r"pub const RAIL:\s*\(f32,\s*f32,\s*f32\)\s*=\s*\(([0-9.]+),\s*([0-9.]+),\s*([0-9.]+)\)", "RAIL")
    r_d, r_min, r_max = (_fmt_num(float(x)) for x in m.groups())
    expect(f"{r_d} pt (resizable from {r_min} to {r_max})" in design, f"DESIGN.md Queue rail bounds do not match rail.rs ({r_d}, {r_min}..{r_max})")

    m = _must_match(rail_src, r"pub const MAIN_MIN:\s*f32\s*=\s*([0-9.]+)\s*;", "MAIN_MIN")
    mm = _fmt_num(float(m.group(1)))
    expect(f"{mm} pt" in design, f"DESIGN.md missing MAIN_MIN ({mm} pt) from rail.rs")

    # 8. The page both centre views share (The One Page Rule) and its data lane: each token's
    #    value next to its name, with a thousands separator from 1,000 up ("1,040 pt").
    for const in ("COLUMN", "GUTTER", "ENTRY_GAP", "LIST_PAD", "WIDE"):
        m = _must_match(theme_src, rf"pub const {const}:\s*f32\s*=\s*([0-9.]+)\s*;", const)
        num = float(m.group(1))
        val = f"{int(num):,}" if num.is_integer() else _fmt_num(num)
        expect(re.search(rf"{re.escape(val)}\s*pt\s*\(`theme::{const}`", design), f"DESIGN.md does not give theme::{const} as '{val} pt (`theme::{const}`)' from theme.rs")

    # 9. HTML prototype CSS token preamble (DESIGN.md -> docs/prototypes/loom-tokens.css)
    proto_css = ROOT / "docs/prototypes/loom-tokens.css"
    if not proto_css.is_file():
        errors.append("missing docs/prototypes/loom-tokens.css (run: python3 scripts/gen_prototype_tokens.py)")
    else:
        import importlib.util
        spec = importlib.util.spec_from_file_location("gen_prototype_tokens", ROOT / "scripts/gen_prototype_tokens.py")
        gen_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(gen_mod)
        expected_css = gen_mod.render_css(design)
        if proto_css.read_text(encoding="utf-8") != expected_css:
            errors.append(
                "docs/prototypes/loom-tokens.css is out of sync with DESIGN.md "
                "(run: python3 scripts/gen_prototype_tokens.py)"
            )

    if errors:
        print(f"design drift: {len(errors)} mismatch(es) between Rust tokens, DESIGN.md, and prototype tokens:")
        for e in errors:
            print("  " + e)
        sys.exit(1)
    print("design drift: ok (theme.rs, rail.rs, lib.rs, loom-tokens.css match DESIGN.md)")


if __name__ == "__main__":
    main()
