#!/usr/bin/env python3
"""State names (phase 4, R5.17, and nine since Failed and Stopped joined): the user sees Waiting
on you, Failed, Ready for review, Parked on limit, Working, Queued, Merging, Stopped and Done. The
engine's internal words "Landing" and "Idle" are not state names any more.

Fails when a string literal in crates/loom-app/src (the app's UI strings, scenes included) or in
the coordinator's prompt text (crates/loom-core/src/coordinator/prompt.rs, the system prompt and
the thread table it builds) contains "Landing" or "Idle" as a word, in any case for the prompt's
prose and capitalised for the app (lowercase keys such as `composer-idle` are not words the user
reads as a state).

The prompt's `set_thread_state` action keeps its identifiers ("waiting_on_you|idle|resolved"):
they are values the coordinator sends back, not names shown, and old replies must keep working.
That one quoted identifier list is the only allowed match.

It also fails when Rust code under crates/*/src (tests included) compares a `.kind` or `.status`
to a string literal (`.kind == "user"`, `.status != "open"`): stored rows and their states are
typed enums (loom_core::model), so a state is matched, never spelled.
"""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
app = root / "crates" / "loom-app" / "src"
prompt = root / "crates" / "loom-core" / "src" / "coordinator" / "prompt.rs"

# A Rust string literal: "..." with escapes, or a raw r#"..."# string.
literal = re.compile(r'r#"(?:.|\n)*?"#|"(?:[^"\\\n]|\\.)*"')
app_word = re.compile(r"\b(Landing|Idle)\b")
prompt_word = re.compile(r"\b(landing|idle)\b", re.IGNORECASE)
ALLOWED_IDENTIFIERS = '"waiting_on_you|idle|resolved"'


def strip_tests(text: str) -> str:
    """Drop a trailing #[cfg(test)] module: tests may name the engine's states on purpose."""
    i = text.find("#[cfg(test)]")
    return text if i < 0 else text[:i]


def line_of(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


bad = []
app_files = sorted(app.rglob("*.rs"))
all_files = sorted(root.glob("crates/*/src/**/*.rs"))
if not app_files or not all_files or not prompt.is_file():
    # Fail closed: a moved folder or a wrong glob must not read as "no bad state names".
    print(f"state names scanned {len(app_files)} app file(s), {len(all_files)} crate file(s) and prompt.rs {'found' if prompt.is_file() else 'missing'}: a folder moved or a glob is wrong, so the check would pass without checking anything")
    sys.exit(1)
for path in app_files:
    text = strip_tests(path.read_text())
    for m in literal.finditer(text):
        lit = m.group(0)
        if app_word.search(lit):
            bad.append(f"{path.relative_to(root)}:{line_of(text, m.start())}: {lit[:100]}")

text = strip_tests(prompt.read_text())
for m in literal.finditer(text):
    lit = m.group(0).replace(ALLOWED_IDENTIFIERS, "")
    for w in prompt_word.finditer(lit):
        ctx = lit[max(0, w.start() - 40): w.end() + 40].replace("\n", " ")
        bad.append(f"{prompt.relative_to(root)}:{line_of(text, m.start() + w.start())}: ...{ctx}...")

# A kind or status spelled as a string: `.kind == "..."`, `.status != r"..."`.
spelled = re.compile(r'\.(kind|status)\s*[!=]=\s*r?#*"')
compared = []
for path in all_files:
    for lineno, line in enumerate(path.read_text().splitlines(), 1):
        if spelled.search(line.split("//", 1)[0]):
            compared.append(f"{path.relative_to(root)}:{lineno}: {line.strip()[:100]}")

if compared:
    print("A kind or status compared to a string (match the typed enum in loom_core::model instead):")
    for c in compared:
        print("  " + c)
if bad:
    print("State names the user should not see (use loom_core::model::DisplayState):")
    for b in bad:
        print("  " + b)
if bad or compared:
    sys.exit(1)
print("state names: no 'Landing' or 'Idle' in app strings or the coordinator prompt, and no kind or status spelled as a string")
