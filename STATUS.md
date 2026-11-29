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
| M8 pi | DONE | [scorecard](evidence/m8/scorecard.md) · [scenes](evidence/m8/scenes/) | PASS 77 · FAIL 0 · BLOCKED 0 · DEFERRED 0. pi adapter (RPC threads, JSON-mode coordinator), fake pi mode, real pi smoke through the repo-local install. |
| M9 Schedules + polish | DONE | [scorecard](evidence/m9/scorecard.md) · [scenes](evidence/m9/scenes/) | PASS 84 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Schedules, notifications policy + dot, visual review pass (see evidence/visual-review.json). |
| M10 Wrap | DONE with gaps | [scorecard](evidence/m10/scorecard.md) · [scenes](evidence/m10/scenes/) | PASS 111 · FAIL 0 · BLOCKED 1 · DEFERRED 3 (M7.limit-real BLOCKED; M7.project-icon, M9.notify-delivery, M10.import-session DEFERRED). Release bundle at /Volumes/Mini-External/Development/Builds/loom/Loom.app, REPORT.md, full real-CLI smoke in evidence/all (PASS 111, FAIL 0, BLOCKED 1, DEFERRED 3). |

Counts in each row are cumulative at the time that milestone was tagged; checks added later
(the review fixes, extra tests) appear from M10 on. The final word is `evidence/all/` (full run
with real-CLI checks: PASS 111 · FAIL 0 · BLOCKED 1 · DEFERRED 3) and [REPORT.md](REPORT.md).
Not passing: `M7.limit-real` BLOCKED, `M7.project-icon` DEFERRED, `M9.notify-delivery` DEFERRED,
`M10.import-session` DEFERRED, each with its cause in the scorecard.

## On first launch (things only Derek can do)

- macOS will ask whether Loom may access a removable volume the first time it touches a repository or worktree on `/Volumes/Mini-External`. Allow it; Loom waits on that prompt.
- macOS will ask whether Loom may send notifications the first time one is posted. Until it is allowed, the Overview dot and in-app toasts carry the same news.
- The bundle is ad-hoc signed. If Gatekeeper objects when it is opened from Finder, right-click > Open once.

## Spikes

All twelve are answered in [SPIKES.md](SPIKES.md) (S1–S5 Rune, S6–S10 claude protocol, S11 notifications, S12 pi).

## Decisions taken without blocking (defaults used)

1. Element keys are flat (`composer-input`), not slash paths; see `docs/keys.md`.
2. Thread branches are `loom/<project>/<tid>-<slug>` (the plan had `loom/<tid>-<slug>`) so two projects on one repository cannot collide.
3. Evidence is committed in the repo under `evidence/` (the plan put it under `~/Developer/Results`), per the brief.
4. The worker ceiling is 2 running threads across the whole app (the brief), not the plan's default of 3. The Settings picker offers 1 or 2.
5. A coordinator error or timeout retries the same event once; only a reply that is not an envelope gets a "repair" prompt. After the one retry the manual chooser appears (amendment A4).
6. "Allow for this thread" allows the whole tool for the session and is remembered by Loom across process respawns (the CLI's own session rules die with the process; spike S10).
7. `AskUserQuestion` from a worker is denied with a message telling it to ask through its report (spike S7). Workers cannot open an interview UI.
8. The in-app merge is built, guarded as the plan specified (clean checkout on the base branch, `--no-ff`, abort on conflict, never push). The cross-review suggested shipping only "Copy merge command"; both are on the Review page.
9. Code for M2–M7 was written in one pass ahead of the ladder; each milestone still has its own verify run, commit and tag.
10. After M9 an independent read-only review of the hub found twelve defects. All were fixed with regression tests (`crates/loom-core/tests/hub_safety.rs`) before M10; REPORT.md lists them.
11. First-run exploration and every other app-originated turn are propose-only in the executor, not just in the prompt: a `start_thread` from such a turn becomes a suggestion card.
12. A `base` named by the coordinator must be an existing local branch; anything else is refused with a note.

## Decisions for Derek

1. **Default permission mode for threads.** It is `auto`, the plan's default. In spike S6 the CLI's own classifier, in `auto`, ran an `rm -rf` on a directory outside the working directory without asking (a scratch directory made for the test, on haiku). Loom cannot make `auto` ask. Options: keep `auto` (least friction), or default new projects to `acceptEdits` (file edits pass, commands ask in the thread). The setting is per project in Settings > General either way.
2. **pi on PATH.** pi is not installed globally on this Mac. For the build it is installed repo-local at `.tools/pi` and the real smoke uses it through `LOOM_PI_BIN`. The app shows "pi · not installed" until pi is on PATH or `pi_bin` is set in `~/Library/Application Support/Loom/config.json`. Install it globally, or point the config at a copy you choose?
3. **Keep the in-app merge button?** It only runs in a clean checkout on the base branch and aborts on conflict, but it does write a merge commit into your real repository when you click it. The alternative is copy-command only.
4. **Hosted inference is the reading of "local" used here** (amendment A6): everything Loom owns stays on this Mac, and prompts go to the model provider through your own signed-in `claude` / `pi`. The New project dialog and Settings say so. Confirm that is what you want.
5. **The app name, bundle id and icon** are "Loom", `dev.loom.app` and a generated letter-mark (`scripts/make_icon.py`). Say if you want different ones; each is one line to change.
6. **Default models.** New projects default to opus/low for the coordinator and opus/medium for threads (the Projects defaults). All real-CLI checks ran on haiku at low effort. Change the defaults in `config.json` if opus everywhere is more than you want to spend.
