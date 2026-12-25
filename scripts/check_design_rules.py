#!/usr/bin/env python3
"""Ratchet lint for the three DESIGN.md rules tracked as known debt in STATUS.md.

Checks production code under crates/loom-app/src (before `#[cfg(test)]`):
  1. One Thread of Colour: `theme::pill(..., text_accent|bg_accent)` and
     `.code_link(k.c.text_accent|bg_accent, ...)` outside DESIGN.md's allowed sites
     and pinned known debt.
  2. 24 pt row-control hit target: `theme::icon_button(...)` built with `.small()`
     or `.control_size(ControlSize::Small)` outside pinned known debt.
  3. One Filled Button: functions containing more than one `ButtonVariant::Contrast`
     outside mutually exclusive match-arm allowlist and pinned known debt.

This is a ratchet:
  - Any NEW violation fails immediately.
  - Any pinned debt entry that no longer appears in the code also fails, prompting
    its removal from the pinned list so the ratchet tightens as debt is paid down.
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
    ("crates/loom-app/src/view/slash.rs", "provider"),      # claude provider pill in slash picker
}

# Known debt tracked in STATUS.md (none left; any new stray indigo fails):
PINNED_ACCENT_DEBT: set = set()

# 2. Row-control hit target (DESIGN.md#Components, Fitts's law):
# - No 20 pt (.small() / ControlSize::Small) icon buttons anywhere.
# - Every row-level theme::icon_button must use .row() (32 pt hit target); only non-row chrome
#   controls (toolbar, composer, modal/popover/toast close, inline chips, code-block Copy,
#   32 pt terminal header) may stay at 24 pt Regular.
PINNED_SMALL_ICON_BUTTONS: set = set()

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
    ("crates/loom-app/src/view/prompts.rs", "Prompts"),
    ("crates/loom-app/src/view/terminal.rs", "Clear"),
    ("crates/loom-app/src/view/terminal.rs", "Hide terminal"),
    ("crates/loom-app/src/view/terminal.rs", "Stop"),
    ("crates/loom-app/src/view/terminal.rs", "Terminal actions"),
    ("crates/loom-app/src/view/thread.rs", "Stop this thread's turn"),
    ("crates/loom-app/src/view/viewer.rs", "Close (Esc)"),
}

# 3. One Filled Button per region (DESIGN.md#Buttons, STATUS.md)
# Functions whose multiple Contrast sites are mutually exclusive match arms (never rendered together):
ALLOWED_MULTI_CONTRAST = {
    "crates/loom-app/src/view/mod.rs::confirm_dialog",
}

# Known debt: regions that currently render >1 Contrast fill at once (none left; any new one fails):
PINNED_MULTI_CONTRAST_DEBT: set = set()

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
    if "r.provider" in code or '*p == "claude"' in code:
        return "provider"
    if "&q.header" in code:
        return "q.header"
    m = STR_LITERAL_RE.search(code)
    if m:
        # Handle `if global { "All projects" } else { "This project" }` -> grab the accent branch label.
        lits = STR_LITERAL_RE.findall(code)
        if "This project" in lits:
            return "This project"
        return lits[0]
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
    found_accent_debt = set()
    found_small_debt = set()
    found_multi_debt = set()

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
                if key in ALLOWED_ACCENT_PILLS:
                    pass
                elif key in PINNED_ACCENT_DEBT:
                    found_accent_debt.add(key)
                else:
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
            fn_key = f"{rel}::{fn_name}"
            if fn_key in ALLOWED_MULTI_CONTRAST:
                continue
            if fn_key in PINNED_MULTI_CONTRAST_DEBT:
                found_multi_debt.add(fn_key)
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
                        if key in PINNED_SMALL_ICON_BUTTONS:
                            found_small_debt.add(key)
                        else:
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

    # Ratchet check: fail if a pinned debt item was fixed so it gets removed from the list.
    stale = []
    for key in sorted(PINNED_ACCENT_DEBT - found_accent_debt):
        stale.append({"rule": "stale_pinned_debt", "file": key[0], "line": 0, "detail": f"PINNED_ACCENT_DEBT entry {key!r} is fixed; remove it from scripts/check_design_rules.py"})
    for key in sorted(PINNED_SMALL_ICON_BUTTONS - found_small_debt):
        stale.append({"rule": "stale_pinned_debt", "file": key[0], "line": 0, "detail": f"PINNED_SMALL_ICON_BUTTONS entry {key!r} is fixed; remove it from scripts/check_design_rules.py"})
    for fn_key in sorted(PINNED_MULTI_CONTRAST_DEBT - found_multi_debt):
        stale.append({"rule": "stale_pinned_debt", "file": fn_key.split("::", 1)[0], "line": 0, "detail": f"PINNED_MULTI_CONTRAST_DEBT entry {fn_key!r} is fixed; remove it from scripts/check_design_rules.py"})

    all_issues = violations + stale
    return {
        "ok": len(all_issues) == 0,
        "files_checked": len(files),
        "violations": violations,
        "stale": stale,
        "pinned_debt": {
            "one_thread_of_colour": len(found_accent_debt),
            "row_hit_target_24pt": len(found_small_debt),
            "one_filled_button": len(found_multi_debt),
        },
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit one JSON object on stdout")
    args = ap.parse_args(argv)

    res = scan_files(APP_SRC, ROOT)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1

    issues = res["violations"] + res["stale"]
    if issues:
        print(f"design_rules: {len(issues)} issue(s):")
        for it in issues:
            loc = f"{it['file']}:{it['line']}" if it["line"] else it["file"]
            print(f"  [{it['rule']}] {loc}: {it['detail']}")
        return 1

    debt = res["pinned_debt"]
    total_debt = sum(debt.values())
    print(
        f"design_rules: ok ({res['files_checked']} file(s) checked; "
        f"{total_debt} pinned STATUS.md debt item(s): "
        f"colour={debt['one_thread_of_colour']}, "
        f"hit24={debt['row_hit_target_24pt']}, "
        f"contrast={debt['one_filled_button']})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
