#!/usr/bin/env python3
"""Static lints for recurring Loom agent mistakes.

Enforces five rules that caused repeated regressions across PRs:
  1. `test_git_config`: every `Command::new("git")` in Rust test code sets
     `GIT_CONFIG_GLOBAL` ("/dev/null") and `GIT_CONFIG_NOSYSTEM` ("1"), so tests
     never trigger commit-signing dialogs.
  2. `bare_http_status`: production Rust code outside `loom-engine/src/event.rs`
     never matches bare 4xx/5xx status substrings (`.contains("429")`, etc.);
     use `loom_engine::event::http_status` / `http_statuses`.
  3. `tabs_missing_scrolls_false`: `SegmentedControl` chains using both `.fit()`
     and `.as_tabs()` in `crates/loom-app/src` must pass `.scrolls(false)` (or an
     explicit `.scrolls(...)`) so Rune's `ScrollOverflow` does not clip the groove border.
  4. `personal_identifier`: code, scripts, docs, and fixtures never contain the home folder
     path of the person who runs the check.
  5. `flaky_expiry`: every entry in `scripts/flaky.json` has an `expires` date
     (YYYY-MM-DD) that has not passed.

Exceptions require an inline comment naming the rule, reason, and expiry date:
    // hygiene-allow: <rule> (<reason>, expires YYYY-MM-DD)
"""
import argparse
import datetime
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

ALLOW_RE = re.compile(r"hygiene-allow:\s*([a-z0-9_]+)\s*\([^)]*expires\s+(\d{4}-\d{2}-\d{2})\)")
BARE_HTTP_RE = re.compile(
    r'(?:\.contains\s*\(\s*|[!=]=\s*)"(?:408|409|425|429|500|502|503|504|529)"'
)
# The home folder of whoever runs the check, so no name is stored in the repository.
PERSONAL_RE = re.compile(re.escape(str(Path.home())) + r"(?=/|\b)")
GIT_CMD_RE = re.compile(r'\bCommand::new\s*\(\s*"git"\s*\)')


def _strip_comment(line):
    return line.split("//", 1)[0]


def _parse_expiry(date_str):
    try:
        return datetime.date.fromisoformat(date_str)
    except ValueError:
        return None


def _allowed(line, rule, today=None):
    m = ALLOW_RE.search(line)
    if not m or m.group(1) != rule:
        return False
    expiry = _parse_expiry(m.group(2))
    if expiry is None:
        return False
    ref_day = today if today is not None else datetime.date.today()
    return expiry >= ref_day


TEST_MOD_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+", re.M)


def _split_prod_and_test(text):
    m = TEST_MOD_RE.search(text)
    if not m:
        return text, "", 1
    idx = m.start()
    test_start_line = text[:idx].count("\n") + 1
    return text[:idx], text[idx:], test_start_line


def _scan_test_git_config(rel, text, start_line, today=None):
    """Every Command::new("git") in test code must isolate GIT_CONFIG_GLOBAL and GIT_CONFIG_NOSYSTEM."""
    issues = []
    lines = text.splitlines()
    for i, line in enumerate(lines):
        code = _strip_comment(line)
        if not GIT_CMD_RE.search(code):
            continue
        if _allowed(line, "test_git_config", today):
            continue
        # Inspect the enclosing function/closure body (up to 16 lines forward, stopping at the
        # closing brace or next `fn` so an adjacent helper cannot mask a missing env call).
        window_lines = [code]
        for nxt in lines[i + 1 : min(len(lines), i + 17)]:
            c = _strip_comment(nxt)
            stripped = c.strip()
            if stripped == "}" or stripped.startswith(("fn ", "pub fn ", "pub(crate) fn ")):
                break
            window_lines.append(c)
        window = "\n".join(window_lines)
        has_global = "GIT_CONFIG_GLOBAL" in window
        has_nosystem = "GIT_CONFIG_NOSYSTEM" in window
        if not (has_global and has_nosystem):
            issues.append({
                "rule": "test_git_config",
                "file": rel,
                "line": start_line + i,
                "detail": (
                    'test git command lacks GIT_CONFIG_GLOBAL="/dev/null" and GIT_CONFIG_NOSYSTEM="1" '
                    '(triggers commit-signing prompts); add .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")'
                ),
            })
    return issues


def _scan_bare_http_status(rel, prod, today=None):
    if rel == "crates/loom-engine/src/event.rs":
        return []
    issues = []
    for i, line in enumerate(prod.splitlines(), 1):
        code = _strip_comment(line)
        m = BARE_HTTP_RE.search(code)
        if m and not _allowed(line, "bare_http_status", today):
            issues.append({
                "rule": "bare_http_status",
                "file": rel,
                "line": i,
                "detail": (
                    f"bare HTTP status check `{m.group(0).strip()}`; "
                    "use loom_engine::event::http_status or loom_engine::event::http_statuses instead"
                ),
            })
    return issues


def _scan_tabs_scrolls_false(rel, prod, today=None):
    if not rel.startswith("crates/loom-app/src/"):
        return []
    issues = []
    lines = prod.splitlines()
    for i, line in enumerate(lines):
        code = _strip_comment(line)
        if ".as_tabs(" not in code:
            continue
        if _allowed(line, "tabs_missing_scrolls_false", today):
            continue
        # Check the statement window (3 lines back, 4 lines forward) for `.fit(` and `.scrolls(`.
        lo = max(0, i - 3)
        hi = min(len(lines), i + 5)
        window = "\n".join(_strip_comment(l) for l in lines[lo:hi])
        if ".fit(" in window and ".scrolls(" not in window:
            issues.append({
                "rule": "tabs_missing_scrolls_false",
                "file": rel,
                "line": i + 1,
                "detail": (
                    "SegmentedControl::as_tabs().fit() wraps in ScrollOverflow and clips the groove border "
                    "(Rune aaaee0e8); add .scrolls(false)"
                ),
            })
    return issues


def _iter_repo_text_files(root):
    scan_paths = []
    for base in ("crates", "scripts", "bin", "docs", "fixtures"):
        d = root / base
        if d.is_dir():
            for p in sorted(d.rglob("*")):
                if p.is_file() and p.suffix in {".rs", ".py", ".sh", ".md", ".toml", ".json", ".mjs", ".txt", ""}:
                    scan_paths.append(p)
    for p in sorted(root.glob("*.md")):
        if p.name not in ("AGENTS.md", "CLAUDE.md") and not p.is_symlink():
            scan_paths.append(p)
    return scan_paths


def _scan_personal(root, today=None):
    issues = []
    for p in _iter_repo_text_files(root):
        rel = p.relative_to(root).as_posix()
        if rel in ("scripts/check_repo_hygiene.py", "scripts/test_checks.py"):
            continue
        try:
            text = p.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for i, line in enumerate(text.splitlines(), 1):
            m = PERSONAL_RE.search(line)
            if m and not _allowed(line, "personal_identifier", today):
                issues.append({
                    "rule": "personal_identifier",
                    "file": rel,
                    "line": i,
                    "detail": (
                        f"personal identifier `{m.group(0)}`; "
                        "scrub or replace with a generic placeholder"
                    ),
                })
    return issues


def _scan_expired_allows(root, today):
    issues = []
    for p in _iter_repo_text_files(root):
        rel = p.relative_to(root).as_posix()
        if rel in ("scripts/check_repo_hygiene.py", "scripts/test_checks.py"):
            continue
        try:
            text = p.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for i, line in enumerate(text.splitlines(), 1):
            m = ALLOW_RE.search(line)
            if not m:
                continue
            rule, date_str = m.group(1), m.group(2)
            expiry = _parse_expiry(date_str)
            if expiry is None:
                issues.append({
                    "rule": "expired_hygiene_allow",
                    "file": rel,
                    "line": i,
                    "detail": f"hygiene-allow for `{rule}` has invalid expiry date `{date_str}`",
                })
            elif expiry < today:
                issues.append({
                    "rule": "expired_hygiene_allow",
                    "file": rel,
                    "line": i,
                    "detail": (
                        f"hygiene-allow for `{rule}` expired on {date_str} "
                        f"(today is {today.isoformat()}); fix the underlying issue or renew with a reason"
                    ),
                })
    return issues


def _scan_flaky_expiry(root, today):
    flaky_path = root / "scripts/flaky.json"
    if not flaky_path.is_file():
        return []
    try:
        data = json.loads(flaky_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        return [{"rule": "flaky_expiry", "file": "scripts/flaky.json", "line": 1, "detail": f"unreadable flaky.json: {exc}"}]
    issues = []
    for idx, entry in enumerate(data.get("tests") or [], 1):
        name = entry.get("test", f"#{idx}") if isinstance(entry, dict) else f"#{idx}"
        date_str = entry.get("expires") if isinstance(entry, dict) else None
        if not isinstance(date_str, str) or not date_str.strip():
            issues.append({
                "rule": "flaky_expiry",
                "file": "scripts/flaky.json",
                "line": idx,
                "detail": f"flaky test `{name}` is missing required `expires` (YYYY-MM-DD)",
            })
            continue
        expiry = _parse_expiry(date_str.strip())
        if expiry is None:
            issues.append({
                "rule": "flaky_expiry",
                "file": "scripts/flaky.json",
                "line": idx,
                "detail": f"flaky test `{name}` has invalid expiry date `{date_str}`",
            })
        elif expiry < today:
            issues.append({
                "rule": "flaky_expiry",
                "file": "scripts/flaky.json",
                "line": idx,
                "detail": f"flaky test `{name}` expired on {date_str} (today is {today.isoformat()}); fix the flake or renew with a reason",
            })
    return issues


def scan_repo(root=ROOT, today=None):
    """Run all repo hygiene checks under `root` and return a list of issue dicts."""
    ref_day = today if today is not None else datetime.date.today()
    issues = []
    crates_dir = root / "crates"
    if crates_dir.is_dir():
        for p in sorted(crates_dir.rglob("*.rs")):
            rel = p.relative_to(root).as_posix()
            text = p.read_text(encoding="utf-8", errors="ignore")
            is_integration_test = "/tests/" in f"/{rel}"
            if is_integration_test:
                issues.extend(_scan_test_git_config(rel, text, 1, ref_day))
            else:
                prod, test_part, test_start = _split_prod_and_test(text)
                issues.extend(_scan_bare_http_status(rel, prod, ref_day))
                issues.extend(_scan_tabs_scrolls_false(rel, prod, ref_day))
                if test_part:
                    issues.extend(_scan_test_git_config(rel, test_part, test_start, ref_day))
    issues.extend(_scan_personal(root, ref_day))
    issues.extend(_scan_expired_allows(root, ref_day))
    issues.extend(_scan_flaky_expiry(root, ref_day))
    return issues


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args()
    issues = scan_repo(ROOT)
    if args.json:
        print(json.dumps({"ok": not issues, "issues": issues}))
        sys.exit(0 if not issues else 1)
    if issues:
        print(f"repo_hygiene: {len(issues)} issue(s) found:")
        for it in issues:
            print(f"  [{it['rule']}] {it['file']}:{it['line']}: {it['detail']}")
        sys.exit(1)
    print("repo_hygiene: ok (test git config, HTTP status reader, as_tabs scrolls, personal identifiers)")


if __name__ == "__main__":
    main()
