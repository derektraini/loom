#!/usr/bin/env python3
"""Lint for three DESIGN.md rules.

Checks production code under crates/loom-app/src (before `#[cfg(test)]`):
  1. One Thread of Colour: `theme::pill(..., text_accent|bg_accent)` and
     `.code_link(k.c.text_accent|bg_accent, ...)` outside DESIGN.md's allowed sites.
  2. 24 pt row-control hit target: `theme::icon_button(...)` built with `.small()`
     or `.control_size(ControlSize::Small)`.
  3. One Filled Button: functions containing more than one `ButtonVariant::Contrast`.
"""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_SRC = ROOT / "crates/loom-app/src"

# 1. One Thread of Colour (DESIGN.md#Primary)
# Sites explicitly permitted by DESIGN.md (lines 213-214):
ALLOWED_ACCENT_PILLS = {
    ("crates/loom-app/src/view/thread.rs", "Recommended"),  # DESIGN.md: Recommended badge on a decision option
}

# 2. Row-control hit target (DESIGN.md#Components, Fitts's law):
# - No 20 pt (.small() / ControlSize::Small) icon buttons anywhere.
# - Every row-level theme::icon_button must use .row() (32 pt hit target); only non-row chrome
#   controls (toolbar, composer, modal/popover/toast close, inline chips, code-block Copy,
#   32 pt terminal header) may stay at 24 pt Regular.
ALLOWED_COMPACT_ICON_BUTTONS = {
    ("crates/loom-app/src/compose.rs", "Remove pasted text"),
    ("crates/loom-app/src/devbuild.rs", "dev-rebuild"),
    ("crates/loom-app/src/prose.rs", "Copy"),
    ("crates/loom-app/src/prose.rs", "Run/Stage"),
    ("crates/loom-app/src/prose.rs", "Remove citation"),
    ("crates/loom-app/src/view/constellation.rs", "Idea Constellation"),
    ("crates/loom-app/src/view/conversation.rs", "Stop the coordinator's turn"),
    ("crates/loom-app/src/view/improve.rs", "Improve prompt"),
    ("crates/loom-app/src/view/dialog.rs", "Close"),
    ("crates/loom-app/src/view/dialog.rs", "Dismiss:"),
    ("crates/loom-app/src/view/mod.rs", "Hide Needs you"),
    ("crates/loom-app/src/view/mod.rs", "Project Settings"),
    ("crates/loom-app/src/view/mod.rs", "Terminal"),
    ("crates/loom-app/src/view/model_deck.rs", "Close Auto-pilot settings"),
    ("crates/loom-app/src/view/model_deck.rs", "Close advisor settings"),
    ("crates/loom-app/src/view/model_deck.rs", "Close effort picker"),
    ("crates/loom-app/src/view/model_deck.rs", "Close model picker"),
    ("crates/loom-app/src/view/overview.rs", "Close"),
    ("crates/loom-app/src/view/terminal.rs", "Clear"),
    ("crates/loom-app/src/view/terminal.rs", "Hide terminal"),
    ("crates/loom-app/src/view/terminal.rs", "Stop"),
    ("crates/loom-app/src/view/terminal.rs", "Terminal actions"),
    ("crates/loom-app/src/view/thread.rs", "Stop this thread's turn"),
    ("crates/loom-app/src/view/viewer.rs", "Close (Esc)"),
}

FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?fn\s+([a-zA-Z0-9_]+)\b")
ACCENT_PILL_RE = re.compile(r"theme::pill\([^;\n]*\b(?:text_accent|bg_accent)\b")
ACCENT_CODE_LINK_RE = re.compile(r"\.code_link\(\s*[^,)\n]*\b(?:text_accent|bg_accent)\b")
ICON_BTN_RE = re.compile(r"theme::icon_button\s*\(")
SMALL_MOD_RE = re.compile(r"\.small\s*\(\s*\)|\.control_size\s*\(\s*ControlSize::Small\s*\)")
ROW_MOD_RE = re.compile(r"\.row\s*\(\s*\)|\.side\s*\(\s*(?:3[2-9]|[4-9]\d)")
STR_LITERAL_RE = re.compile(r'"([^"]+)"')


def strip_tests(text):
    idx = text.find("#[cfg(test)]")
    return text if idx < 0 else text[:idx]


def strip_line_comment(line):
    return line.split("//", 1)[0]


def classify_accent_tag(code):
    if ".code_link(" in code:
        return "code_link"
    m = STR_LITERAL_RE.search(code)
    if m:
        return m.group(1)
    return code.strip()[:40]


def classify_icon_button_tag(snippet):
    if "COPY, label" in snippet:
        return "Copy"
    if "icon, run_label" in snippet:
        return "Run/Stage"
    # Extract the label argument's first string literal (e.g. "Delete comment", "Edit {}").
    lits = STR_LITERAL_RE.findall(snippet)
    if not lits:
        return snippet.strip()[:40]
    # Keep prefix before any format placeholder `{` so `"Delete merge check {}"` -> `"Delete merge check"`.
    label = lits[0].split("{", 1)[0].strip()
    return label or lits[0]


def scan_files(app_src=APP_SRC, root=ROOT):
    """Scan Rust files under app_src and return structured findings."""
    files = sorted(app_src.rglob("*.rs"))
    violations = []
    if not files:
        # Fail closed: a moved folder or a wrong glob must not read as "no violations".
        violations.append({"rule": "zero_scan", "file": "-", "line": 0, "detail": "design_rules scanned 0 Rust files under crates/loom-app/src: the folder moved or the glob is wrong, so this check would pass without checking anything"})

    for path in files:
        rel = path.relative_to(root).as_posix()
        prod = strip_tests(path.read_text(errors="ignore"))
        lines = prod.splitlines()
        code_lines = [strip_line_comment(ln) for ln in lines]

        # Rule 1 & Rule 3: line-by-line scan with current function tracking
        cur_fn = "<top>"
        contrast_hits = {}

        for idx, code in enumerate(code_lines):
            lineno = idx + 1
            if not code.strip():
                continue

            m_fn = FN_RE.match(code)
            if m_fn:
                cur_fn = m_fn.group(1)

            # Rule 1: Indigo pills and code links
            if ACCENT_PILL_RE.search(code) or ACCENT_CODE_LINK_RE.search(code):
                tag = classify_accent_tag(code)
                key = (rel, tag)
                if key not in ALLOWED_ACCENT_PILLS:
                    violations.append({
                        "rule": "one_thread_of_colour",
                        "file": rel,
                        "line": lineno,
                        "detail": f"Loom Indigo pill/code_link ({tag!r}) outside DESIGN.md allowlist: {code.strip()[:100]}",
                    })

            # Rule 3: Contrast buttons per function
            if "ButtonVariant::Contrast" in code:
                contrast_hits.setdefault(cur_fn, []).append(lineno)

        for fn_name, hit_lines in sorted(contrast_hits.items()):
            if len(hit_lines) <= 1:
                continue
            violations.append({
                "rule": "one_filled_button",
                "file": rel,
                "line": hit_lines[0],
                "detail": f"function `{fn_name}` has {len(hit_lines)} ButtonVariant::Contrast sites (lines {hit_lines}); DESIGN.md allows one filled button per region",
            })

        # Rule 2: theme::icon_button(...).small() (skipping IconBtn::small definition in theme.rs)
        if rel != "crates/loom-app/src/theme.rs":
            for idx, code in enumerate(code_lines):
                for m_btn in ICON_BTN_RE.finditer(code):
                    # Inspect the builder chain starting at theme::icon_button( up to .build( or ; (capped at 6 lines).
                    chain_parts = [code[m_btn.start():]]
                    if ".build(" not in chain_parts[0] and ";" not in chain_parts[0]:
                        for j in range(idx + 1, min(idx + 6, len(code_lines))):
                            chunk = code_lines[j]
                            chain_parts.append(chunk)
                            if ".build(" in chunk or ";" in chunk:
                                break
                    chain = " ".join(chain_parts)
                    tag = classify_icon_button_tag(chain)
                    key = (rel, tag)
                    if SMALL_MOD_RE.search(chain):
                        violations.append({
                            "rule": "row_hit_target_24pt",
                            "file": rel,
                            "line": idx + 1,
                            "detail": f"20 pt small icon button ({tag!r}) violates 24 pt row-control hit target: {code.strip()[:100]}",
                        })
                    elif not ROW_MOD_RE.search(chain) and key not in ALLOWED_COMPACT_ICON_BUTTONS:
                        violations.append({
                            "rule": "row_hit_target_32pt",
                            "file": rel,
                            "line": idx + 1,
                            "detail": f"icon button ({tag!r}) missing .row() (32 pt hit target) and not in ALLOWED_COMPACT_ICON_BUTTONS: {code.strip()[:100]}",
                        })

    return {"ok": not violations, "files_checked": len(files), "violations": violations}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit one JSON object on stdout")
    args = ap.parse_args(argv)

    res = scan_files(APP_SRC, ROOT)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1

    issues = res["violations"]
    if issues:
        print(f"design_rules: {len(issues)} issue(s):")
        for it in issues:
            loc = f"{it['file']}:{it['line']}" if it["line"] else it["file"]
            print(f"  [{it['rule']}] {loc}: {it['detail']}")
        return 1

    print(f"design_rules: ok ({res['files_checked']} file(s) checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
