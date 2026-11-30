#!/usr/bin/env python3
"""Seven state names (phase 4, R5.17): the user sees Waiting on you, Ready for review, Parked on
limit, Working, Queued, Merging and Done. The engine's internal words "Landing" and "Idle" are
not state names any more.

Fails when a string literal in crates/loom-app/src (the app's UI strings, scenes included) or in
the coordinator's prompt text (crates/loom-core/src/coordinator/prompt.rs, the system prompt and
the thread table it builds) contains "Landing" or "Idle" as a word, in any case for the prompt's
prose and capitalised for the app (lowercase keys such as `composer-idle` are not words the user
reads as a state).

The prompt's `set_thread_state` action keeps its identifiers ("waiting_on_you|idle|resolved"):
they are values the coordinator sends back, not names shown, and old replies must keep working.
That one quoted identifier list is the only allowed match.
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
for path in sorted(app.rglob("*.rs")):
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

if bad:
    print("State names the user should not see (use loom_core::model::DisplayState):")
    for b in bad:
        print("  " + b)
    sys.exit(1)
print("state names: no 'Landing' or 'Idle' in app strings or the coordinator prompt")
