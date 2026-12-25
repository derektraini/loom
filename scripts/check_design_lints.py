#!/usr/bin/env python3
"""Guardrail: enforce DESIGN.md and UI hygiene lints in crates/loom-app/src/.

Checks production code (before `#[cfg(test)]`) under `crates/loom-app/src/`:
  1. `raw_color`: no raw `Color::rgb` / `Color::rgba` / `Color::hex` (or `rgb8`/`rgba8`/
     `from_rgb`/`from_rgba`/`srgb`/`srgba`) outside `theme.rs` and the allowlist.
  2. `ease_in`: no `ease_in` (or `Easing::ease_in` / `EaseIn` / `in_quad` / `in_cubic` /
     `in_quart` / `in_expo`) outside `theme.rs` and the allowlist (`ease_in_out` is allowed).
  3. `duration_over_300ms`: no >300 ms durations (`Duration::from_millis(>300)`,
     `Duration::from_secs(>0)`, `Duration::from_secs_f32/f64(>0.3)`, or numeric literals >0.3
     passed to `Curve::tween` / `ease_out` / `motion::appear`) outside `theme.rs` and the
     allowlist.
  4. `raw_thread_id_in_text`: no raw `t-NNNN` literals inside `text(...)` calls in
     `crates/loom-app/src/view/` (tooltips via `.help(...)` and `trunc::thread_title`'s
     id argument are outside `text(...)`).
  5. `direct_localtime_strftime`: no direct `localtime_r` or `strftime` in
     `crates/loom-app/src/` (use `loom_core::schedule::format_clock` / `format_local`).
"""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_SRC = ROOT / "crates/loom-app/src"

THEME_REL = "crates/loom-app/src/theme.rs"

# Non-animation Duration constants in crates/loom-app/src/ (filesystem cache TTLs).
ALLOWED_DURATIONS = {
    ("crates/loom-app/src/prose.rs", "FOUND_FOR"),
    ("crates/loom-app/src/prose.rs", "MISSING_FOR"),
}

TEST_MOD_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+", re.M)

RAW_COLOR_RE = re.compile(
    r"\bColor::(?:rgb|rgba|rgb8|rgba8|hex|from_rgb|from_rgba|srgb|srgba)\s*\("
)
EASE_IN_RE = re.compile(
    r"\bease_in\b|\bEasing::(?:ease_in|EaseIn|in_quad|in_cubic|in_quart|in_expo)\b"
)
DUR_MILLIS_RE = re.compile(r"\bDuration::from_millis\s*\(\s*([0-9][0-9_]*)\s*\)")
DUR_SECS_RE = re.compile(r"\bDuration::from_secs\s*\(\s*([0-9][0-9_]*)\s*\)")
DUR_SECS_F_RE = re.compile(r"\bDuration::from_secs_f(?:32|64)\s*\(\s*([0-9]+(?:\.[0-9]+)?)\s*\)")
TWEEN_LIT_RE = re.compile(r"\b(?:Curve::tween|ease_out)\s*\(\s*([0-9]+(?:\.[0-9]+)?)\b")
APPEAR_LIT_RE = re.compile(r"\bmotion::appear\s*\([^,\n]+,\s*([0-9]+(?:\.[0-9]+)?)\b")
TEXT_CALL_RE = re.compile(r"\btext\s*\(")
THREAD_ID_RE = re.compile(r"\bt-\d{4}\b")
LOCALTIME_RE = re.compile(r"\b(?:localtime_r|strftime)\b")


def _strip_comment(line):
    return line.split("//", 1)[0]


def _prod_only(text):
    m = TEST_MOD_RE.search(text)
    return text[: m.start()] if m else text


def _extract_balanced_parens(s, open_idx):
    """Return substring inside matching '(' at open_idx and ')' (or rest of string)."""
    depth = 0
    in_str = False
    escape = False
    for i in range(open_idx, len(s)):
        ch = s[i]
        if in_str:
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                return s[open_idx + 1 : i]
    return s[open_idx + 1 :]


def _duration_allowed(rel, code):
    return any(rel == a_rel and sym in code for a_rel, sym in ALLOWED_DURATIONS)


def scan_files(app_src=APP_SRC, root=ROOT):
    """Scan Rust files under `app_src` and return a structured result dict."""
    files = sorted(app_src.rglob("*.rs")) if app_src.is_dir() else []
    violations = []
    if not files:
        # Fail closed: a moved folder or a wrong glob must not read as "no violations".
        violations.append({"rule": "zero_scan", "file": "-", "line": 0, "detail": "design_lints scanned 0 Rust files under crates/loom-app/src: the folder moved or the glob is wrong, so this check would pass without checking anything"})

    for path in files:
        rel = path.relative_to(root).as_posix()
        prod = _prod_only(path.read_text(encoding="utf-8", errors="ignore"))
        is_theme = rel == THEME_REL
        is_view = rel.startswith("crates/loom-app/src/view/")

        for lineno, line in enumerate(prod.splitlines(), 1):
            code = _strip_comment(line)
            if not code.strip():
                continue

            # 1. Raw Color::rgb / rgba / hex outside theme.rs
            if not is_theme:
                m = RAW_COLOR_RE.search(code)
                if m:
                    violations.append({
                        "rule": "raw_color",
                        "file": rel,
                        "line": lineno,
                        "detail": f"raw color constructor `{m.group(0)}...)` outside theme.rs; use theme tokens",
                    })

            # 2. ease_in outside theme.rs
            if not is_theme:
                m = EASE_IN_RE.search(code)
                if m:
                    violations.append({
                        "rule": "ease_in",
                        "file": rel,
                        "line": lineno,
                        "detail": f"forbidden `{m.group(0)}` easing (DESIGN.md forbids ease-in; use ease_out or ease_in_out)",
                    })

            # 3. >300ms durations outside theme.rs / allowlist
            if not is_theme and not _duration_allowed(rel, code):
                for m in DUR_MILLIS_RE.finditer(code):
                    ms = int(m.group(1).replace("_", ""))
                    if ms > 300:
                        violations.append({
                            "rule": "duration_over_300ms",
                            "file": rel,
                            "line": lineno,
                            "detail": f"duration {ms} ms exceeds 300 ms UI motion cap outside theme.rs/allowlist",
                        })
                for m in DUR_SECS_RE.finditer(code):
                    secs = int(m.group(1).replace("_", ""))
                    if secs > 0:
                        violations.append({
                            "rule": "duration_over_300ms",
                            "file": rel,
                            "line": lineno,
                            "detail": f"duration {secs} s exceeds 300 ms UI motion cap outside theme.rs/allowlist",
                        })
                for m in DUR_SECS_F_RE.finditer(code):
                    secs = float(m.group(1))
                    if secs > 0.3 + 1e-9:
                        violations.append({
                            "rule": "duration_over_300ms",
                            "file": rel,
                            "line": lineno,
                            "detail": f"duration {secs:g} s exceeds 300 ms UI motion cap outside theme.rs/allowlist",
                        })
                for m in TWEEN_LIT_RE.finditer(code):
                    secs = float(m.group(1))
                    if secs > 0.3 + 1e-9:
                        violations.append({
                            "rule": "duration_over_300ms",
                            "file": rel,
                            "line": lineno,
                            "detail": f"motion duration {secs:g} s exceeds 300 ms UI motion cap outside theme.rs/allowlist",
                        })
                for m in APPEAR_LIT_RE.finditer(code):
                    secs = float(m.group(1))
                    if secs > 0.3 + 1e-9:
                        violations.append({
                            "rule": "duration_over_300ms",
                            "file": rel,
                            "line": lineno,
                            "detail": f"motion::appear duration {secs:g} s exceeds 300 ms UI motion cap outside theme.rs/allowlist",
                        })

            # 4. Raw t-NNNN inside view/ text(...) calls
            if is_view:
                for m in TEXT_CALL_RE.finditer(code):
                    arg = _extract_balanced_parens(code, m.end() - 1)
                    tm = THREAD_ID_RE.search(arg)
                    if tm:
                        violations.append({
                            "rule": "raw_thread_id_in_text",
                            "file": rel,
                            "line": lineno,
                            "detail": f"raw thread id `{tm.group(0)}` in view/ text(); display thread title (keep t-NNNN in tooltips/trunc::thread_title)",
                        })

            # 5. Direct localtime_r / strftime in crates/loom-app/src/
            m = LOCALTIME_RE.search(code)
            if m:
                violations.append({
                    "rule": "direct_localtime_strftime",
                    "file": rel,
                    "line": lineno,
                    "detail": f"direct `{m.group(0)}` in loom-app; use loom_core::schedule::format_clock / format_local",
                })

    return {
        "ok": len(violations) == 0,
        "files_checked": len(files),
        "violations": violations,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args(argv)
    res = scan_files(APP_SRC, ROOT)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1
    if not res["ok"]:
        print(f"design_lints: {len(res['violations'])} violation(s) found:")
        for v in res["violations"]:
            print(f"  [{v['rule']}] {v['file']}:{v['line']}: {v['detail']}")
        return 1
    print(f"design_lints: ok ({res['files_checked']} file(s) checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
