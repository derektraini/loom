# Loom status

Overnight hillclimb build. One row per milestone; evidence is in `evidence/<milestone>/`
(`verify.json`, `scorecard.md`, `logs/`, `scenes/`). States: DONE (verify green), BLOCKED, DEFERRED.

| Milestone | State | Evidence | Notes |
|---|---|---|---|
| M0 Scaffold + Rune proof | DONE | [scorecard](evidence/m0/scorecard.md) · [conversation light](evidence/m0/scenes/conversation-light.png) · [tree](evidence/m0/scenes/conversation.json) | Cold Rune build 1m41s on the private toolchain. 5/5 checks pass. |
| M1 Engine | DONE | [scorecard](evidence/m1/scorecard.md) | PASS 11 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Real CLI: doctor, deltas, schema, permission, interrupt, resume. |
| M2 Usable chat | DONE | [scorecard](evidence/m2/scorecard.md) · [scenes](evidence/m2/scenes/) | PASS 20 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M3 Threads | DONE | [scorecard](evidence/m3/scorecard.md) · [scenes](evidence/m3/scenes/) | PASS 33 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M4 Overview | DONE | [scorecard](evidence/m4/scorecard.md) · [scenes](evidence/m4/scenes/) | PASS 48 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M5 Standing context | DONE | [scorecard](evidence/m5/scorecard.md) · [scenes](evidence/m5/scenes/) | PASS 55 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M6 Library + review | DONE | [scorecard](evidence/m6/scorecard.md) · [scenes](evidence/m6/scenes/) | PASS 62 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M7 Usage + lifecycle | DONE | [scorecard](evidence/m7/scorecard.md) · [scenes](evidence/m7/scenes/) | PASS 73 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Code for M2-M7 landed together ahead of the ladder; this commit records the milestone verify run. |
| M8 pi | pending | | |
| M9 Schedules + polish | pending | | |
| M10 Wrap | pending | | |

## Spike answers so far

- **S1** Rune at rev `7f12372e` builds on macOS 27.3 with Rust 1.99.1 (native Metal backend, no fallback needed). Cold build of the app crate: 1m41s.
- **S2** `headless_runtime` gives `setup` a no-op waker, but `rt.frame()` calls `poll`, so hub events pushed from another thread are drained by framing. Proven by `ui_smoke::a_typed_message_round_trips…`.
- **S3** Kit `TextArea`: `Key::Text` types into the focused field; plain Enter calls `on_submit`; Shift+Enter is the newline.
- **S4** `SplitView` + inspector + streaming `Markdown` + `ScrollSpec::stick_bottom()` compose. `virtual_rows` is not used yet (plain keyed column); revisit if long conversations are slow.
- **S5** `--script` against live processes was not attempted; dynamic flows are driven through `headless_runtime` tests (the plan's fallback), scripts stay for fixture scenes.

## Decisions taken without blocking (defaults used)

1. Element keys are flat (`composer-input`), not slash paths; see `docs/keys.md`.
2. Thread branches are `loom/<project>/<tid>-<slug>` (the plan had `loom/<tid>-<slug>`) so two projects on one repository cannot collide.
3. Evidence is committed in the repo under `evidence/` (the plan put it under `~/Developer/Results`), per the brief.

## Decisions for Derek

(none yet)
