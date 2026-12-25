#!/usr/bin/env python3
"""Generate docs/prototypes/loom-tokens.css from DESIGN.md frontmatter.

Zero-dependency (Python 3 stdlib only). Keeps pre-Rust HTML prototypes in exact
sync with Loom's Warm Linen & Cobalt-Indigo light/dark tokens in DESIGN.md.

Usage:
    python3 scripts/gen_prototype_tokens.py          # write docs/prototypes/loom-tokens.css
    python3 scripts/gen_prototype_tokens.py --check  # exit 1 if out of sync
    python3 scripts/gen_prototype_tokens.py --stdout # print CSS to stdout
"""
import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DESIGN_MD = ROOT / "DESIGN.md"
OUT_CSS = ROOT / "docs/prototypes/loom-tokens.css"

SEMANTIC_LIGHT = [
    ("bg-page", "page-light"),
    ("bg-rail", "rail-light"),
    ("bg-sidebar", "sidebar-light"),
    ("bg-card", "card-light"),
    ("bg-raised", "raised-light"),
    ("bg-lifted", "lifted-light"),
    ("ink", "ink-light"),
    ("ink-muted", "ink-muted-light"),
    ("ink-faint", "ink-faint-light"),
    ("border-weak", "card-edge-light"),
    ("border", "hairline-light"),
    ("scrim", "scrim-light"),
    ("accent", "loom-indigo-light"),
    ("primary", "primary-light"),
    ("contrast", "contrast-light"),
    ("contrast-ink", "card-light"),
    ("focus", "focus-light"),
    ("state-ready", "ready-light"),
    ("state-waiting", "waiting-light"),
    ("state-failed", "failed-light"),
    ("state-info", "pi-blue-light"),
    ("val-string", "value-string-light"),
    ("val-number", "value-number-light"),
    ("val-path", "value-path-light"),
    ("val-info", "value-info-light"),
]

SEMANTIC_DARK = [
    ("bg-frame", "frame-dark"),
    ("bg-page", "page-dark"),
    ("bg-rail", "rail-dark"),
    ("bg-sidebar", "rail-dark"),
    ("bg-card", "card-dark"),
    ("bg-raised", "raised-dark"),
    ("bg-lifted", "lifted-dark"),
    ("ink", "ink-dark"),
    ("ink-muted", "ink-muted-dark"),
    ("ink-faint", "ink-faint-dark"),
    ("border-weak", "card-edge-dark"),
    ("border", "hairline-dark"),
    ("scrim", "scrim-dark"),
    ("accent", "loom-indigo-dark"),
    ("primary", "primary-dark"),
    ("contrast", "contrast-dark"),
    ("contrast-ink", "indigo-deep"),
    ("focus", "focus-dark"),
    ("state-ready", "ready-dark"),
    ("state-waiting", "waiting-dark"),
    ("state-failed", "failed-dark"),
    ("state-info", "pi-blue-dark"),
    ("val-string", "value-string-dark"),
    ("val-number", "value-number-dark"),
    ("val-path", "value-path-dark"),
    ("val-info", "value-info-dark"),
]


def parse_frontmatter(text):
    """Parse the flat/2-level YAML frontmatter subset used in DESIGN.md."""
    m = re.match(r"^---\n(.*?)\n---\n", text, re.S)
    if not m:
        raise RuntimeError("DESIGN.md is missing YAML frontmatter")
    sections = {}
    cur_sec = None
    cur_sub = None
    for raw in m.group(1).splitlines():
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        indent = len(raw) - len(raw.lstrip(" "))
        line = raw.strip()
        if indent == 0:
            if line.endswith(":"):
                cur_sec = line[:-1].strip()
                sections[cur_sec] = {}
                cur_sub = None
            else:
                cur_sec = None
                cur_sub = None
        elif indent == 2 and cur_sec is not None:
            if line.endswith(":"):
                cur_sub = line[:-1].strip()
                sections[cur_sec][cur_sub] = {}
            elif ":" in line:
                k, v = line.split(":", 1)
                sections[cur_sec][k.strip()] = v.strip().strip('"').strip("'")
                cur_sub = None
        elif indent == 4 and cur_sec is not None and cur_sub is not None and ":" in line:
            k, v = line.split(":", 1)
            sections[cur_sec][cur_sub][k.strip()] = v.strip().strip('"').strip("'")
    return sections


def _require(mapping, key, section):
    if key not in mapping:
        raise RuntimeError(f"DESIGN.md frontmatter missing {section}.{key}")
    return mapping[key]


def render_css(design_text=None):
    if design_text is None:
        design_text = DESIGN_MD.read_text(encoding="utf-8")
    fm = parse_frontmatter(design_text)
    colors = fm.get("colors", {})
    typo = fm.get("typography", {})
    rounded = fm.get("rounded", {})
    spacing = fm.get("spacing", {})

    # Extract shared font stacks from typography slots.
    font_serif = _require(typo.get("hero", {}), "fontFamily", "typography.hero")
    font_sans = _require(typo.get("body", {}), "fontFamily", "typography.body")
    font_mono = _require(typo.get("mono", {}), "fontFamily", "typography.mono")

    lines = [
        "/* Generated from DESIGN.md by scripts/gen_prototype_tokens.py — do not hand-edit.",
        " * Re-generate: python3 scripts/gen_prototype_tokens.py",
        " * Warm Linen & Cobalt-Indigo tokens for offline pre-Rust Loom HTML prototypes.",
        " */",
        ":root {",
        "  color-scheme: light dark;",
        "  /* Typography */",
        f"  --loom-font-serif: {font_serif};",
        f"  --loom-font-sans: {font_sans};",
        f"  --loom-font-mono: {font_mono};",
    ]
    for slot in ("hero", "place", "title", "body", "ui", "caption", "small", "mono"):
        if slot in typo:
            s = typo[slot]
            lines.append(f"  --loom-text-{slot}-size: {s['fontSize']};")
            lines.append(f"  --loom-text-{slot}-lh: {s['lineHeight']};")

    lines.append("  /* Radii */")
    for k, v in rounded.items():
        lines.append(f"  --loom-radius-{k}: {v};")

    lines.append("  /* Spacing */")
    for k, v in spacing.items():
        lines.append(f"  --loom-space-{k}: {v};")

    lines.append("  /* Cobalt-Indigo ladder & project marks */")
    for k, v in colors.items():
        if k.startswith(("indigo-", "mark-")):
            lines.append(f"  --loom-{k}: {v};")

    lines.append("  /* Light theme defaults (Warm Linen Light) */")
    for css_name, tok_name in SEMANTIC_LIGHT:
        lines.append(f"  --loom-{css_name}: {_require(colors, tok_name, 'colors')};")
    lines.append("  --loom-shadow-raised: 0 1px 2px rgba(0, 0, 0, 0.06), 0 0 0 0.5px rgba(0, 0, 0, 0.07);")
    lines.append("  --loom-shadow-floating: 0 10px 28px rgba(0, 0, 0, 0.14), 0 3px 8px rgba(0, 0, 0, 0.08), 0 0 0 0.5px var(--loom-border);")
    lines.append("  --loom-ease-out: cubic-bezier(0.23, 1, 0.32, 1);")
    lines.append("}")
    lines.append("")

    dark_decls = []
    for css_name, tok_name in SEMANTIC_DARK:
        dark_decls.append(f"  --loom-{css_name}: {_require(colors, tok_name, 'colors')};")
    dark_decls.append("  --loom-shadow-raised: 0 1px 2px rgba(0, 0, 0, 0.32), inset 0 0.5px 0 rgba(255, 255, 255, 0.05);")
    dark_decls.append("  --loom-shadow-floating: 0 10px 28px rgba(0, 0, 0, 0.52), 0 3px 8px rgba(0, 0, 0, 0.36), 0 0 0 0.5px var(--loom-border);")

    lines.append("@media (prefers-color-scheme: dark) {")
    lines.append("  :root:not([data-theme=\"light\"]) {")
    for d in dark_decls:
        lines.append("  " + d)
    lines.append("  }")
    lines.append("}")
    lines.append("")
    lines.append(":root[data-theme=\"dark\"] {")
    lines.append("  color-scheme: dark;")
    lines.extend(dark_decls)
    lines.append("}")
    lines.append("")
    lines.append(":root[data-theme=\"light\"] {")
    lines.append("  color-scheme: light;")
    lines.append("}")
    lines.append("")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description="Generate or verify docs/prototypes/loom-tokens.css from DESIGN.md")
    ap.add_argument("--check", action="store_true", help="Exit 1 if docs/prototypes/loom-tokens.css is out of sync")
    ap.add_argument("--stdout", action="store_true", help="Print generated CSS to stdout")
    args = ap.parse_args()

    expected = render_css()
    if args.stdout:
        sys.stdout.write(expected)
        return

    if args.check:
        if not OUT_CSS.is_file():
            print(f"prototype tokens drift: missing {OUT_CSS.relative_to(ROOT)} (run: python3 scripts/gen_prototype_tokens.py)")
            sys.exit(1)
        actual = OUT_CSS.read_text(encoding="utf-8")
        if actual != expected:
            print(f"prototype tokens drift: {OUT_CSS.relative_to(ROOT)} is out of sync with DESIGN.md (run: python3 scripts/gen_prototype_tokens.py)")
            sys.exit(1)
        print(f"prototype tokens: ok ({OUT_CSS.relative_to(ROOT)} matches DESIGN.md)")
        return

    OUT_CSS.parent.mkdir(parents=True, exist_ok=True)
    OUT_CSS.write_text(expected, encoding="utf-8")
    print(f"wrote {OUT_CSS.relative_to(ROOT)} ({len(expected.splitlines())} lines)")


if __name__ == "__main__":
    main()
