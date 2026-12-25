#!/usr/bin/env python3
"""Guardrail: enforce module and crate import boundaries.

Checks:
  1. `pure_core_boundary`: pure `loom-core` modules (`thread_fsm`, `readiness`, `checks`,
     `autopilot`, `scope`, `schedule`, `logstream`, `openui`, `runnable`) never import
     `crate::hub`, `std::fs`, or `std::process` in production code (outside pinned
     read-only exceptions).
  2. `view_boundary`: `crates/loom-app/src/view/` never imports `loom_core::store`,
     `std::fs`, `std::process`, or `rune_kit::{Dialog, Toast}` (outside `view/dialog.rs`)
     in production code.
  3. `prod_no_test_imports`: production Rust under `crates/*/src/` (outside `#[cfg(test)]` code
     and the `loom-fakeagent` crate itself) never names `loom_fakeagent` or the test-support
     `testing` module (`loom_engine::testing`).
  4. `zero_scan`: any rule that matches 0 files fails (a moved folder or a wrong glob would
     otherwise report ok without checking anything).
"""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

PURE_CORE_MODULES = (
    "thread_fsm",
    "readiness",
    "checks",
    "autopilot",
    "scope",
    "schedule",
    "logstream",
    "routing",
    "runnable",
)

# Test-only code that production Rust must not name. No production file needs any of them today,
# so there is no exception list: add `(relative path, symbol)` pairs to ALLOWED_PROD_TEST_IMPORTS
# only with a reason.
PROD_TEST_IMPORT_RES = (
    (re.compile(r"\bloom_fakeagent\b"), "loom_fakeagent"),
    (re.compile(r"\b(?:loom_engine|crate|super)::testing\b"), "the test-support `testing` module"),
    (re.compile(r"\buse\s+(?:loom_engine|crate|super)::\{[^}]*\btesting\b"), "the test-support `testing` module"),
)
ALLOWED_PROD_TEST_IMPORTS = set()
# Every PROD_TEST_IMPORT_RES match contains one of these words. A file with none of them is skipped
# without reading it line by line, and most files have none.
PROD_TEST_IMPORT_WORDS = ("loom_fakeagent", "testing")
# The harness crate is test support by definition; its own sources may name themselves.
PROD_TEST_IMPORT_EXEMPT_CRATES = {"loom-fakeagent"}

# Read-only filesystem metadata/symlink probes in pure loom-core modules.
ALLOWED_PURE_CORE_FS = {
    ("crates/loom-core/src/scope.rs", "std::fs::canonicalize"),
    ("crates/loom-core/src/runnable.rs", "std::fs::metadata"),
}

TEST_MOD_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+", re.M)

# Direct path patterns (match both `use foo::bar` and inline `foo::bar::...`).
CRATE_HUB_RE = re.compile(r"\bcrate::hub\b")
CRATE_USE_HUB_RE = re.compile(r"\buse\s+crate::\{[^}]*\bhub\b")
STD_FS_RE = re.compile(r"\bstd::fs\b")
STD_USE_FS_RE = re.compile(r"\buse\s+std::\{[^}]*\bfs\b")
STD_PROCESS_RE = re.compile(r"\bstd::process\b")
STD_USE_PROCESS_RE = re.compile(r"\buse\s+std::\{[^}]*\bprocess\b")
STD_NET_RE = re.compile(r"\bstd::net\b")
STD_USE_NET_RE = re.compile(r"\buse\s+std::\{[^}]*\bnet\b")
LOOM_GENUI_FORBIDDEN_RE = (
    (re.compile(r"\bloom_core\b"), "loom_core"),
    (re.compile(r"\bloom_engine\b"), "loom_engine"),
    (re.compile(r"\bloom_app\b"), "loom_app"),
)
LOOM_STORE_RE = re.compile(r"\bloom_core::store\b")
LOOM_USE_STORE_RE = re.compile(r"\buse\s+loom_core::\{[^}]*\bstore\b")
RUNE_KIT_DIALOG_TOAST_RE = re.compile(r"\brune_kit::(?:Dialog|Toast)\b")
RUNE_KIT_USE_DIALOG_TOAST_RE = re.compile(r"\buse\s+rune_kit::\{[^}]*\b(?:Dialog|Toast)\b")


def _strip_comment(line):
    return line.split("//", 1)[0]


def _prod_only(text):
    m = TEST_MOD_RE.search(text)
    return text[: m.start()] if m else text


def _scan_pure_core(root):
    core_src = root / "crates/loom-core/src"
    files = []
    for mod in PURE_CORE_MODULES:
        f = core_src / f"{mod}.rs"
        if f.is_file():
            files.append(f)
        d = core_src / mod
        if d.is_dir():
            files.extend(sorted(d.rglob("*.rs")))

    violations = []
    for path in files:
        rel = path.relative_to(root).as_posix()
        prod = _prod_only(path.read_text(encoding="utf-8", errors="ignore"))
        for lineno, line in enumerate(prod.splitlines(), 1):
            code = _strip_comment(line)
            if not code.strip():
                continue
            if CRATE_HUB_RE.search(code) or CRATE_USE_HUB_RE.search(code):
                violations.append({
                    "rule": "pure_core_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"pure loom-core module must not import crate::hub: {line.strip()}",
                })
            if STD_FS_RE.search(code) or STD_USE_FS_RE.search(code):
                allowed = any(
                    rel == a_rel and sym in code
                    for a_rel, sym in ALLOWED_PURE_CORE_FS
                )
                if not allowed:
                    violations.append({
                        "rule": "pure_core_boundary",
                        "file": rel,
                        "line": lineno,
                        "detail": f"pure loom-core module must not import std::fs: {line.strip()}",
                    })
            if STD_PROCESS_RE.search(code) or STD_USE_PROCESS_RE.search(code):
                violations.append({
                    "rule": "pure_core_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"pure loom-core module must not import std::process: {line.strip()}",
                })
    return len(files), violations


def _scan_view_boundary(root):
    view_dir = root / "crates/loom-app/src/view"
    if not view_dir.is_dir():
        return 0, []
    files = sorted(view_dir.rglob("*.rs"))
    violations = []
    for path in files:
        rel = path.relative_to(root).as_posix()
        prod = _prod_only(path.read_text(encoding="utf-8", errors="ignore"))
        for lineno, line in enumerate(prod.splitlines(), 1):
            code = _strip_comment(line)
            if not code.strip():
                continue
            if LOOM_STORE_RE.search(code) or LOOM_USE_STORE_RE.search(code):
                violations.append({
                    "rule": "view_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"view/ must not import loom_core::store: {line.strip()}",
                })
            if STD_FS_RE.search(code) or STD_USE_FS_RE.search(code):
                violations.append({
                    "rule": "view_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"view/ must not import std::fs: {line.strip()}",
                })
            if STD_PROCESS_RE.search(code) or STD_USE_PROCESS_RE.search(code):
                violations.append({
                    "rule": "view_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"view/ must not import std::process: {line.strip()}",
                })
            if rel != "crates/loom-app/src/view/dialog.rs":
                if RUNE_KIT_DIALOG_TOAST_RE.search(code) or RUNE_KIT_USE_DIALOG_TOAST_RE.search(code):
                    violations.append({
                        "rule": "view_boundary",
                        "file": rel,
                        "line": lineno,
                        "detail": f"view/ must not import rune_kit::{{Dialog, Toast}} outside view/dialog.rs: {line.strip()}",
                    })
    return len(files), violations


def _scan_prod_test_imports(root):
    crates_dir = root / "crates"
    files = []
    if crates_dir.is_dir():
        for cdir in sorted(crates_dir.iterdir()):
            src = cdir / "src"
            if cdir.name in PROD_TEST_IMPORT_EXEMPT_CRATES or not src.is_dir():
                continue
            files.extend(p for p in sorted(src.rglob("*.rs")) if p.name != "tests.rs")
    violations = []
    for path in files:
        text = path.read_text(encoding="utf-8", errors="ignore")
        if not any(word in text for word in PROD_TEST_IMPORT_WORDS):
            continue
        rel = path.relative_to(root).as_posix()
        prod = _prod_only(text)
        test_only_next = False
        for lineno, line in enumerate(prod.splitlines(), 1):
            code = _strip_comment(line)
            if not code.strip():
                continue
            gated = test_only_next
            test_only_next = code.strip() == "#[cfg(test)]"
            if gated or rel == "crates/loom-engine/src/testing.rs":
                continue
            for rx, what in PROD_TEST_IMPORT_RES:
                if rx.search(code) and (rel, what) not in ALLOWED_PROD_TEST_IMPORTS:
                    violations.append({
                        "rule": "prod_no_test_imports",
                        "file": rel,
                        "line": lineno,
                        "detail": f"production code must not name {what}: {line.strip()}",
                    })
    return len(files), violations


def _scan_loom_genui(root):
    genui_dir = root / "crates/loom-genui/src"
    if not genui_dir.is_dir():
        return 0, []
    files = sorted(genui_dir.rglob("*.rs"))
    violations = []
    for path in files:
        rel = path.relative_to(root).as_posix()
        prod = _prod_only(path.read_text(encoding="utf-8", errors="ignore"))
        for lineno, line in enumerate(prod.splitlines(), 1):
            code = _strip_comment(line)
            if not code.strip():
                continue
            if STD_FS_RE.search(code) or STD_USE_FS_RE.search(code):
                violations.append({
                    "rule": "loom_genui_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"loom-genui must not import std::fs: {line.strip()}",
                })
            if STD_PROCESS_RE.search(code) or STD_USE_PROCESS_RE.search(code):
                violations.append({
                    "rule": "loom_genui_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"loom-genui must not import std::process: {line.strip()}",
                })
            if STD_NET_RE.search(code) or STD_USE_NET_RE.search(code):
                violations.append({
                    "rule": "loom_genui_boundary",
                    "file": rel,
                    "line": lineno,
                    "detail": f"loom-genui must not import std::net: {line.strip()}",
                })
            for rx, what in LOOM_GENUI_FORBIDDEN_RE:
                if rx.search(code):
                    violations.append({
                        "rule": "loom_genui_boundary",
                        "file": rel,
                        "line": lineno,
                        "detail": f"loom-genui must not import {what}: {line.strip()}",
                    })
    return len(files), violations


def _zero_scan(counts):
    """One violation per rule that scanned 0 files."""
    return [
        {
            "rule": "zero_scan",
            "file": "-",
            "line": 0,
            "detail": f"`{rule}` scanned 0 files: its folder moved or its glob is wrong, so it would pass without checking anything",
        }
        for rule, n in counts.items()
        if n == 0
    ]


def scan_repo(root=ROOT):
    """Run all boundary checks under `root` and return a structured result dict."""
    n_core, v_core = _scan_pure_core(root)
    n_view, v_view = _scan_view_boundary(root)
    n_prod, v_prod = _scan_prod_test_imports(root)
    n_genui, v_genui = _scan_loom_genui(root)
    counts = {
        "pure_core_boundary": n_core,
        "view_boundary": n_view,
        "prod_no_test_imports": n_prod,
        "loom_genui_boundary": n_genui,
    }
    violations = v_core + v_view + v_prod + v_genui + _zero_scan(counts)
    return {
        "ok": len(violations) == 0,
        "files_checked": n_core + n_view + n_prod + n_genui,
        "violations": violations,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args(argv)
    res = scan_repo(ROOT)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1
    if not res["ok"]:
        print(f"boundaries: {len(res['violations'])} violation(s) found:")
        for v in res["violations"]:
            print(f"  [{v['rule']}] {v['file']}:{v['line']}: {v['detail']}")
        return 1
    print(f"boundaries: ok ({res['files_checked']} file(s) checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
