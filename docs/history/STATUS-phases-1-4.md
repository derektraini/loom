# Loom status

Phase 1 (m0-m10) was the overnight hillclimb build; phase 2 (p1-p5, below the first table) is the Tier 1 follow-up; phase 3 (q1-q5) is Tier 2; phase 4 (r1-r6) is the design critique fixes. One row per milestone; evidence is in `evidence/<milestone>/`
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
with real-CLI checks: PASS 111 · FAIL 0 · BLOCKED 1 · DEFERRED 3) and [REPORT-phases-1-4.md](REPORT-phases-1-4.md).
Not passing: `M7.limit-real` BLOCKED, `M7.project-icon` DEFERRED, `M9.notify-delivery` DEFERRED,
`M10.import-session` DEFERRED, each with its cause in the scorecard.

## Phase 2: Tier 1 (branch `phase2/tier1`)

The five Tier 1 items from the competitive analysis, as a ladder P1-P5 on top of m10. Worktree:
`~/Developer/Worktrees/loom/phase2-tier1`. Evidence is in `evidence/p<N>/` (same shape as
phase 1) and `evidence/phase2/windowed/` (screenshots of the real window). Merging this branch
into `main` is Derek's call; nothing here touches `main`.

**Final word for phase 2:** `evidence/all/` (run 2026-11-29 10:16 PT, every check re-run
including all real-CLI checks): whole ladder PASS 167 · FAIL 0 · BLOCKED 2 · DEFERRED 3;
phase-2 checks alone PASS 56 · FAIL 0 · BLOCKED 1 · DEFERRED 0. Not passing in phase 2:
`P2.limit-real` BLOCKED (a real usage-limit stop cannot be provoked without exhausting the
plan). Report: the "Phase 2: Tier 1" section of [REPORT-phases-1-4.md](REPORT-phases-1-4.md). Loom.app at
`/Volumes/Mini-External/Development/Builds/loom/Loom.app` is rebuilt from this branch.

| Milestone | State | Evidence | Notes |
|---|---|---|---|
| P1 Activity strip + dither field | DONE | [scorecard](evidence/p1/scorecard.md) · [scenes](evidence/p1/scenes/) | P1 checks: PASS 17 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 128 · FAIL 0 · BLOCKED 1 · DEFERRED 3. Activity strip, dither field, launch and first-project moments, approvals above the composer, motion tokens. |
| P2 Usage-limit park and resume + limits strip | DONE with gaps | [scorecard](evidence/p2/scorecard.md) · [scenes](evidence/p2/scenes/) | P2 checks: PASS 9 · FAIL 0 · BLOCKED 1 · DEFERRED 0. Whole ladder at this tag: PASS 137 · FAIL 0 · BLOCKED 2 · DEFERRED 3 (P2.limit-real: BLOCKED). Usage-limit park and resume (restart-safe, reset + grace, manual-only said in place), account-wide limit meters, the Overview limits strip. |
| P3 Composer send modes | DONE | [scorecard](evidence/p3/scorecard.md) · [scenes](evidence/p3/scenes/) | P3 checks: PASS 13 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 150 · FAIL 0 · BLOCKED 2 · DEFERRED 3. Composer send modes: steer (acknowledged by the CLI), interrupt-and-send, queue with remove controls; state-aware hint lines; coordinator and pi parity said in place. |
| P4 Per-turn checkpoints + revert | DONE | [scorecard](evidence/p4/scorecard.md) · [scenes](evidence/p4/scenes/) | P4 checks: PASS 10 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 160 · FAIL 0 · BLOCKED 2 · DEFERRED 3. Per-turn checkpoints in hidden refs, the checkpoint list, revert files / chat / both (each undoable), outside-change conflict, pruning. |
| P5 Diff line annotation | DONE | [scorecard](evidence/p5/scorecard.md) · [scenes](evidence/p5/scenes/) | P5 checks: PASS 7 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 167 · FAIL 0 · BLOCKED 2 · DEFERRED 3. Diff line annotation: comments inline under any diff line, open/resolved by hand, one batched Send comments message; works for claude and pi. Also the spawn-race fix (threads stuck at queued). |

### Phase 2: decisions taken without blocking (the brief's defaults, or mine where it was silent)

1. **The strip is app-wide, not per project.** It names the current project's coordinator and threads first, then other projects' (suffixed with the project name), because the two worker slots are shared across the app and "is Loom doing anything?" is an app-level question.
2. **A thread parked on a limit that Loom will resume itself is not counted as "waiting on you"** (it has its own chip and the field's countdown). A park with manual resume only is counted, and says so.
3. **Continuous dither motion is drawn by re-running the view at 30 fps while the field is moving** (Rune has no per-frame canvas hook). A quiet, waiting or parked field asks for no frames; the window still draws nothing at rest.
4. **Kit overlays, controls and pane disclosure use zero-bounce springs at the token durations** (160 / 120 / 240 ms). Rune's kit types those three slots as springs, so they are ease-out in shape but not the literal `cubic-bezier(0.23, 1, 0.32, 1)`. Everything Loom draws itself (strip segments, cards, approvals, suggestion rows, press feedback) uses the exact curves from `theme::motion`.
5. **The sidebar's busy mark is the dither field too**, and the row's subtitle says what is busy ("1 thread working", "Coordinator is thinking…"). The kit spinner is no longer used anywhere; `scripts/check_no_glyph_visuals.py` keeps it that way.
6. **The first-project moment is remembered in `state.json` (`welcomed`)**, and an install that already has projects counts as welcomed: it plays for the first project ever created on this Mac, once.
7. **The fake CLI gained `run_ms` on tool steps** so a running tool can be observed by a test.
7a. **Every process spawn is serialized** behind one lock (`loom_engine::proc::spawn_locked`): git, the CLIs, `caffeinate`, setup commands, and the test helpers that run beside a hub. The cost is that two spawns cannot overlap, which is microseconds; waiting on a child is not under the lock.
8. **A park keeps the thread in the Waiting on you group** (the state machine is unchanged, so the M7 limit tests still hold), but everything that names it says "parked": the pill ("Parked on limit"), the Overview row, the strip chip and the sidebar (no attention dot for an auto-resuming park).
9. **Grace period after a reset is 30 s** (`limit_grace_secs` in `config.json`). The brief said "a short grace period".
10. **Resume sends one app-written line** ("The usage limit has reset. Continue where you left off.") into the same provider session. The user's own message is never sent again; `P2.park-resume` counts the writes.
11. **Limit meters are account-wide and persisted** (`limits.json`), replacing the per-project copy, so the Overview shows the last known bars at launch with an "as reported … ago" line. A window whose reset has passed since then is drawn faint and labelled "reset since last report" rather than shown as still full.
12. **pi: no bars.** pi's RPC reports neither utilisation nor a reset time, so the limits strip draws nothing for it and, in a project that uses pi, says so in one line; a pi limit stop is always manual-resume, and the thread says pi does not report a reset.
13. **Steering is real for claude, and measured, not assumed.** A spike against the installed CLI (2.1.326) showed a message written mid-turn is folded into the running turn at the next tool boundary, with no second `result`. Sessions now pass `--replay-user-messages`; the CLI's echo says when each message was taken, so a steer is marked "steered into the running turn" and is not counted as an owed turn (phase 1 assumed every mid-turn message ran as its own turn and held a worker slot up to 30 s for it). If no tool step is left, the message does run as its own turn, and is not marked steered.
14. **The coordinator cannot be steered** (each of its turns is a one-shot process with no input channel). While it is busy, Enter falls back to the queue and the hint says so; Cmd+Enter stops the turn and sends; Option+Enter queues. A message typed while it is busy used to enter the conversation at once and wait; it now waits in the visible queue, where it can still be removed.
15. **The queue is Loom's, for both providers.** A queued message is not written to the CLI until its turn comes, which is what lets it be removed. pi's own `followUp` queue is not used.
16. **Queued messages go one per completed turn, in order.** After a stop, an error or a limit they stay queued (listed, removable, "Send now") and are never sent at launch.
17. **Found and fixed: a pi adapter race.** pi answers a prompt command before its run starts; a line in that gap cleared the adapter's "run in flight" flag, so a message sent right then went out without `streamingBehavior` and pi rejected it. The flag is now lowered only when a run actually ends.
18. **The fake CLI now folds mid-turn messages at tool boundaries** (when started with `--replay-user-messages`), like the real one. One loomctl test that relied on the old behaviour to get two turns now waits between its messages.
19. **Checkpoint refs carry the project slug**: `refs/loom/checkpoints/<project>/<thread-id>/<turn-index>` (the brief had `<thread-id>/<turn-index>`). Two projects on one repository both have a `t-0001`; phase 1 put the slug in thread branch names for the same reason. A revert's own checkpoint is `<turn-index>-before-revert-<id>`.
20. **Every ended turn is checkpointed, not only completed ones** (stopped, failed, limit-stopped, cut off by a quit or pause), plus one at the thread's start. Otherwise what an interrupted turn left in the worktree would look like a change made outside the thread and block every later files revert.
21. **A files revert never moves `HEAD` or rewrites history.** It makes the worktree's files equal the checkpoint's (written through a temporary index; files created since are removed) and leaves commits where they are, so later commits show up as uncommitted differences. The worktree's own index is not touched.
22. **"Changed outside the thread" means: the worktree is not what the thread last left there** (its last checkpoint or its last revert, kept as a tree id on the thread). The revert stops before anything is written, names the files, and takes no checkpoint.
23. **A chat revert also resets what the agent remembers.** The provider session cannot be rewound, so the thread moves to a fresh session whose first message carries the conversation up to that point, and the thread says so. Undoing the revert goes back to the original session untouched, so that undo is exact.
24. **A thread without its own worktree** (the repository's "use worktree" switch off) **has chat checkpoints only**: its files are your checkout, shared with other threads, so Loom neither snapshots nor reverts them, and the checkpoint list says so in place. Research threads snapshot their private work folder into a bare repository beside the thread.
25. **Ignored files are not in a snapshot** (`.gitignore` is honoured), so a revert does not restore or remove build output or `node_modules`.
26. **The diff view is the Review page**, so that is where lines take comments (the "+" the kit's diff shows beside a hovered line number; a selection of lines makes a range comment).
27. **A sent comment stays open.** Sending marks it "sent to the thread"; only the reviewer resolves it. "Send comments" sends the open comments that were not sent before, so nothing is posted twice.
28. **A comment whose line is no longer in the diff is listed above the diff** with its `file:line`, so a sent comment stays visible after the thread changes the code under it. Comments are anchored by file, side and line number; they are not re-anchored when lines move.
29. **The batch is an ordinary message to the thread** (steered into a running turn, sent otherwise), which is why it is the same for claude and pi.

### Phase 2: decisions for Derek

None of these blocked the ladder; each names what I did in the meantime.

1. **`main` is already at `p5`; one commit is still only on the branch.** RESOLVED 2026-11-29: Derek approved the merge, and main was then fast-forwarded through the final report commit (6c45ed0); nothing remains branch-only. At 10:11 PT on 2026-11-29 `main` was fast-forwarded to `p5` (`5a0576c`) from the main checkout. That was not me: I only ever committed in this worktree. The branch has one commit after `p5`, `479b5a4` and what follows it: the final full verify run (`evidence/all`), both REPORT.md scorecards and this file. No code differs. `git merge --ff-only phase2/tier1` on `main` picks it up when you want it.
2. **The strip is app-wide.** DECIDED 2026-11-29 (Derek): keep current behavior. It names the open project's coordinator and threads first, then other projects' (with the project's name). Say if you would rather it only speak for the open project.
3. **A thread parked on a limit stays in the "Waiting on you" group** DECIDED 2026-11-29 (Derek): keep current behavior., labelled "Parked on limit", because I left phase 1's state machine alone. It is not counted as waiting on you anywhere else (strip, Dock, sidebar). A seventh Overview group, "Parked", would be the cleaner answer; it is a state-machine change, so I did not make it unasked.
4. **Resume grace period: 30 seconds** DECIDED 2026-11-29 (Derek): keep current behavior. after the reported reset (`limit_grace_secs`). Say if you want it longer.
5. **Reverting chat gives the agent a fresh session** DECIDED 2026-11-29 (Derek): keep current behavior. briefed with the conversation up to that point, because a provider session cannot be rewound. The alternative is to keep the session and only hide the later turns from you, which leaves the agent remembering what you reverted. I chose the first.
6. **Checkpoint refs include the project slug** DECIDED 2026-11-29 (Derek): keep current behavior. (`refs/loom/checkpoints/<project>/<thread>/<turn>`), one level more than the brief's name, so two projects on one repository cannot collide.
7. **No cap on checkpoints.** DECIDED 2026-11-29 (Derek): keep current behavior. One hidden ref per ended turn, kept until the project is deleted. Say if you want a limit (for example the last 50 per thread).
8. **Enter while the coordinator is busy now queues visibly** DECIDED 2026-11-29 (Derek): keep current behavior. instead of entering the conversation at once (the coordinator's turn cannot be steered). The message can be removed until its turn comes.
9. **Diff comments are not re-anchored** DECIDED 2026-11-29 (Derek): keep current behavior. when the thread edits the file; a comment whose line has left the diff is listed above it. Re-anchoring by content is possible later.
10. **Found and fixed, worth knowing about: a thread could hang at "queued" forever.** A race between two process spawns (phase 1 code; REPORT.md, "What phase 2 found in phase 1's code", item 1) showed up as a real check that stalled in three full verify runs. It is fixed on this branch only. If you keep using the m10 build from `main` in the meantime, a new thread that sits at "Waiting for a free worker slot" with free slots is this bug: quit and reopen Loom.
11. **Still not provable here:** a real usage-limit stop (`M7.limit-real`, `P2.limit-real`, BLOCKED by design), and a delivered desktop notification (`M9.notify-delivery`, DEFERRED: the permission prompt is yours).

## Phase 3: Tier 2 (branch `phase3/tier2`)

The five Tier 2 items, as a ladder Q1-Q5 on top of phase 2. Worktree:
`~/Developer/Worktrees/loom/phase3-tier2`. Evidence is in `evidence/q<N>/`. The design every
milestone is built to is [docs/design/PHASE3-tier2.md](docs/design/PHASE3-tier2.md). Merging this
branch into `main` is Derek's call; nothing here touches `main`.

**Final word for phase 3:** `evidence/all/` (run 2026-11-29 19:41 PT, every check re-run
including all real-CLI checks): whole ladder PASS 272 · FAIL 0 · BLOCKED 2 · DEFERRED 1;
phase-3 checks alone PASS 103 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Not passing anywhere in the
ladder: `M7.limit-real` and `P2.limit-real` BLOCKED (a real usage-limit stop cannot be provoked
without exhausting the plan), `M9.notify-delivery` DEFERRED (the macOS permission prompt is
yours; "Send test notification" in Settings > General raises it). Phase 3 closed two of phase
1's deferred rows: `M7.project-icon` (Q5) and `M10.import-session` (Q3). Report: the phase-3
sections of [REPORT-phases-1-4.md](REPORT-phases-1-4.md), from "What phase 3 added". Loom.app at
`/Volumes/Mini-External/Development/Builds/loom/Loom.app` is rebuilt from this branch.
Windowed screenshots: `evidence/phase3/windowed/`. Tags `q1` … `q5` are on this branch.

| Milestone | State | Evidence | Notes |
|---|---|---|---|
| Q1 Same-thread provider handoff | DONE | [scorecard](evidence/q1/scorecard.md) · [scenes](evidence/q1/scenes/) | Q1 checks: PASS 23 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 190 · FAIL 0 · BLOCKED 2 · DEFERRED 3. Same-thread provider handoff: Continue on pi / claude in place, the packet (instructions, one-shot summary, last 10 turns), the event in the thread and on the strip, parked threads hand their pending turn over, the coordinator can only propose. Implemented by an Opus worker; reviewed and integrated by Fable. |
| Q2 Fan-out compare | DONE | [scorecard](evidence/q2/scorecard.md) · [scenes](evidence/q2/scenes/) | Q2 checks: PASS 20 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 210 · FAIL 0 · BLOCKED 2 · DEFERRED 3. Fan-out compare: one prompt, 2 to 4 attempts from one pinned commit, the counted ceiling exception (4 for members of an active group, 2 otherwise), the compare page, pick a winner through the guarded merge, losers archived losslessly and reopenable, the coordinator can only propose. Implemented by an Opus worker; reviewed and integrated by Fable. |
| Q3 Session import | DONE | [scorecard](evidence/q3/scorecard.md) · [scenes](evidence/q3/scenes/) | Q3 checks: PASS 23 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 234 · FAIL 0 · BLOCKED 2 · DEFERRED 2. Session import: the Import session list from the CLIs' own stores (claude and pi), import binds a thread to the native session and resumes it in place, sessions in other folders work there, read-only imports continue as a new thread with a handoff packet. Closes M10.import-session. Implemented by an Opus worker; reviewed and integrated by Fable. |
| Q4 Prompt library + merge-blocking todos | DONE | [scorecard](evidence/q4/scorecard.md) · [scenes](evidence/q4/scenes/) | Q4 checks: PASS 21 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 255 · FAIL 0 · BLOCKED 2 · DEFERRED 2. Prompt library and merge-blocking todos: saved prompts (global and per project) with a fuzzy picker in both composers (Cmd+P), the project todo list, the merge guard that names unchecked blockers (also for a fan-out pick), Make todo on a diff comment, suggested todos only on accept. Implemented by an Opus worker; reviewed and integrated by Fable. |
| Q5 Project icons + notification path | DONE | [scorecard](evidence/q5/scorecard.md) · [scenes](evidence/q5/scenes/) | Q5 checks: PASS 11 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 267 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Project icons and the notification path: a built-in set of ten icons (letter-mark in six colors, four dither tiles) chosen in Settings and shown in the sidebar and Overview; Send test notification with an in-place result; a usage-limit park notifies as parked. Closes M7.project-icon; M9.notify-delivery stays deferred on the macOS permission prompt. Implemented by an Opus worker; reviewed and integrated by Fable. |

### Phase 3: who built what (orchestration split)

Derek's instruction, 2026-11-29, mid-run: Fable is orchestrator, architect and reviewer; each
milestone is implemented by an Opus worker thread (`claude-opus-5-5` on the claudeAgent
instance), briefed from the design document, at most three at once. Fable keeps the ladder, the
review of every worker's diff and verify output, integration onto `phase3/tier2`, the tags, the
verify harness, this file and the report.

Written by Fable directly, before the split and as scaffolding for it (commit "Phase 3
groundwork"): the design document; the model fields every milestone shares (`ThreadMeta`
segments / seed packet / fan-out / archived / work time / imported, `Checkpoint.provider`); the
handoff packet as pure text assembly with its unit tests (`crates/loom-core/src/handoff.rs`);
the three coordinator proposal actions (parsing, schema and prompt text, with stub executors);
the phase-3 verify harness (`scripts/verify.sh q<N>`, `scripts/phase3.sh`, the phase-3
scorecard block); per-worktree build folders (`scripts/env.sh`, `.loom-target`); and the lane
anchors in shared files.

Two lanes, so two workers can build at once without sharing a checkout or a build folder:
lane A (Q1, Q2, Q3, in that order) in this worktree; lane B (Q4, Q5) in
`~/Developer/Worktrees/loom/phase3-lane-b` on branch `phase3/lane-b`, merged here by Fable after
Q3, one milestone at a time, so the tags read q1 to q5 in order. Once Q1 was tagged, Q3 was
started in a third worktree (lane C, `~/Developer/Worktrees/loom/phase3-lane-c`, branch
`phase3/lane-c`, from the q1 commit) so it builds beside Q2 rather than behind it; Fable merges
it after q2. Milestone verify runs happen in a fourth checkout
(`~/Developer/Worktrees/loom/phase3-verify`) on exactly the reviewed commit, so a lane is not
blocked while its milestone is verified. T3 Code could not prepare the
second checkout itself (this thread's workspace is not the loom repository), so it is a manually
managed worktree in the place the Mac's conventions give for those.

| Milestone | Implemented by | Review verdict (Fable) |
|---|---|---|
| **Q1** | Opus worker (2 commits, `cd0674f`, `4d4cd4c`; hub, UI, scenes, 13 driven tests, 2 real checks) | ACCEPTED. One fix made by Fable directly rather than sent back (small, and the lane was waiting): the provider trail shared the header row with the id, model and place and squeezed them to "t…"; it now sits on its own line ("Ran on claude, then pi"), with the test's expected text updated to match. Found when reviewing the scene renders for the visual rubric (`M9.visual`), which Fable also recorded for the five new scenes. A second direct fix, later: one Q1 hub test read the strip note from the events collected so far instead of waiting for it (it failed once in a full run of the merged tree and passed alone); it now waits. Read in full: `hub/handoff.rs` and every hub diff, the thread view, the verify rows. Checked specifically: persist-first (the event is on disk before the summary call), the summary is one tool-less one-shot on the receiving provider and its answer is fenced by the event's number, a failed summary still hands off and says so, the parked path writes nothing more to the parked session (the test counts writes on both sides), pause / quit / crash leave the thread on its old provider, cost checkpoint restarts with the new session. Re-ran by Fable: the whole q1 ladder with both real checks (this row's evidence). |
| **Q2** | Opus worker (3 commits, `35f1d6f`, `b3fafc6`, `1cd709a`; pure ceiling rule, hub, compare page, dialog, 5 scenes, 10 driven tests, 1 real check) | ACCEPTED. One fix made by Fable directly: the first q2 verify run failed `Q2.ui-flow` on its last line, which read the screen in the same frame the thread's state changed, one frame before the thread's own "reopened" line arrived (4 of 4 reruns passed; a race in the test, not in the app). The test now waits for that line. Read: the ceiling rule (`fanout::may_start`, `has_slot_for`, `start_queued`) and the archive / reopen path in `hub/fanout.rs`; looked at all five scenes. Checked specifically: `HARD_MAX_PARALLEL` is still 2 and the existing ceiling tests pass unchanged; only members of an active group may use slots 3 and 4, app-wide; picking goes through `Hub::merge` and archives only after `on_merged` reports a merge; a worktree is removed only after a final checkpoint that is verified equal to it, otherwise it is kept and the card says so; no branch or checkpoint ref is ever deleted. |
| **Q3** | Opus worker (3 commits on `phase3/lane-c`, `28ad982`, `47ef2cb`, `79a7ec7`; engine session stores, fake-CLI records, hub import, list and thread views, 3 scenes, engine + 11 driven tests, 2 real checks) | ACCEPTED as delivered; merged into `phase3/tier2` by Fable (nine files conflicted with Q2, all two-sided insertions at the lane anchors except three one-line joins in `hub/threads.rs`, `hub/checkpoints.rs` and the smoke list, resolved by hand and proved by the full suite). Read: `hub/import.rs`, every hook in shared hub code, that `sessions.rs` only reads; looked at the import list and read-only scenes. Checked specifically: importing sends nothing; the thread is bound to the CLI's own id and resumed with the CLI's own flag, with no rename; Loom never writes to a session store and never snapshots, cleans or removes a folder it did not create; the first usage row starts from the cost the record already holds; a read-only import refuses sends in words. Direct fix by Fable after the first q3 verify run failed one row: hub tests in phases 2 and 3 that asserted on an event "already received" right after a wait on disk state now wait for the event itself (the hub writes to disk first and tells the UI a moment later, so those assertions could lose the race on a busy machine; four such lines, same change in each). Harness change by Fable: `M10.import-session` now takes the verdict of `Q3.real.R20` (a new `alias` check kind), because a row of an earlier milestone otherwise carries that milestone's old verdict. |
| **Q4** | Opus worker (3 commits on `phase3/lane-b`, `5c8c114`..`d115122`; core modules, hub, picker, todo views, 6 scenes, 11 driven tests) | ACCEPTED as delivered; merged into `phase3/tier2` by Fable (two conflicts: the composer's bottom row, which now carries both the library button and Fan out, and the three proposal executors). Integration written by Fable on top: "Pick as winner" is a merge, so the todo guard holds it too, the compare card says so beforehand, and `Q4.pick-guard` proves it. Read: `hub/library2.rs`, the merge guard in `Hub::merge`, the Review page changes, the verify rows; looked at the picker and refused-merge scenes in light and dark. Checked specifically: the guard is in the hub's merge path before anything touches git and names every blocker; todos and prompts are on disk before the UI hears; a suggested todo exists only after Accept. |
| **Q5** | Opus worker (2 commits on `phase3/lane-b`, `9184b15`, `0e7b475`; icon set and drawing, picker, notification seam, 3 scenes, tests) | ACCEPTED as delivered; merged into `phase3/tier2` by Fable (one conflict, the deferred-checks file). Also by Fable in the merge: the Settings line about the ceiling now mentions the fan-out exception, and the phase-3 rows of `docs/keys.md` are inside the table. Read: the hub and bridge diffs, `deferred.json`; looked at the picker and sidebar scenes in light and dark (icons sit in the kit's own leading slot, row heights unchanged, every row state still reads). Checked specifically: the hub validates the icon id, nothing raises the macOS prompt from a test or a headless run, the notification policy test is untouched, a park is its own kind with "parked" wording. |

### Phase 3: decisions for Derek

None of these block the ladder; each names what was done in the meantime.

1. **Fan-out ceiling.** While a fan-out group is active the total worker ceiling is 4 instead
   of 2, and only fan-out members may use the extra two slots (the brief's default). Outside a
   fan-out it stays 2. Say if you want a different number or no exception.
2. **Who writes the handoff summary.** The receiving provider, in one call with no tools, on
   the thread's own model at low effort (the provider being left may be the one that is out of
   quota). If that call fails or answers with nothing usable the handoff still happens: the
   packet's summary is assembled from the thread record (first request, last report, open
   question) and both the packet and the event say so.
3. **A handoff by itself costs only that summary call.** The new session starts with your next
   message, which carries the packet. The exception is the brief's: a parked thread's
   interrupted turn runs on the new provider at once, carried by one app-written message
   ("Continue the turn the usage limit interrupted on claude. The request was: …").
4. **Messages written while a handoff is being prepared** wait and go to the new provider. If
   the handoff is cut off (pause, quit, crash) the thread stays on its old provider and those
   messages are marked not sent, never sent later.
5. **"Allow for this thread" choices carry over** to the new provider (they are the thread's,
   not the session's). pi has no per-tool prompts, so this only matters going to claude.
6. **A chat revert across a handoff** goes back to the earlier provider when the checkpoint is
   the last thing that provider's session did (a true undo, shown in the trail as "claude, then
   pi, then claude"); otherwise it is a fresh session on the current provider, as in phase 2.
7. **If the first message to the new session cannot be confirmed delivered**, the packet is
   kept for the next message rather than dropped, so in that rare case the new session could
   receive it twice.
8. **The coordinator now sees each thread's provider** (one more column in its thread table),
   so it can propose a handoff sensibly; it gets at most one open handoff card per thread.
9. **"Make todo" moves the comment.** The comment leaves the thread's comment list (so it is
   not also sent as review feedback) and the todo keeps its file:line reference, the line's
   text and the comment's id. Todos made this way do not block the merge until you flag them.
   The alternative is to keep the comment as well; say if you want that.
10. **Prompt picker shortcut: Cmd+P**, from either composer (the coordinator's when nothing is
    focused); pressing it again closes it. "Fuzzy" means each word of the query appears in
    order, case ignored, in the name, description or body, within a short span; matches in the
    name rank first, then the description, then the body; project prompts before global on a tie.
11. **Deleting a prompt or a todo is immediate**, with no confirmation.
12. **The Merge button is disabled while a blocking todo is unchecked**, with the refusal and
    the blockers' own checkboxes above the diff; the hub refuses independently, naming them.
    The coordinator can propose todos but is not shown the current list.
13. **Project icons: a set of ten.** The letter-mark (the project's first letter as a dot
    matrix, in the dither language) in indigo (default), teal, green, amber, rose and slate,
    and four dither tiles (weave, twill, dusk, halo). Colors are the same in light and dark.
    A name in a script the dot matrix does not cover gets Loom's woven L rather than a wrong
    letter. Choosing an icon saves at once.
14. **What posts a real notification** DECIDED 2026-11-29 (Derek): keep current behavior; coordinator-replied notifications stay in the Default policy. (Unchanged policy, now written down): under the
    project's Default setting, when Loom is not frontmost: the coordinator replied; a thread
    errored; a thread needs input (a question, a permission request, a merge conflict); a
    thread parked on a usage limit (new wording: "Parked on a usage limit. Loom resumes it
    after the reset, …", or manual-resume only). "Every turn" adds each finished turn; "Off"
    posts nothing. The brief says real notifications are for waiting-on-you and parked events:
    the coordinator-replied notification is phase 1's and was kept, not removed unasked. Say if
    you want it dropped from the default.
15. **macOS permission state is not shown** beside "Send test notification": the notification
    library cannot read it without raising the prompt. The button says in place when this
    build cannot post (an unbundled debug run) and what happened otherwise.
16. **Fan-out starts from the base branch's last commit**, pinned once for the whole group.
    Uncommitted changes in your checkout are not part of the attempts (the dialog says so when
    there are any). A snapshot of uncommitted work as the starting point could never go
    through the guarded merge, which needs a clean checkout.
17. **When the ceiling exception applies.** While a group's status is active (from Start until
    a winner is picked or the group is closed), every turn of its members may use slots 3 and
    4; no other thread may. Two projects cannot stack it past 4 in total.
18. **Merging any member of an active group counts as picking it**, whether from "Pick as
    winner" or from that thread's own Review page; the others are then archived.
19. **A losing attempt that is still working when you pick** is stopped and archived when its
    turn ends (so its final checkpoint is never taken of a moving worktree).
20. **Archiving does not keep gitignored files** (`node_modules`, build output): checkpoints
    never held them (phase 2). The archive note lists them by name. Everything else,
    committed, uncommitted or untracked, is verified against the final checkpoint before the
    worktree is removed, and comes back on Reopen. The stricter alternative (keep the worktree
    whenever ignored files exist) would leave almost every real loser's worktree in place.
21. **"Close without a winner"** ends a group: the attempts stay as ordinary threads with
    their worktrees and the ceiling returns to 2.
22. **Elapsed time on a card is time spent in turns**, not wall time since the fan-out
    started; cost is the sum of that thread's usage rows ("cost not reported" for a provider
    that reports none).
23. **The removal of an archived attempt's worktree is forced** (`git worktree remove
    --force`), the only forced git operation in Loom, and only after the verified checkpoint
    above. `git.rs` says so at the top.
24. **pi sessions import the same way as claude's.** pi 1.7.0 keeps a session store and
    resumes a session by its record file (`pi --mode rpc --session <file>`), proved against the
    real CLI. The read-only kind exists for either provider when a session's folder no longer
    exists; its row says "Read-only: its folder no longer exists" and its thread offers
    "Continue as new thread" (a fresh thread on the project's thread provider, briefed with a
    handoff packet built from the imported transcript).
25. **Which sessions the list shows.** Sessions whose folder is the project repository's main
    checkout, a subfolder of it, or one of its linked worktrees; sessions already bound to a
    Loom thread are left out. "Last active" is when the CLI last wrote the record.
26. **Loom's thread brief is appended when an imported session is resumed** (as a system-prompt
    addition for that process, not stored in the session), so the thread ends its turns with
    Loom's report like any other. The session is never renamed. It resumes on the project's
    thread model and effort, not necessarily the model it was started on.
27. **An imported thread works in a folder Loom did not create**, so it gets chat checkpoints
    only: no file snapshots, no file revert, and deleting the project never removes that
    folder. The thread says so in place. A session in a linked worktree on its own branch can
    be reviewed and merged through the usual guarded merge.
28. **A long session shows its last 200 items** in Loom, with a line saying how many earlier
    ones remain in the CLI's own record.
29. **Cost of an imported session.** Loom's first usage row starts from the cost the CLI's
    record already holds, so earlier spend is never booked to Loom. (claude 2.1.326 keeps
    counting across a resume; this was measured, not assumed.)
30. **Spend note.** The real checks in this phase ran on haiku at low effort with the $0.25
    cap, as the brief requires, with one exception: while establishing how a resumed claude
    session reports cost, the Q3 worker ran the real `claude` directly from a shell rather than
    through `loomctl`, which loaded your full user configuration; two turns cost about $0.82
    in total and `--max-budget-usd 0.25` did not stop them. Nothing else exceeded the cap. The
    probe and real-check sessions the CLIs themselves created remain in `~/.claude/projects`
    and `~/.pi/agent/sessions` under scratch-path names (`q3-probe`, `smoke-real-r20`,
    `smoke-real-r21`); Loom never deletes from those stores, so they were left for you.
31. **Integration to `main` is yours.** RESOLVED 2026-11-29: Derek approved; main was fast-forwarded to the phase 3 head (a87b3d2) the same day. Everything is on `phase3/tier2` (tags `q1` … `q5`);
    `main` was not touched. `main` is an ancestor of the branch, so
    `git merge --ff-only phase3/tier2` on `main` picks it up when you want it. The branch's own
    history has merge commits (the lanes, and each milestone's verify commit).
32. **Scaffolding left behind, safe to remove.** Branches `phase3/lane-b`, `phase3/lane-c` and
    `phase3/verify` are fully merged into `phase3/tier2` and kept only as a record. Their
    worktrees and build folders were removed at the end of the run.

## Phase 4: design critique fixes (branch `phase4/polish`)

Derek commissioned a harsh design critique of the shipped app on 2026-11-30 and directed that
every finding be addressed. The brief turns them into a ladder R1-R6 on top of phase 3
(`main` at `d4617ce`). Worktree: `~/Developer/Worktrees/loom/phase4-polish`. Evidence is in
`evidence/r<N>/` (same shape as before), `evidence/phase4/scenes/` (renders with tree
assertions, light and dark) and `evidence/phase4/windowed/` (screenshots of the real window).
The design every milestone is built to is
[docs/design/PHASE4-polish.md](docs/design/PHASE4-polish.md). Merging this branch into `main`
is Derek's call; nothing here touches `main`.

**Final word for phase 4:** `evidence/all/` (run 2026-11-30 16:17 PT, every check re-run
including all 22 real-CLI checks, nothing carried): whole ladder PASS 402 · FAIL 0 · BLOCKED 2 ·
DEFERRED 1; the 272 checks of phases 1 to 3 all still pass (about thirty were re-pointed at a
surface the brief changed, none removed); phase-4 checks alone PASS 130 · FAIL 0 · BLOCKED 0 ·
DEFERRED 0. Not passing anywhere in the ladder, all as before and by design: `M7.limit-real` and
`P2.limit-real` BLOCKED (a real usage-limit stop cannot be provoked without exhausting the
plan; every limit flow is proved against the fake CLI only), `M9.notify-delivery` DEFERRED (the
macOS permission prompt is yours). Nothing in the brief was deferred. Report: the "Phase 4"
section of [REPORT-phases-1-4.md](REPORT-phases-1-4.md), with the machine-checked scorecard
(`scripts/scorecard.py --check`). Loom.app at
`/Volumes/Mini-External/Development/Builds/loom/Loom.app` is rebuilt from this branch at tag
`r6` (release build, ad-hoc signed, `codesign --verify --deep --strict` passes). Windowed
screenshots: `evidence/phase4/windowed/`. Tags `r1` … `r6` are on this branch.

| Milestone | State | Evidence | Notes |
|---|---|---|---|
| R1 Truth on the surface | DONE | [scorecard](evidence/r1/scorecard.md) · [scenes](evidence/r1/scenes/) | R1 checks: PASS 23 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 295 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Truth on the surface: one live permission card in the thread with a read-only mirror line in the conversation; compare cards sized to content with one refusal prediction that disables Pick and says why, and a one-line diff summary; the strip's priority fit with a +N more summary and nothing cut, and coarse density blocks for the strip field. Implemented by an Opus worker; reviewed and integrated by Fable. |
| R2 Text integrity | DONE | [scorecard](evidence/r2/scorecard.md) · [scenes](evidence/r2/scenes/) | R2 checks: PASS 20 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 315 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Text integrity: one truncation component (middle, end, wrap) behind every text cut, kept by a lint; paths relative to the project root in tool rows, the import list and context chips; the thread header's id line without the repository and with the branch cut in the middle; capped context chips; one counting helper with generated tests at 0, 1, 2 and 100+. Implemented by an Opus worker; reviewed and integrated by Fable. |
| R3 Say it once | DONE | [scorecard](evidence/r3/scorecard.md) · [scenes](evidence/r3/scenes/) | R3 checks: PASS 19 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 334 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Say it once: the strip is the one activity surface (the sidebar row shows the project's goal on two lines with no busy mark, the conversation has no thinking line or dither field of its own); conversation thread cards are dispatch records (title, id, what was asked) with live state in the rail only; the handoff card is titled Handoff packet with a From / written by subline. Implemented by an Opus worker; reviewed and integrated by Fable. |
| R4 Interaction rules | DONE | [scorecard](evidence/r4/scorecard.md) · [scenes](evidence/r4/scenes/) | R4 checks: PASS 30 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 364 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Interaction rules: the send control carries the Enter rule as its label (Send / Queue / Steer) with the modifiers in its tooltip, and both hint paragraphs are gone; one Revert control per checkpoint opening a menu, none on Start, the outside-changes banner as one sentence with Details; a house tooltip on every icon-only control, kept by a lint; the prompt picker attached to its composer; MATERIALIZE at 0.5 s. Implemented by an Opus worker; reviewed and integrated by Fable. |
| R5 Language, settings, icons, light | DONE | [scorecard](evidence/r5/scorecard.md) · [scenes](evidence/r5/scenes/) | R5 checks: PASS 17 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 381 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Language, settings, icons, light: seven display states (Merging and Done replace Landing, Idle and Resolved; Parked on limit is its own group) with four dot colours, shared with the coordinator's prompt; Settings saves as you go with no Save button and copy in the user's terms; four dither tiles that differ in structure at sidebar size and muted letter-marks; a measured light theme that meets dark's contrast and separation; the merge-refused banner at full width with one row shape, naming each blocker once. Implemented by an Opus worker; reviewed and integrated by Fable. |
| R6 Space and navigation | DONE | [scorecard](evidence/r6/scorecard.md) · [scenes](evidence/r6/scenes/) | R6 checks: PASS 21 · FAIL 0 · BLOCKED 0 · DEFERRED 0. Whole ladder at this tag: PASS 402 · FAIL 0 · BLOCKED 2 · DEFERRED 1. Space and navigation: the thread panel opens at 440 points (about 57 to 61 characters of prose per line) with a 384 point minimum, the coordinator pane yields first, inline code wraps whole, and nothing overflows its container at the minimum window; a project with no threads opens with the rail hidden and the first thread brings it back; Compare, Review and Settings keep the standard titlebar row with Back and the title in one shared content header. Implemented by an Opus worker; reviewed and integrated by Fable. |

### Phase 4: who built what (orchestration split)

Derek's standing model: Fable is orchestrator, architect and reviewer; each milestone is
implemented by an Opus worker thread (`claude-opus-5-5` on the claudeAgent instance), briefed
from the design document. Written by Fable directly, as groundwork (commit "Phase 4
groundwork"): the design document, the phase-4 verify harness (`scripts/verify.sh r<N>`,
`scripts/phase4.sh`, `scripts/phase4_status.py`, the phase-4 scorecard block,
`scripts/scene_assert.py`), this section. Fable also takes the windowed screenshots, runs each
milestone's verify, tags, and writes the report.

| Milestone | Implemented by | Review verdict (Fable) |
|---|---|---|
| **R1** | Opus worker (5 commits, `21a70f0`..`1868fa4`: the strip's priority fit and coarse field, the one refusal prediction and compare shape, the single live permission card and mirror line, 3 scenes, 4 driven tests, 20 checks) | ACCEPTED, with three direct fixes by Fable (small, and the ladder was waiting). (1) The compare card said its file count twice once the diff summary landed ("· 4 files" on the stat line, "4 files changed" under it, and two "No files changed yet" lines for an empty attempt): the stat line now carries only the line counts and where they come from. (2) A real staleness bug the review loop caught: `Q2.ui-flow` failed about 1 run in 8 on this branch (0 of 14 on `main`) because a turn's usage row can land after its last state change, and an open compare page was only recomputed on state changes, so a card could keep saying "cost not reported" until Refresh. The hub now recomputes a fan-out's cards when a member's usage row is recorded, and the test waits for the cost instead of reading it in the same frame (16 of 16 after). (3) The R1 windowed checks, screenshots and `scripts/windowed_shot.sh`. Read in full: `strip.rs` (`fit`, the ranks), `view/strip.rs`, `fanout::pick_refusal` and the card, `approvals` / `mirror`, `permission`. Looked at: permission, permission-two, compare, compare-todos, strip-crowded at 1280 and 900, light and dark, and the four windowed shots. Checked specifically: no Allow / Deny key exists outside the thread panel; the mirror and the card are built from the same transcript item; Pick is disabled exactly when the prediction is `Some`, including blocking todos (phase 3 left that one enabled and let the hub refuse); the hub still refuses independently (`Q4.pick-guard` unchanged); `fit` never drops the first segment and the view never puts text under the fade. Re-pointed earlier checks: `P1.ui-strip` and `P1.scene.strip-waiting` (the approval card above the composer is now the mirror line; the test answers in the thread and asserts both close together), `Q2.ui-flow` (reason wording, and the wait above), `M9.visual` (rubric entries for the three new scenes, recorded by the worker after opening the renders). Noted for later milestones, not R1's: the strip still hard-clips titles at 36 characters (R2.4), and at 900 px the conversation pane's composer row and a system line overflow (R6). |
| **R2** | Opus worker (3 commits, `45619af`, `3a99fb7`, `ec9407a`: `loom_core::words`, `trunc.rs` and every call site, `display_path`, the header meta, chips, the lint, 2 scenes, 5 driven tests, 20 checks) | ACCEPTED, with four direct fixes by Fable. (1) The worker applied relative paths to the permission card too. A permission request is a decision, not a record: the card now shows exactly what the CLI asked to run, absolute paths included (decision 14). (2) A tool row's tooltip was the shortened path; it is now the detail as the CLI reported it, so the full value really is one hover away. (3) The id line shared a row with the state pill and Review, which left the branch about twelve characters at 1280 ("loom/c…tests"); it now has its own row under the title and shows head and tail of the branch. (4) The demo fixtures' tool rows carried a made-up "/src/cart/total.ts"; they now carry the worktree's absolute path, as a real CLI does, and render relative. Also fixed: `R1.perm-mirror-tracks` (the R1 worker's test) counted a mirror line that was still playing its exit and failed once in a full run; it now waits for the one line it expects. Read in full: `trunc.rs`, `words.rs`, `check_truncation.py`, the thread header and tool rows; skimmed every call-site change. Looked at: long-values at 1280 and 900, long-values-dialog, import-list, overview-groups, light and dark. Checked specifically: the lint's allowlist is empty; `clip` survives only in loom-core's prompt assembly; a value that fits has no tooltip; the remove control of a chip keeps its size. Re-pointed earlier checks: `Q3.ui-list` (the import row shows its folder relative to the project; the absolute path appears only in the folder-difference warning). Not done in R2, by design order: the sidebar goal still ends with the kit's own ellipsis (the kit's row takes a string, not an element); R3 rebuilds that row and wraps the goal. |
| **R3** | Opus worker (3 commits, `8de40d6`, `48b0ae0`, `b946acf`: the app-built sidebar project row, the conversation without its thinking row, dispatch-record cards with `ConvEntry.asked`, the handoff card's title and subline, 3 scenes, 2 driven tests, 15 checks) | ACCEPTED, with two direct fixes by Fable. (1) The worker retitled the card but kept the packet's own Markdown heading, "Handoff packet: <thread title>", because the packet is shown as sent. That heading is the line the critique quoted (the thread's name twice in 40 pixels), so the packet itself no longer has one: it opens with "This thread, \"<title>\", was running on claude and continues with you (pi) from here", which is still exactly what the agent receives (decision 18). (2) In the `handoff-packet` scene the open packet pushes the card's two lines above the panel's edge, so the acceptance could not be seen; added the `handoff-card` scene (packet closed), a check that reads it, and the windowed shot from it. Also by Fable: the R3 windowed checks and screenshots; two rubric notes that described the old surfaces (`strip-thinking`, `handoff-packet`) rewritten after re-viewing. Read in full: `project_row` in `view/sidebar.rs`, `thread_card`, the fan-out record, `handoff::card_lines` / `Author`. Looked at: say-once, dispatch-records, handoff-card, handoff-continued, strip-thinking, light and dark, and three windowed shots. Checked specifically: "Coordinator is thinking" is on screen once in the thinking state and the only dither field outside a thread panel is the strip's; the custom sidebar row keeps the kit row's keys, focus, selection and accessible name (`Q5.ui-icons` passes unchanged); a card written before this phase still opens its thread and simply has no "asked" line until the transcript is loaded. Re-pointed earlier checks: `P1.ui-strip` and `P1.scene.strip-thinking` (no `conv-stream` while nothing has streamed; the sentence once), `Q1.ui-menu` and the `Q3` read-only-import test (the card's new title and subline; the packet's opening sentence), `Q1.packet` and the hub's handoff test (the packet's opening). |
| **R4** | Opus worker (2 commits, `252e234`, `927c2d5`: `compose::SendControl`, both composers, the Revert menu and the banner's Details, `theme::help_look` / `icon_button` and every icon button, the anchored picker, `MATERIALIZE`, 6 scenes, driven tests, 27 checks, two lints) | ACCEPTED as delivered, with one fixture fix by Fable (the mid-turn scene's tool row carried a path outside the thread's worktree, so it could not render relative) and the R4 windowed checks and screenshots, including a real hover tooltip. Read in full: `compose.rs`, `theme::help_look` and `icon_button`, `check_tooltips.py`, the checkpoints view; skimmed the icon-button call sites. Looked at: composer-idle and composer-midturn at 1280 and 900, checkpoints, checkpoints-menu, checkpoints-details, the picker on each composer at 1280 and 900, light and dark, and six windowed shots. Checked specifically: the label is a function of the composer's state only and Enter sends the mode the label names (the unit test walks every state); nothing in either composer leaves it at 900x600; the Start checkpoint has no revert control; "Revert both" is the warning colour and an option that cannot apply is disabled with its reason; no motion token other than `MATERIALIZE` changed (`HELP_DELAY` and `HELP_SKIP` are new). Re-pointed earlier checks: `P3.hints`, `P3.ui-thread`, `P3.ui-coordinator`, `P3.scene.composer-queue` (the hint lines became the send control's label and tooltip), `P4.ui-checkpoints`, `P4.scene.thread-checkpoints` (three buttons became the one Revert menu), `P4.conflict` (gained the changed-files list), `M9.visual` (two notes rewritten, six entries added). Not done, with the reason: the kit's own Dialog and Toast close buttons have no tooltip; the kit builds them and offers no way to set one (they do carry an accessible label). |
| **R5** | Opus worker (4 commits, `5f36746`..`49bc72e`: `DisplayState` and every caller, the prompt's state names, the Settings save model and copy, four redrawn tiles and the muted letter-marks, `theme::light_pass` with its measured test, the banner, 2 scenes, driven tests, 16 checks, the state-name lint) | ACCEPTED, with one direct fix by Fable: the merge-refused banner's sentence quoted every blocking todo and then listed the same todos in the rows under it; the sentence now gives the count and what to do, and each blocker is named once, by its row (the hub's own refusal, shown as a toast with no list beside it, still names them). Read in full: `DisplayState` and its tests, the prompt diff, `check_state_names.py`, the light-pass test; skimmed the Settings and icon changes. Looked at: overview-states, sidebar-icons-all, settings-general, review-blocked, the icon picker, light and dark. Checked specifically: nothing on disk or in the state machine changed (the hub tests that drive states pass untouched); four dot colours in the rail (warning, success, accent, neutral); the prompt changed only in the state names it shows and one sentence explaining them, and `set_thread_state` keeps its stored values; all four tiles ship with their ids, and are told apart at 16 points in the sidebar render; the light palette now meets or beats dark on every measured contrast and step, and dark is untouched. Found by the worker's tests and fixed by it: the hub's echo of a saved instruction replaced the field (and its caret) while typing. Re-pointed earlier checks: `M4.scene.overview-groups` and `M4.ui-suggestions` (group keys by display state), `M5.ui-settings` and `M5.scene.settings-general` (no Save button: Cmd+Enter or blur saves, Escape restores), `Q5.icon-drawing` (pairwise difference instead of "distinct Bayer patterns"), `Q4.ui-guard` (the banner's sentence), `M9.a11y` (an old race: it now waits for the turn to end), `M9.visual` (notes rewritten, entries added). A slip of Fable's own, corrected: the first `r5` tag was cut before this row, decisions 27-32 and the `R5.banner-says-once` check were on disk (the command that wrote them had been skipped by a failed step before it, and the commit after it went ahead); they were added and R5 was verified and tagged again. |
| **R6** | Opus worker (4 commits, `e6e0f1b`..`21a2e29`: `rail.rs` (pane widths, who yields, when the rail shows), `prose.rs` (inline code that wraps whole), `view::surface` (one content header for Compare, Review and Settings), 3 scenes, driven tests, 19 checks) | ACCEPTED as delivered; Fable added the R6 windowed checks and screenshots. Read in full: `rail.rs` and its tests, `prose.rs`, `view::surface`; skimmed the state wiring and the re-pointed tests. Looked at: rail-empty, rail-empty-opened, code-wrap, thread-open at 1280 and 900x560, compare, review and the settings pages with the new header, light and dark, and five windowed shots. Checked specifically: at 1280 the thread panel's prose measures 57 to 61 characters per line (45 to 55 at its 384 point minimum); the coordinator pane yields first, then the rail, then the sidebar, and only the drawn widths are fitted (the stored widths and the kit's resize spring are untouched); a tree check over 15 scenes at 900x560 finds nothing crossing its container; an inline code span sits on one line; a fresh project opens with the rail hidden, the toggle still opens it, the first thread opens it unless it was closed by hand; nothing sits beside the traffic lights on any full-window surface and Escape still goes back. Re-pointed earlier checks: the `ui_flows` tests that reach the Context tab on a fresh project (they open the rail first), `the_dot_shows…` and `the_window_reopens…` (they close the rail by hand, so the first thread leaves it closed), `Q4.ui-picker` (the caret is moved to the end before typing in the wider composer), `R2.toolbar-title` (the fixture's project name is longer, since the short one now fits at 900). |

### Phase 4: decisions taken without blocking

Numbering continues per phase, as before. Each names what was done; none stalled the ladder.

1. **One worker at a time, in the one worktree.** The brief caps workers at three; it does not
   require three. R1-R6 all edit the same view files (the thread panel, the conversation, the
   theme, the scenes), and phase 3's two lanes cost a nine-file conflict merge for features
   that barely overlapped. T3 Code also cannot prepare a second checkout for a worker here
   (this thread's workspace is not the loom repository), and a worker's checkout is not
   something the orchestrator makes by hand. So the ladder runs in order, R1 to R6, each on
   top of the reviewed result of the one before.
2. **An earlier check is re-pointed, never dropped, where the brief changes its surface.**
   Several of the 272 baseline checks describe things the brief deletes or renames (the
   approval card above the coordinator composer, the hint lines under both composers, the
   three revert buttons, the Save button, the Landing / Idle / Resolved groups). Each keeps
   its id and is updated to prove the same thing about the new surface; the re-pointed checks
   are listed per milestone in the table above.
3. **The mirror line opens the thread.** R1.1 says the coordinator conversation shows a
   read-only mirror with no buttons. It has no Allow or Deny; the line itself is one pressable
   row that opens the thread where the answer is given, so the decision stays in one place and
   is one click away.
4. **The strip draws its segments in priority order** (waiting on you, parked, working,
   coordinator, queued), not coordinator-before-threads as in phase 2, so what drops when
   space runs out is always the tail and the "+N more" summary sits at the end.
5. **Two critique findings have no ladder item and are addressed inside R1.** The strip's
   dither field reading as a QR code at 48 px (critique section 1): the field draws coarser
   cells at strip size; the dither language, modes and motion are unchanged. "One grey weight
   for everything" (section 3.3): the one live permission card gets a treatment different in
   kind (a solid warning rule and the raised surface), since R1.1 makes it the single
   consequential element. The rest of 3.3 (pane and card separation) is R5.20's measured pass.
6. **The sidebar's wordless busy mark goes with its activity text (R3.9).** Phase 2 paired the
   row's dither mark with words in the subtitle; with the subtitle back to the goal, a dither
   field without words would break the pairing rule. The attention and unread dots stay
   (navigation between projects); the strip names what is busy, for every project.
7. **Mid-turn, the coordinator composer shows Stop and Queue side by side (R4.12).** The send
   control's label depends only on the composer's state, never on whether text is typed, so
   Stop can no longer take the send control's place.
8. **"Parked on limit" becomes its own Overview group (R5.17).** The brief lists it as a UI
   state; phase 2 kept parked threads inside "Waiting on you" (decision 3 for Derek there,
   which named a separate group as the cleaner answer). The engine's state machine is still
   unchanged: the grouping is a display mapping (`DisplayState` in `loom-core`), shared by the
   app and the coordinator's prompt. What counts as waiting on you (strip, Dock, sidebar dot)
   is unchanged.
9. **Settings text fields save on blur and on Enter; Escape restores the last saved value
   (R5.18).** With no Save button there is no Discard either.
10. **An empty project's rail is hidden, not removed (R6.23).** The toolbar toggle still opens
    it (Context and Scheduled live there); it opens by itself at the first thread unless the
    user closed it by hand in that session.

11. **Whole segments only, so a crowded strip can leave room unused (R1.3).** The brief says
    whole segments drop in reverse priority; the fit therefore stops at the first segment that
    does not fit, even when a shorter, lower-priority one behind it would. In the crowded
    fixture at 1280 that shows the waiting segment, one parked thread and "+5 more" with a
    fifth of the line empty. The alternative (let a later, shorter segment jump the queue, or
    shorten a middle segment's title to fill the line) trades the fixed priority order for
    density; say if you want it.
12. **A thread's question has no card to mirror (R1.1).** The brief extends the one-live-card
    rule to question cards. A worker cannot open an interview UI (phase 1 decision 7): its
    question arrives as its report and is answered through the thread's composer, and the
    conversation never showed it. Nothing was added; the strip's waiting segment and the
    Overview already point at it.
13. **"Pick as winner" is disabled while a blocking todo is unchecked (R1.2).** Phase 3 left
    it enabled with a note and let the hub refuse; the brief's rule (never an enabled button
    the same screen says will fail) now covers it. The hub still refuses independently.

14. **A permission card shows the request verbatim (R2.5).** Paths are shown relative to the
    project root in tool rows, the import list and context chips (the brief's list). The
    permission card is not on that list and is left exact: what you approve is what the CLI
    asked to run, character for character.
15. **A truncated value's tooltip appears only while it is actually cut (R2.4)**, and a tool
    row's tooltip is the detail as the CLI reported it (absolute path), not the shortened form.
16. **A repository's name prefixes relative paths only when the project has more than one
    repository (R2.5)**; outside every root the home folder reads as `~`.
17. **The thread's id line ("t-0002 · opus · branch") has its own row under the title (R2.6)**,
    above the state pill and Review, so the branch keeps its head and tail at the standard
    width.

18. **The handoff packet has no heading of its own (R3.11).** It used to start "# Handoff
    packet: <thread title>", shown right under the panel's title. It now starts with its first
    sentence, which names the thread for the receiving agent; the card on screen carries the
    title "Handoff packet". What is shown is still exactly what is sent. Packets written before
    this change keep their old heading (they are history and are not rewritten).
19. **A thread card remembers what was asked (R3.10).** The conversation entry stores the
    thread's first request (`asked`), so the record reads the same after a restart. Cards
    written before this phase show the line once their thread's transcript has been loaded.
20. **Every project row in the sidebar is 60 points high (R3.9)**, with the goal on up to two
    lines; a project without a goal shows its open-thread count there. "Paused" is a word
    beside the name.
21. **While the coordinator thinks and nothing has streamed, the conversation shows nothing
    new (R3.9).** The strip says it and the composer shows Stop. Streamed reply text still
    appears as it arrives.

22. **A read-only imported thread has no send control at all (R4.12).** The design's table
    said "disabled, label unchanged" for a composer that refuses messages. Nothing can ever be
    sent from a read-only import, so its composer card says why and offers "Continue as new
    thread" instead of a dead Send (phase 3's check for this is unchanged). Paused and
    archived composers do keep a disabled, labelled control whose tooltip is the reason.
23. **The send control is disabled while the draft is empty, with the same label and tooltip
    (R4.12).** The label never depends on whether text is typed.
24. **Tooltip timing (R4.14).** 0.45 s before the first tooltip, then instant for 0.6 s while
    the pointer moves along a row of controls; fade in with the popover token from the entrance
    scale, out a little faster; a keyboard focus shows it at once. A truncated value's tooltip
    (R2) uses the same look.
25. **The Revert menu opens under its button, right edges aligned (R4.13)**, and enters with
    the house appear from the corner beside the button (the kit's menu has no motion of its
    own). "Before a revert" rows keep a Revert control: that row is the undo.
26. **The prompt picker takes the width of the composer that summoned it (R4.15)**, attached
    above it with a 6 point gap, in the same place whether opened by the button or by Cmd+P.

27. **The seven display states and their dots (R5.17).** Waiting on you (warning), Ready for
    review (success), Parked on limit (neutral; warning when resume is manual), Working
    (accent), Queued (neutral), Merging (accent), Done (neutral): four colours. Idle and
    Resolved both read Done; a Done thread still takes a message, and one that was resolved is
    reopened by it, as before. The thread menu says "Mark done". The engine's states and
    everything on disk are unchanged.
28. **The coordinator sees the same seven names (R5.17)** in its thread table, with one line
    that lists them. The `set_thread_state` action keeps its stored values
    (`waiting_on_you|idle|resolved`) and now says what each shows as. The real-CLI checks in
    the final run exercise the changed prompt.
29. **Settings saves as you go (R5.18).** A text field saves on blur, on Enter (Cmd+Enter in a
    multi-line field) and when you leave the page, and says "Saved" beside itself for two
    seconds; Escape restores the last saved value (with nothing to restore, the first Escape
    lets go of the field and the second goes Back). The one remaining Save is the prompt
    form's, which creates a prompt rather than changing a setting.
30. **All four dither tiles ship, redrawn (R5.19):** weave is a coarse check, twill a sparse
    diagonal, dusk a dense gradient, halo a hollow ring. The unit test requires every pair to
    differ by at least 0.12 per pixel and 0.06 at a 4x4 glance at 16 points; the closest pair
    measures 0.140 and 0.077. Letter-mark colours keep their hues at lower chroma (teal
    0.07, green 0.07, amber 0.08, rose 0.09; indigo is the app's accent and is unchanged).
31. **Light theme, measured (R5.20).** In light the sidebar now sits a step below the page and
    cards a step below that, and muted and faint text were darkened until they meet dark's
    contrast on both the page and a card (faint on the page: 3.00 before, 4.75 after; dark is
    4.58). Dark is untouched. The numbers are held by `theme::tests`.
32. **The merge-refused banner names each blocker once (R5.21).** Its sentence gives the count
    and what to do; the rows under it are the names. A row without a file reference says "no
    file reference" where the reference would be. Checkboxes are 24 points in every todo row,
    not only the banner's.

33. **Pane widths (R6.22).** The rail (where a thread opens) opens at 440 points, minimum 384,
    maximum 720 (it was 380, 300, 640); the sidebar is unchanged at 248; the coordinator pane's
    own minimum is 316. When the window is too narrow the coordinator pane yields first, then
    the rail, then the sidebar. A rail width you set by dragging is kept; only what is drawn
    is fitted to the window.
34. **Thread prose keeps break-anywhere wrapping (R6.22).** The design said to drop it; the
    kit only breaks inside a word that is longer than the whole line, which is the brief's own
    exception, and dropping it would let a long path overflow the panel. The split chip came
    from the ordinary space inside `new Date()`: inside an inline code span every break point
    is now closed, so the span wraps whole (copying gives the original text). The coordinator
    conversation gets the same treatment.
35. **What counts as closing the rail "by hand" (R6.23):** the toolbar toggle and
    Cmd+Option+I. Dragging the grip until the pane collapses does not (the kit gives no signal
    for it). A rail left closed in an earlier session is opened by a project's first thread;
    switching between projects keeps a rail you closed.
36. **One content header for Compare, Review and Settings (R6.24):** Back, the surface's title
    and its own actions, under a titlebar row that carries the project's name and nothing
    else. The Settings title reads "Settings" (the project's name is in the titlebar).

37. **Integration to `main` is yours.** Everything is on `phase4/polish` (tags `r1` … `r6`); RESOLVED 2026-11-30: Derek approved; main was fast-forwarded to the phase 4 head (89fe315) the same day.
    `main` was not touched and is an ancestor of the branch, so
    `git merge --ff-only phase4/polish` on `main` picks it up when you want it.
38. **Spend.** Workers ran no real CLI. The only real-CLI use in this phase is the final
    `LOOM_REAL=1 scripts/verify.sh all`, which re-ran the 22 real checks of phases 1 to 3
    through `loomctl` on haiku at low effort with the $0.25 cap per call, as in earlier phases.
    No limit was provoked. Those checks are also the proof that the coordinator still routes
    with the renamed states (decision 28) and that a handoff still works with the packet's new
    opening (decision 18).
39. **Windowed screenshots are from the branch's debug build at each milestone**, at 1280x690
    (this Mac's display is 1280x720, so a 1280x800 window does not fit) and 900x600, in dark
    appearance. The release bundle was rebuilt afterwards from the same code at `r6`.

### Phase 4: tooltip inventory (R4.14)

Every icon-only control in the app, its key and its label. The label is the tooltip unless a
shorter tooltip is noted. `scripts/check_tooltips.py` (check `R4.tooltip-lint`) fails on an icon
button built any other way than `theme::icon_button`, which sets both.

| Control | Key | Label (= tooltip unless noted) |
|---|---|---|
| Overview toggle | `overview-toggle` | Show overview / Hide overview |
| Project settings (sliders) | `settings-open` | Project settings |
| Sidebar toggle (kit) | `sidebar-toggle` | Show sidebar / Hide sidebar (the kit's own tooltip) |
| Prompt library, coordinator composer | `composer-library` | Prompt library (tooltip "Prompt library (Cmd+P)") |
| Prompt library, thread composer | `thread-composer-library` | Prompt library (tooltip "Prompt library (Cmd+P)") |
| Stop the coordinator's turn | `composer-stop` | Stop the coordinator's turn |
| Remove queued message, coordinator | `cqueue:<id>:remove` | Remove queued message |
| Remove queued message, thread | `tqueue:<n>:remove` | Remove queued message |
| Back to threads | `thread-back` | Back to threads |
| Thread actions (three dots) | `thread-menu` | Thread actions |
| Start a suggested thread | `suggest:<n>:start:<i>` | Start: <title> |
| Edit prompt (picker) | `picker-edit:<id>` | Edit <name> |
| Delete prompt (picker) | `picker-delete:<id>` | Delete <name> |
| Edit prompt (Settings) | `settings-prompt-edit:<id>` | Edit <name> |
| Delete prompt (Settings) | `settings-prompt-delete:<id>` | Delete <name> |
| Open library file | `context-open:<id>` | Open <name> (tooltip "Open") |
| Reveal library file | `context-reveal:<id>` | Reveal <name> in Finder (tooltip "Reveal in Finder") |
| Remove library file | `context-remove:<id>` | Remove <name> (tooltip "Remove from library") |
| Delete schedule | `sched-delete:<id>` | Delete schedule |
| Delete diff comment | `comment:<id>:delete` | Delete comment |
| Delete todo | `todo:<id>:delete` | Delete todo <text> (tooltip "Delete todo") |
| Remove context chip (New project) | `np-repo:<i>-remove`, `np-file:<i>-remove` | Remove repository / Remove file |
| Project icon tile (Settings) | `settings-icon:<id>` | The icon's name |
| Sidebar attention / unread dot | `status` inside `project:<slug>` | Something here is waiting on you / New activity since you last looked |
| Strip field | `strip-field` | Its mode, for example "Activity: thinking" |
| Strip "+N more" | `strip-more` | The sentences that did not fit |

Not covered, and why: the close buttons of the kit's Dialog and Toast. The kit builds them and
has no option for a tooltip; they have an accessible label ("Close"). Fixing it needs a change
in the kit, which is outside this repository.

## On first launch (things only Derek can do)

- macOS will ask whether Loom may access a removable volume the first time it touches a repository or worktree on `/Volumes/Mini-External`. Allow it; Loom waits on that prompt.
- macOS will ask whether Loom may send notifications the first time one is posted. Until it is allowed, the Overview dot and in-app toasts carry the same news. Since phase 3 you can raise that prompt on your own timing: Settings > General > Send test notification, in the bundled Loom.app.
- The bundle is ad-hoc signed. If Gatekeeper objects when it is opened from Finder, right-click > Open once.

## Spikes

All twelve are answered in [SPIKES.md](../../SPIKES.md) (S1–S5 Rune, S6–S10 claude protocol, S11 notifications, S12 pi).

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

1. **Default permission mode for threads. DECIDED 2026-11-29 (Derek): keep auto as the default. REVISED 2026-12-01 (Derek): default is now `acceptEdits`, before dogfooding; `auto` is an explicit per-project opt-in. Projects already saved keep the mode they have.** It was `auto`, the plan's default. In spike S6 the CLI's own classifier, in `auto`, ran an `rm -rf` on a directory outside the working directory without asking (a scratch directory made for the test, on haiku). Loom cannot make `auto` ask. Options: keep `auto` (least friction), or default new projects to `acceptEdits` (file edits pass, commands ask in the thread). The setting is per project in Settings > General either way.
2. **pi on PATH. DECIDED 2026-11-29 (Derek): install it globally. Muse installed pi 1.7.0 globally the same day and verified it answers RPC and is signed in.** pi is not installed globally on this Mac. For the build it is installed repo-local at `.tools/pi` and the real smoke uses it through `LOOM_PI_BIN`. The app shows "pi · not installed" until pi is on PATH or `pi_bin` is set in `~/Library/Application Support/Loom/config.json`. Install it globally, or point the config at a copy you choose?
3. **Keep the in-app merge button? DECIDED 2026-11-29 (Derek): keep.** It only runs in a clean checkout on the base branch and aborts on conflict, but it does write a merge commit into your real repository when you click it. The alternative is copy-command only.
4. **Hosted inference is the reading of "local" used here. DECIDED 2026-11-29 (Derek): confirmed.** (amendment A6): everything Loom owns stays on this Mac, and prompts go to the model provider through your own signed-in `claude` / `pi`. The New project dialog and Settings say so. Confirm that is what you want.
5. **The app name, bundle id and icon. DECIDED 2026-11-29 (Derek): loves them, keep.** are "Loom", `dev.loom.app` and a generated letter-mark (`scripts/make_icon.py`). Say if you want different ones; each is one line to change.
6. **Default models. DECIDED 2026-11-29 (Derek): fine for now, and users can select. Verified: Settings > General has model pickers for the coordinator and for threads, custom model ids included.** New projects default to opus/low for the coordinator and opus/medium for threads (the Projects defaults). All real-CLI checks ran on haiku at low effort. Change the defaults in `config.json` if opus everywhere is more than you want to spend.
