# Loom: overnight build report

Built 2026-11-29 between 00:03 and about 01:35 PT on the Mac mini, from the merged plan
(`docs/design/`). Loom is a local Claude Projects on Rune: a coordinator conversation that routes
work to worker threads (your own signed-in `claude` or `pi` CLI sessions), with project
instructions and memory, a Context library, and an Overview pane.

- **App:** `/Volumes/Mini-External/Development/Builds/loom/Loom.app` (release build, ad-hoc signed, 44 MB; last rebuilt from `phase4/polish` at tag `r6`, at the end of phase 4). `open` it, or copy it to `/Applications`.
- **Repo:** `~/Developer/loom`, one commit and tag per milestone (`m0` … `m10`; phase 2 adds `p1` … `p5`, phase 3 adds `q1` … `q5`; phase 4 adds `r1` … `r6`, merged to `main` 2026-11-30).
- **Data:** `~/Library/Application Support/Loom`. Nothing has been written there yet: every test and smoke run used a throwaway home.
- **Status and decisions:** [STATUS-phases-1-4.md](STATUS-phases-1-4.md). **Unknowns answered:** [SPIKES.md](../../SPIKES.md).
- **Phase 4 (design critique fixes)** is on branch `phase4/polish` (worktree `~/Developer/Worktrees/loom/phase4-polish`): every finding of the 2026-11-30 design critique, as a ladder R1-R6. Its report is the [last part of this file](#phase-4-design-critique-fixes). Where phase 4 changed something an earlier section says (the approval card above the composer, the hint lines, the three revert buttons, the Save button, the Landing / Idle / Resolved names), the phase 4 section is the current truth.
- **Phase 3 (Tier 2)** followed on branch `phase3/tier2` (worktree `~/Developer/Worktrees/loom/phase3-tier2`): provider handoff, fan-out compare, session import, the prompt library with merge-blocking todos, project icons and the test notification. Its report starts at [What phase 3 added](#what-phase-3-added). The scorecard just below covers all four phases.
- **Phase 2 (Tier 1)** was built later the same day on branch `phase2/tier1`; its report is the [last section of this file](#phase-2-tier-1). Where phase 2 changed something this first report says, the line says so.

## What works

Each line names the checks that prove it. "REAL" checks ran against the real `claude` 2.1.326 /
`pi` 1.7.0 CLIs on haiku at low effort with `--max-budget-usd 0.25` per call, through the real hub.

- **A project conversation that routes work.** A quick question is answered in place (`M2.answer-in-place`, REAL `M2.real.R2`); new work becomes a thread with its own git worktree and branch (`M3.new-thread`, REAL `M3.real.R3`); a follow-up goes to the thread that owns the work and resumes the same native session (`M3.follow-up`, REAL `M3.real.R4`); several tasks become several threads (`M4.cap`, REAL `M4.real.R9`). The reply streams as it arrives.
- **Threads you can open and steer.** Transcript, tool pills, permission cards (Allow once / Allow for this thread / Deny), a composer that bypasses the coordinator, Stop (`M3.ui-thread`, `M3.permission`, `M3.stop`, REAL `M3.real.R6`, `M3.real.R7`). (What "steer" does mid-turn was only assumed here; phase 2 measured it and built the three send modes on it.)
- **Overview with the six groups** (Ready for review, Waiting on you, Working, Landing, Idle, Resolved), resolve / reopen, the 7-day idle sweep, the attention dot (`M4.fsm`, `M4.resolve`, `M4.needs-input`, `M9.dot`).
- **Suggested threads** with per-item start and Start all; first-run exploration that only proposes (`M4.suggestions`, `M4.ui-suggestions`, `M4.exploration`).
- **Instructions and memory.** A 16,000-character instructions editor with Save / Discard and coordinator proposals that need a click; memory with three inlets, coordinator curation of thread candidates, history and undo, forget with tombstones, injection into every new thread's brief and a `<memory_update>` for running threads, a per-project off switch, and a tidy-up call when the index outgrows its budget (`M5.*`, REAL `M5.real.R5`).
- **Context library.** Add files and folders by picker or drop, name clashes ask before replacing, thread deliverables arrive from each thread's outbox with an origin badge (`M6.library-*`, `M6.ui-context`, `M6.ui-drop-delete`).
- **Review and local merge.** Diff against the thread's pinned base including untracked files; a guarded `--no-ff` merge that refuses a dirty or wrong-branch checkout and aborts on conflict; landing is also noticed if you merge outside the app (`M6.git-unit`, `M6.merge`, `M3.ui-thread`).
- **Usage.** Per-thread and coordinator token rows, cost as per-turn deltas against a persisted checkpoint, plan meters from the CLI (`M7.usage-unit`, `M3.follow-up`).
- **Lifecycle.** Pause / resume, archive / unarchive, delete with a recovery manifest (branches always kept), Restart Claude, keep-awake while threads work, limit wait and one auto-continue, window layout and open project restored at launch (`M7.*`).
- **pi as a second provider** for threads and for the coordinator (`M8.*`, REAL `M8.real.R10`).
- **Schedules** that fire while Loom is open, once per missed window (`M9.cron`, `M9.schedule`).
- **Runs from Finder.** The bundle finds `claude` through your login shell with a minimal PATH (`M10.finder-path`), and one recorded windowed run created a project and got a real reply (`M10.windowed`, `evidence/windowed/`).

### The safety contracts (amendment A1), each with a test

| Contract | Proof |
|---|---|
| Persist first: a message is on disk before anything is dispatched for it | `M2.ui-chat`, `M4.review-sending` |
| Idempotent dispatch keyed `(message, hop, index)` | `M3.idempotency` |
| No automatic replay after an uncertain dispatch | `M4.quit-recovery`, `M4.uncertain-dispatch`, `M4.review-sending`, REAL `M4.real.R8` |
| Workers in their own process groups, reaped if the app died | `M1.engine`, `M4.quit-recovery`, REAL `M4.real.R8` |
| Run fencing: a stale process or turn cannot act on a newer one | `M7.restart-claude`, `M4.review-prep-pause` |
| Report turns cannot spawn threads, including through a `read_thread` hop | `M3.report-guard`, `M4.review-hop-guard`, `M4.exploration` |
| Hard ceiling of 2 running workers, each in its own worktree | `M4.cap`, `M4.review-slots`, REAL `M4.real.R9` |

## Scorecard

<!-- SCORECARD:BEGIN -->
Generated from `evidence/all/verify.json` (run 2026-11-30T16:17:19-0800, real-CLI checks on): **PASS 402 · FAIL 0 · BLOCKED 2 · DEFERRED 1**.

| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |
|---|---|---|---|---|---|
| F1 Create / open projects | 6 | 6 | 0 | 0 | 0 |
| F2 Conversation and routing | 10 | 10 | 0 | 0 | 0 |
| F3 Worker threads | 16 | 16 | 0 | 0 | 0 |
| F4 Overview and review | 7 | 7 | 0 | 0 | 0 |
| F5 Instructions and memory | 7 | 7 | 0 | 0 | 0 |
| F6 Context library | 4 | 4 | 0 | 0 | 0 |
| F7 Models and providers | 6 | 6 | 0 | 0 | 0 |
| F8 Usage and limits | 4 | 3 | 0 | 1 | 0 |
| F9 Project management | 10 | 10 | 0 | 0 | 0 |
| F10 Schedules and notifications | 6 | 5 | 0 | 0 | 1 |
| A1 Dispatch safety | 15 | 15 | 0 | 0 | 0 |
| A2 Usage truth | 2 | 2 | 0 | 0 | 0 |
| A3 Executable resolution | 4 | 4 | 0 | 0 | 0 |
| A4 Verification honesty / routing fallback | 2 | 2 | 0 | 0 | 0 |
| infra Build and harness | 14 | 14 | 0 | 0 | 0 |
| T1 Phase 2 · Activity strip + dither field | 17 | 17 | 0 | 0 | 0 |
| T2 Phase 2 · Usage-limit park and resume | 10 | 9 | 0 | 1 | 0 |
| T3 Phase 2 · Composer send modes | 13 | 13 | 0 | 0 | 0 |
| T4 Phase 2 · Checkpoints and revert | 10 | 10 | 0 | 0 | 0 |
| T5 Phase 2 · Diff line annotation | 7 | 7 | 0 | 0 | 0 |
| U1 Phase 3 · Same-thread provider handoff | 24 | 24 | 0 | 0 | 0 |
| U2 Phase 3 · Fan-out compare | 21 | 21 | 0 | 0 | 0 |
| U3 Phase 3 · Session import | 24 | 24 | 0 | 0 | 0 |
| U4 Phase 3 · Prompt library and merge-blocking todos | 22 | 22 | 0 | 0 | 0 |
| U5 Phase 3 · Project icons and notification path | 12 | 12 | 0 | 0 | 0 |
| V1 Phase 4 · Truth on the surface | 23 | 23 | 0 | 0 | 0 |
| V2 Phase 4 · Text integrity | 20 | 20 | 0 | 0 | 0 |
| V3 Phase 4 · Say it once | 19 | 19 | 0 | 0 | 0 |
| V4 Phase 4 · Interaction rules | 30 | 30 | 0 | 0 | 0 |
| V5 Phase 4 · Language, settings, icons, light | 17 | 17 | 0 | 0 | 0 |
| V6 Phase 4 · Space and navigation | 21 | 21 | 0 | 0 | 0 |

| Check | Feature | Result | Detail |
|---|---|---|---|
| `M0.build` Workspace builds on the private toolchain | infra | **PASS** |  |
| `M0.docs` Both plans and both critiques are in docs/design | infra | **PASS** |  |
| `M0.snap` Headless snapshot renders and the tree carries the composer | infra | **PASS** |  |
| `M0.bridge` A typed message round-trips UI -> hub thread -> bridge queue -> view | F2 | **PASS** |  |
| `M0.scenes-build` Every fixture scene builds and names its controls | infra | **PASS** |  |
| `M1.engine` Engine: JSONL framing, process groups, claude adapter on captured fixtures and through fakeagent | F3 | **PASS** |  |
| `M1.resolve` Executable resolution survives a minimal (Finder-like) PATH | A3 | **PASS** |  |
| `M1.fakeagent` fakeagent speaks the claude stream-json protocol deterministically | infra | **PASS** |  |
| `M1.loomctl` loomctl doctor / oneshot / session end to end against fakeagent | infra | **PASS** |  |
| `M1.real.R1` REAL: doctor finds claude, version >= 2.1.280, signed in; pi reported without failing | A3 | **PASS** | claude 2.1.326 at /Users/dtrain/.local/bin/claude (via path), signed in; pi found at /Users/dtrain/.local/node/bin/pi |
| `M1.real.engine` REAL: engine smoke (deltas, usage, schema, permission, interrupt, resume) through loomctl | F3 | **PASS** | smoke_engine: all checks passed |
| `M2.core-unit` Core unit tests (store, envelope, prompt, report, FSM, memory, usage, git, library, cron) | infra | **PASS** |  |
| `M2.answer-in-place` A quick question is answered in place: no thread, isolated structured coordinator turn, usage row | F2 | **PASS** |  |
| `M2.ui-chat` UI: new project -> ask -> streamed reply; conversation survives quit and relaunch | F1 | **PASS** |  |
| `M2.envelope-fallback` A failed envelope is repaired once, then the manual chooser appears with the text intact | A4 | **PASS** |  |
| `M2.is-error` is_error beats subtype=success; a fenced JSON reply still parses | A2 | **PASS** |  |
| `M2.scene.empty` Scene: empty state | F1 | **PASS** |  |
| `M2.scene.new-project` Scene: New project dialog with the hosted-inference disclosure | F1 | **PASS** |  |
| `M2.scene.conversation` Scene: conversation with thread cards | F2 | **PASS** |  |
| `M2.real.R2` REAL: 'What is 2+2?' answered in place, zero threads, usage > 0 tokens | F2 | **PASS** | answered in place ("4"), 0 threads, 6 in / 89 out tokens, cost Some(0.00161668) |
| `M3.new-thread` New work becomes a thread with its own worktree and branch; the report returns to the coordinator | F3 | **PASS** |  |
| `M3.follow-up` A follow-up reuses the thread and resumes the same native session; cost is a per-turn delta | F2 | **PASS** |  |
| `M3.thread-composer` The thread composer bypasses the coordinator | F3 | **PASS** |  |
| `M3.invalid-actions` Invalid actions (unknown repo, unknown thread, unknown type, cap above ceiling) become notes | A1 | **PASS** |  |
| `M3.idempotency` An action key already in the dispatch ledger is never executed again | A1 | **PASS** |  |
| `M3.report-guard` A thread report cannot start threads by itself (downgraded to suggestions) | A1 | **PASS** |  |
| `M3.permission` Permission prompt parks the thread; allow / deny / allow-for-thread (survives respawn) | F3 | **PASS** |  |
| `M3.stop` Stop interrupts the turn; the next message resumes the same session | F3 | **PASS** |  |
| `M3.ui-thread` UI: message -> thread card -> open thread -> allow permission -> ready for review -> direct follow-up -> review -> merge | F3 | **PASS** |  |
| `M3.real.R3` REAL: 'create hello.txt and commit' -> one thread, commit on its branch, Ready for review | F3 | **PASS** | one thread on loom/smoke/t-0001-create-hello-txt-in-demo, commit has hello.txt=hi, state Ready for review, report: "Created hello.txt containing exactly 'hi' (2 bytes, no trailing newline), stage…" |
| `M3.real.R4` REAL: follow-up routed with send_to_thread to the same native session | F2 | **PASS** | send_to_thread reused t-0001, same native session b0d495c7, turns 1 -> 2, bye.txt committed |
| `M3.real.R6` REAL: manual mode permission request -> allow -> file exists | F3 | **PASS** | Write asked through the prompt channel, thread went Waiting on you, allow -> perm.txt written |
| `M3.real.R7` REAL: interrupt within 5 s; next message resumes the same session | F3 | **PASS** | interrupted in 0.11s -> Idle; next message resumed session a4ca02d0 (reply "RESUMED") |
| `M4.fsm` Thread state machine table (six groups) | F4 | **PASS** |  |
| `M4.cap` Three tasks -> three threads; the hard ceiling of 2 queues the third until a slot frees | A1 | **PASS** |  |
| `M4.suggestions` require_go_ahead -> suggestion cards -> Start all (each item starts once) | F2 | **PASS** |  |
| `M4.ui-suggestions` UI: suggestion card starts threads and they land in their Overview group | F2 | **PASS** |  |
| `M4.crash` A worker crash mid-turn parks the thread with the error and frees its slot | A1 | **PASS** |  |
| `M4.quit-recovery` Quitting mid-turn: worker killed, thread Idle, nothing replayed, resumable | A1 | **PASS** |  |
| `M4.uncertain-dispatch` An unconfirmed dispatch is reported after a crash and never retried | A1 | **PASS** |  |
| `M4.resolve` Resolve, reopen, 7-day idle sweep, message reopens a resolved thread | F4 | **PASS** |  |
| `M4.needs-input` needs_input parks the thread with its question and notifies | F4 | **PASS** |  |
| `M4.scene.overview-groups` Scene: Overview with its groups (R5.17: grouped by display state; Merging and Done replace Landing, Idle and Resolved, Queued is its own group) | F4 | **PASS** |  |
| `M4.scene.suggestions` Scene: suggestion and proposal cards | F2 | **PASS** |  |
| `M4.scene.thread-open` Scene: thread open in the Overview pane | F3 | **PASS** |  |
| `M4.scene.permission` Scene: permission card | F3 | **PASS** |  |
| `M4.real.R8` REAL: kill mid-turn, restart -> thread Idle, orphan reaped, resume works | A1 | **PASS** | after a kill mid-turn the thread came back Idle with a "nothing was re-sent" note; the orphaned worker group was reaped, and a message resumed the same session |
| `M4.real.R9` REAL: two threads on one repository -> distinct worktrees and branches, no cross-talk | F3 | **PASS** | two threads, distinct worktrees and branches (loom/smoke/t-0001-create-a-txt / loom/smoke/t-0002-create-b-txt), each with only its own file |
| `M5.memory-unit` Memory writer: sections, index, history, undo, tombstones, safe file names | F5 | **PASS** |  |
| `M5.memory-flow` Memory: three inlets, curation, brief injection, memory_update, forget, undo, off switch | F5 | **PASS** |  |
| `M5.instructions` Instruction proposals need a click; the 16,000 limit holds in the store | F5 | **PASS** |  |
| `M5.ui-settings` UI: instructions editor (R5.18: saves on Cmd+Enter with Saved shown, no Save button; past the limit nothing is saved on Cmd+Enter or blur; Escape restores the saved text), every Settings tab, Pause | F5 | **PASS** |  |
| `M5.scene.settings-general` Scene: Settings > General | F7 | **PASS** |  |
| `M5.scene.settings-memory` Scene: Settings > Memory | F5 | **PASS** |  |
| `M5.real.R5` REAL: 'remember the release moved to Friday' -> memory file + index; next thread's brief has it | F5 | **PASS** | remembered in decisions.md with an index line; new thread t-0001's brief contains it |
| `M6.library-unit` Library: copy, skip hidden/dependency dirs, clashes, outbox escapes refused | F6 | **PASS** |  |
| `M6.library-flow` Deliverables flow from the outbox into the library; clashes are reported | F6 | **PASS** |  |
| `M6.ui-context` UI: add a file through the picker; a name clash asks before replacing | F6 | **PASS** |  |
| `M6.git-unit` Git: pinned-base worktrees, review diff incl. untracked, guarded merge, conflict abort | F3 | **PASS** |  |
| `M6.merge` Review + local merge: clean merge resolves; conflict aborts and leaves base untouched | F4 | **PASS** |  |
| `M6.scene.context` Scene: Context tab | F6 | **PASS** |  |
| `M6.scene.review` Scene: Review page with diff | F4 | **PASS** |  |
| `M7.usage-unit` Usage: cumulative cost becomes per-turn deltas against a checkpoint | A2 | **PASS** |  |
| `M7.limit` Usage limit: thread waits, then continues once at the reported reset (fake clock) | F8 | **PASS** |  |
| `M7.pause` Pause kills workers and refuses messages; resume does not replay | F9 | **PASS** |  |
| `M7.archive-delete` Archive / unarchive / delete keep branches and write a recovery manifest | F9 | **PASS** |  |
| `M7.restart-claude` Restart Claude fences out the stuck turn; a hanging turn times out, retries once, degrades | F9 | **PASS** |  |
| `M7.keep-awake` caffeinate is held only while a thread works | F9 | **PASS** |  |
| `M7.scene.settings-usage` Scene: Settings > Usage | F8 | **PASS** |  |
| `M7.scene.settings-advanced` Scene: Settings > Advanced | F9 | **PASS** |  |
| `M7.scene.paused` Scene: paused banner | F9 | **PASS** |  |
| `M7.scene.cli-missing` Scene: CLI-missing banner | A3 | **PASS** |  |
| `M7.scene.route-choice` Scene: manual routing chooser with the stuck banner | A4 | **PASS** |  |
| `M7.thread-model` A per-thread model change applies at the next process spawn, same session | F7 | **PASS** |  |
| `M4.review-slots` Review fix: a queued second turn keeps its worker slot (never three running) | A1 | **PASS** |  |
| `M4.review-prep-pause` Review fix: pausing during worktree preparation dispatches nothing; the pinned base survives | A1 | **PASS** |  |
| `M4.review-prep-quit` Review fix: quitting during setup leaves the thread queued; it starts later with its prompt | A1 | **PASS** |  |
| `M4.review-hop-guard` Review fix: only a user-rooted turn may start threads, even through a read_thread hop | A1 | **PASS** |  |
| `M4.review-sending` Review fix: a message caught mid-send is uncertain after a crash, never re-sent | A1 | **PASS** |  |
| `M4.review-expire` Review fix: a permission prompt dies with its turn; memory candidates survive a failed report turn | F3 | **PASS** |  |
| `M4.review-pause-note` Review fix: pause names the unanswered message; a base that is not a local branch is refused | A1 | **PASS** |  |
| `M7.review-limit-once` Review fix: limit auto-continue fires once, and never for a reset already in the past | F8 | **PASS** |  |
| `M4.mid-turn-messages` Messages sent while a worktree is prepared or a turn runs are delivered once, in order, and the state follows | F3 | **PASS** |  |
| `M4.exploration` First-run exploration only proposes (suggestions), and only when asked | F1 | **PASS** |  |
| `M4.read-thread` read_thread feeds a bounded digest into a second turn, at most two hops | A5 | **PASS** |  |
| `M4.coordinator-actions` Coordinator can park/resolve/stop threads and change enforced settings; cannot override running work | F2 | **PASS** |  |
| `M4.fuse` The daily thread fuse refuses start number 101 and resets the next day | A1 | **PASS** |  |
| `M4.priority` A user message goes ahead of queued thread reports | A5 | **PASS** |  |
| `M6.ui-drop-delete` UI: files dropped on the Context tab are added; Delete asks first and Cancel deletes nothing | F9 | **PASS** |  |
| `M9.perf` A frame does not get proportionally slower as conversation and transcript history grow | infra | **PASS** |  |
| `M5.memory-curation` Memory past its index budget is tidied by one model call, at most hourly, with history and undo | F5 | **PASS** |  |
| `M7.ui-prefs` Window layout and the open project are remembered across launches (state.json, written by the hub) | F9 | **PASS** |  |
| `M7.ui-reopen` UI: the window reopens on the project it was left on, with the Overview as it was | F9 | **PASS** |  |
| `M9.strip` Scripted interaction filmstrip (tap a thread card, back, close the Overview) renders from the fixture scene | infra | **PASS** |  |
| `M7.limit-real` REAL: the shape of a genuine usage-limit stop | F8 | **BLOCKED** | a real usage-limit stop cannot be provoked on purpose without exhausting Derek's plan; the detection heuristic (last rate_limit_event rejected, or the error text says a usage limit) is exercised only against the fake CLI (M7.limit). Spike S8. |
| `M7.project-icon` Per-project icon setting | F9 | **PASS** |  |
| `M9.notify-delivery` A desktop notification actually delivered from the bundle | F10 | **DEFERRED** | not observed end to end, and only Derek can finish it. In place (Q5): Settings > General has Send test notification, which posts one labelled test through rune_notify whatever the window focus and says in place when this build cannot post; the path up to the post is tested through a recording seam (Q5.ui-test-notification), real notifications stay on the per-project policy (M9.notify-policy) with parks worded as parked (Q5.park-notice), and Loom.app reports notifications available (M10.notify-bundle). The first real post raises the macOS permission prompt, which only Derek may answer: open Loom.app, press Send test notification, choose Allow, and confirm the test banner appears. rune_notify cannot read the permission state without asking, so the app does not show it. |
| `M10.import-session` Import a local CLI session into a project (the plan's stretch item; built in phase 3, proved by Q3.real.R20) | F1 | **PASS** |  |
| `M8.pi-parser` pi adapter: RPC record mapping, argv, usage summed per turn, cumulative cost seeded across resume | F7 | **PASS** |  |
| `M8.pi-engine` pi adapter end to end against fake pi: session, abort, crash, resume, one-shot fenced envelope | F7 | **PASS** |  |
| `M8.pi-hub` pi threads and a pi coordinator through the same hub; per-task provider override | F7 | **PASS** |  |
| `M8.real.R10` REAL: a pi thread streams text, records usage, and resumes its session | F7 | **PASS** | pi 1.7.0 thread streamed PONG, usage 4 in / 301 out tokens (cost Some(0.001349025)), follow-up resumed the session and recalled BANANA |
| `M9.cron` Cron parser and next-fire computation | F10 | **PASS** |  |
| `M9.schedule` A schedule fires once under the fake clock, routes like a request, and is skipped while paused | F10 | **PASS** |  |
| `M9.scene.scheduled` Scene: Scheduled tab | F10 | **PASS** |  |
| `M9.notify-policy` Notification policy per project setting (default / every turn / off) | F10 | **PASS** |  |
| `M9.dot` UI: the attention dot shows when a thread needs you and the Overview is closed | F4 | **PASS** |  |
| `M9.a11y` UI: every control on the live main screen has an accessible name | infra | **PASS** |  |
| `M10.bundle` Loom.app exists on the external drive, is signed (ad hoc) and carries its icon and loomctl | infra | **PASS** |  |
| `M10.finder-path` From the bundle, with a Finder-like environment (PATH=/usr/bin:/bin:/usr/sbin:/sbin), claude is still found and usable | A3 | **PASS** |  |
| `M10.notify-bundle` Launched from the bundle, desktop notifications are available | F10 | **PASS** |  |
| `M10.release-headless` The release binary in the bundle renders a scene headlessly (tooling feature) | infra | **PASS** |  |
| `M10.windowed` Recorded windowed run: Loom.app launched by LaunchServices, project created and a real reply received (evidence/windowed; not re-run here) | F1 | **PASS** |  |
| `M10.report` REPORT.md exists and its scorecard matches this run's verify.json | infra | **PASS** |  |
| `M9.visual` Agent-reviewed visual rubric over every scene (clipping, overlap, contrast, empty states, alignment) >= 90% | infra | **PASS** |  |
| `P1.activity-phrases` Tool events become specific plain-language phrases (running cargo test, editing src/main.rs) | T1 | **PASS** |  |
| `P1.activity-stream` Hub: the activity stream names each real tool event, a permission wait, and empties when the turn ends; coordinator outcomes are sentences | T1 | **PASS** |  |
| `P1.strip-model` Strip: one truth per subject (All quiet, coordinator, per-thread chip with action + elapsed, queued, waiting pinned + counted, stall named, park countdown, finished) | T1 | **PASS** |  |
| `P1.dither-field` Dither field: real Bayer matrix; quiet still, thinking wave, tool density, waiting freeze, park refill, finished band; density continuous and retargetable mid-flight | T1 | **PASS** |  |
| `P1.ui-strip` UI: the strip follows a real run (quiet -> thinking -> outcome -> waiting with Dock count -> tool with elapsed -> finished -> quiet); a worker's approval is mirrored above the coordinator composer and answered in the thread (re-pointed by R1) | T1 | **PASS** |  |
| `P1.ui-launch` UI: the launch letter-mark is gone within 300 ms and a key or press skips it | T1 | **PASS** |  |
| `P1.ui-first-project` UI: the first project's name materialises through a dither veil once (not for a second project, not after relaunch); the empty state carries the still halftone illustration | T1 | **PASS** |  |
| `P1.no-text-glyph-visuals` Hard rule: no ASCII or text glyphs as visuals (no spinner/loader component, no glyph-art characters) anywhere in the app's sources | T1 | **PASS** |  |
| `P1.motion-tokens` Motion tokens: the two cubic-bezier curves, durations in range, press 0.97, entrance 0.95, exits 20% faster, non-uniform 30-80 ms stagger | T1 | **PASS** |  |
| `P1.scene.strip-quiet` Scene: strip, quiet | T1 | **PASS** |  |
| `P1.scene.strip-thinking` Scene: strip, coordinator thinking | T1 | **PASS** |  |
| `P1.scene.strip-tool` Scene: strip, tool running + queued | T1 | **PASS** |  |
| `P1.scene.strip-waiting` Scene: strip, waiting on you, with the mirror line above the composer (re-pointed by R1) | T1 | **PASS** |  |
| `P1.scene.strip-parked` Scene: strip, parked on a limit | T1 | **PASS** |  |
| `P1.scene.strip-finished` Scene: strip, finished | T1 | **PASS** |  |
| `P1.windowed` Windowed screenshots of the strip in each state (quiet, thinking, tool, waiting, parked, finished) are in evidence/phase2/windowed (recorded; not re-run here) | T1 | **PASS** |  |
| `P2.engine-windows` Engine: each limit window's own reset time is parsed from the real captures (five-hour and seven-day) | T2 | **PASS** |  |
| `P2.park-resume` A usage-limit stop parks the thread; the park survives a restart; it resumes once at reset + grace, says so in the thread and to the strip, and the user's message reaches the CLI exactly once | T2 | **PASS** |  |
| `P2.manual-only` No reset time (or auto-resume off): parked for manual resume only, said in those words; no wait resumes it; Resume does | T2 | **PASS** |  |
| `P2.pi-limit` pi parity: a pi limit stop parks for manual resume (pi reports no reset time) and no pi meters are invented | T2 | **PASS** |  |
| `P2.meters` Plan-limit meters are kept per window for the account, announced on change, and survive a restart (limits.json) | T2 | **PASS** |  |
| `P2.ui-park` UI: a park is a strip countdown (not 'waiting on you'), the thread says when it resumes, the Overview shows 5h and 7d bars with reset countdowns, and the resume is named on the strip and in the thread | T2 | **PASS** |  |
| `P2.ui-manual` UI: a limit with no reset time is counted as waiting on you, the thread says 'manual resume only', it does not resume by itself, and Resume now resumes it | T2 | **PASS** |  |
| `P2.scene.thread-parked` Scene: a parked thread with its park line and Resume now | T2 | **PASS** |  |
| `P2.real.R12` REAL: a real claude turn reports both windows with their own reset times; the limits strip's data is live and persisted | T2 | **PASS** | claude reported 5h 5% (resets in 271 min) and 7d 57% (resets in 2.8 d), status allowed; persisted to limits.json |
| `P2.limit-real` REAL: a genuine usage-limit stop parks and resumes a thread | T2 | **BLOCKED** | a real usage-limit stop cannot be provoked on purpose without exhausting Derek's plan (the brief forbids it). Park, restart-survival, reset + grace resume, manual-only and the no-re-send rule are proved against the fake CLI (P2.park-resume, P2.manual-only, P2.ui-park, P2.ui-manual); what a real stop looks like on the wire is still the S8 heuristic (M7.limit-real). |
| `P3.engine-replay` Engine: the CLI's replay of a user message tells a mid-turn steer from the start of a turn (a live capture of a real steer, and its shapes) | T3 | **PASS** |  |
| `P3.steer` Enter while a turn runs steers it: the message is folded into the running turn (one turn, marked steered, no slot held for a turn that never comes); with no tool step left it runs as its own turn and does not claim otherwise | T3 | **PASS** |  |
| `P3.queue` Option+Enter queues: held by Loom (nothing written to the worker), counted for the strip, removable, sent one per completed turn in order | T3 | **PASS** |  |
| `P3.interrupt` Cmd+Enter interrupts the running turn, then sends: same session, the message delivered once after the stop | T3 | **PASS** |  |
| `P3.queue-held` Queued messages are not sent by a stop or at launch: they stay queued across a restart and can be sent by hand | T3 | **PASS** |  |
| `P3.coordinator` Coordinator composer: its one-shot turn cannot be steered, so Enter and Option+Enter queue while it is busy (listed, removable, in order); Cmd+Enter stops the turn and sends | T3 | **PASS** |  |
| `P3.pi` pi parity: Enter uses pi's own steering channel mid-run; Option+Enter is held by Loom and sent as a plain prompt after the run | T3 | **PASS** |  |
| `P3.hints` The modifier picks the mode, and the send control says what Enter does right now (R4.12: its label Send / Steer / Queue, queue-because-it-cannot-steer named in its tooltip with the other modes); every state's label is the mode Enter sends | T3 | **PASS** |  |
| `P3.ui-thread` UI: thread composer: Enter steers (transcript says steered), Option+Enter lists queued messages with remove controls and the strip says queued, Cmd+Enter interrupts and sends; the send control's label and tooltip follow the thread's state (R4.12, was the hint line); each message reaches the CLI once | T3 | **PASS** |  |
| `P3.ui-coordinator` UI: coordinator composer: the send control says Queue while busy and its tooltip why (R4.12, was the hint line), Stop beside it, queued messages are listed and removable, Cmd+Enter stops the turn and sends | T3 | **PASS** |  |
| `P3.scene.composer-queue` Scene: both composers with queued messages and their state-aware send controls (R4.12: the hint lines are gone) | T3 | **PASS** |  |
| `P3.real.R13` REAL: a message sent while a real claude turn runs is taken into that turn (acknowledged mid-turn, one turn) and shapes the reply | T3 | **PASS** | a message sent mid-turn was acknowledged by the CLI inside the running turn (1 turn, marked steered) and shaped the reply: "DONE  The 90-second sleep ran in the foreground and exited …" |
| `P3.real.R14` REAL: a real pi run accepts a mid-run steer on its steering channel (one settled run, reply shows it) | T3 | **PASS** | pi 1.7.0 accepted a mid-run steer on its RPC steering channel: one settled run, and the reply shows it |
| `P4.git` Checkpoint plumbing: a snapshot holds tracked, staged and untracked files through a temporary index and moves nothing; restore writes files back, removes new ones, leaves HEAD alone and is undoable; an outside change is detected; a plain folder gets a private repository | T4 | **PASS** |  |
| `P4.every-turn` Every ended turn writes a checkpoint: full worktree state incl. untracked files in refs/loom/checkpoints/<project>/<thread>/<turn>, with summary, files-changed count, transcript position and session alongside; hidden from branches and the worktree | T4 | **PASS** |  |
| `P4.revert` Revert files only / chat only / both; each revert is checkpointed first and undone from that row; a chat revert starts a fresh provider session briefed with the conversation so far, and undoing it resumes the original session; nothing outside the worktree and transcript is touched | T4 | **PASS** |  |
| `P4.conflict` A files revert stops with a plain explanation when the worktree changed outside the thread (no force, no checkpoint written, chat revert still available) and nothing is reverted under a running turn; a stopped turn is checkpointed too | T4 | **PASS** |  |
| `P4.no-worktree` A thread that works in the shared repository says in place that its files are not checkpointed; a files revert is refused with that reason | T4 | **PASS** |  |
| `P4.merge-prune` Checkpoints are excluded from the in-app merge (no checkpoint commit on the base branch), kept across the merge and a pause, and pruned when the project is deleted; a research thread keeps its own in a private repository | T4 | **PASS** |  |
| `P4.ui-checkpoints` UI: the checkpoint list shows each turn (time, summary, files changed) with its revert actions (R4.13: one Revert control opening files / chat / both, none on Start); revert files and undo from the list; a conflict is explained in place (one sentence, the hub's explanation behind Details) and forces nothing; chat revert rewinds the conversation | T4 | **PASS** |  |
| `P4.scene.thread-checkpoints` Scene: checkpoint list with a stopped revert's explanation | T4 | **PASS** |  |
| `P4.windowed` Windowed screenshot of the checkpoint list is in evidence/phase2/windowed (recorded; not re-run here) | T4 | **PASS** |  |
| `P4.real.R15` REAL: a real claude thread is checkpointed (hidden refs, untracked file in the snapshot); files revert and undo; a chat revert continues on a fresh real session | T4 | **PASS** | 2 hidden refs; the turn's snapshot held an untracked file; files reverted to the start and back; chat reverted to the start ran on a fresh session, which answered "NO NO" when asked whether it had created a file |
| `P5.batch` Comments: file:line references (ranges, removed lines), the count sentence, and the batch message (numbered, open + unsent only, phrased as review feedback) | T5 | **PASS** |  |
| `P5.comments` Diff comments are saved per thread, resolved by hand, and Send comments posts one batched message into the owning thread; sent comments stay (open until checked off), nothing is sent twice, and they survive a restart | T5 | **PASS** |  |
| `P5.pi` pi parity: the same batch reaches a pi thread (diff-level, not stream-level) | T5 | **PASS** |  |
| `P5.ui-comments` UI: the + on any diff line opens a composer under it; the comment shows inline under its line; counts read '2 open comments'; Resolve is manual; Send comments posts one batch and the sent comment stays in the diff, also after a refresh; Escape cancels a draft | T5 | **PASS** |  |
| `P5.scene.review-comments` Scene: Review with open, resolved and sent comments, one on a line no longer in the diff, and a comment being written | T5 | **PASS** |  |
| `P5.windowed` Windowed screenshot of diff comments is in evidence/phase2/windowed (recorded; not re-run here) | T5 | **PASS** |  |
| `P5.real.R16` REAL: a comment on a diff line, sent to a real claude thread as one batch, is addressed in its worktree; the comment stays, marked sent | T5 | **PASS** | one batched message ("1. greeting.txt:1 …") reached the thread; it changed the line from "hello" to "goodbye"; the comment is marked sent and stays open until checked off |
| `P1.real.R11` REAL: a real claude Bash call is named in the activity stream and the list empties when the turn ends | T1 | **PASS** | a real Bash call was named "running python3 -c 'import time; time.sleep(90)'" with its turn start; the list emptied when the turn ended |
| `Q1.both-ways` A claude thread continues on pi and a pi thread continues on claude, in place: same id, worktree, branch and checkpoints, a new provider session recorded as a segment, the trail claude then pi | U1 | **PASS** |  |
| `Q1.packet` What the new provider is actually sent: the packet with the project instructions, the four summary parts and the last 10 turns verbatim (not the 11th-oldest), on its first message; a handoff alone spends nothing | U1 | **PASS** |  |
| `Q1.summary-oneshot` The summary is written by exactly one stripped one-shot on the receiving provider (no tools, no session; schema output on claude), never by a conversational session | U1 | **PASS** |  |
| `Q1.fallback` A summary call that fails or answers with no usable summary does not stop the handoff: the packet is assembled from the thread record and says so, in the packet and in the event | U1 | **PASS** |  |
| `Q1.parked` A parked thread's handoff clears the park and runs the pending turn on the new provider in one app-written message, with zero further writes to the parked provider's session (counted) | U1 | **PASS** |  |
| `Q1.refusals` A handoff is refused in words while a turn runs, while one is being prepared, and onto the provider it is already on; messages written during preparation go to the new provider | U1 | **PASS** |  |
| `Q1.quit` A handoff cut off by a quit (or a crash) leaves the thread on its old provider, says so, and never sends what was written meanwhile | U1 | **PASS** |  |
| `Q1.git-level` Checkpoints, the diff and diff comments work across a handoff: a pre-handoff checkpoint reverts files after it, and comments reach the new provider | U1 | **PASS** |  |
| `Q1.chat-revert` A chat revert across a handoff goes back to the earlier provider's session when it is that point in time, otherwise a fresh session on the current provider; no packet either way | U1 | **PASS** |  |
| `Q1.usage` Usage rows are attributed to the right provider (the summary call to the receiving one) and the cost checkpoint restarts with the new session | U1 | **PASS** |  |
| `Q1.suggest` The coordinator's suggest_handoff only produces a card (dismissable; accepting it is the ordinary handoff), and its thread table shows each thread's provider | U1 | **PASS** |  |
| `Q1.ui-menu` UI: Continue on pi from the thread menu; the event card with its Show packet disclosure; the strip says 'Fix tests handed off from claude to pi'; the header shows 'claude, then pi' | U1 | **PASS** |  |
| `Q1.ui-parked` UI: a parked thread offers Continue on pi beside Resume now, and pressing it runs the pending turn on pi | U1 | **PASS** |  |
| `Q1.ui-unavailable` UI: with pi missing the control is disabled and the reason is written beside it (and in the menu) | U1 | **PASS** |  |
| `Q1.ui-suggestion` UI: the coordinator's suggestion card with Continue and Dismiss | U1 | **PASS** |  |
| `Q1.packet-unit` Packet assembly: last 10 turns verbatim, messages never sent left out, long messages cut with a pointer, summary parsed from schema / fence / bare object, models and efforts translated | U1 | **PASS** |  |
| `Q1.scene.handoff-packet` Scene: a thread handed off from claude to pi with its packet open and the trail in the header | U1 | **PASS** |  |
| `Q1.scene.handoff-preparing` Scene: a handoff being prepared (dither field and words) | U1 | **PASS** |  |
| `Q1.scene.parked-handoff` Scene: a parked thread offering Continue on pi beside Resume now | U1 | **PASS** |  |
| `Q1.scene.handoff-unavailable` Scene: the handoff control disabled with its reason when pi is missing | U1 | **PASS** |  |
| `Q1.scene.handoff-suggestion` Scene: the coordinator's handoff suggestion card | U1 | **PASS** |  |
| `Q1.real.R17` REAL: a real claude thread told a code word continues on real pi, which answers the code word from the packet alone | U1 | **PASS** | a thread told ORCHID-84032 on claude was handed off to pi (a summary written by the receiving provider's one-shot); the fresh pi session answered "ORCHID-84032 Answered the code-word question without using …"; usage rows by provider: claude 1, pi 2 |
| `Q1.real.R18` REAL: a real pi thread told a code word continues on real claude, which answers the code word from the packet alone | U1 | **PASS** | a thread told ORCHID-84040 on pi was handed off to claude (a summary written by the receiving provider's one-shot); the fresh claude session answered "ORCHID-84040 ORCHID-84040"; usage rows by provider: pi 1, claude 2 |
| `Q1.windowed` Windowed screenshot of the handoff event with its packet open is in evidence/phase3/windowed (recorded; not re-run here) | U1 | **PASS** |  |
| `Q2.fan-out` A fan-out of 3 starts three code threads with distinct outcomes (different files, different summaries, one with uncommitted and untracked work), each in its own worktree, one card in the conversation, nothing written to the main checkout | U2 | **PASS** |  |
| `Q2.pinned-base` Every attempt forks from the one commit pinned when the group is created, even when the base branch moves before the last attempt is prepared | U2 | **PASS** |  |
| `Q2.ceiling` Ceiling, counted at every step: members of an active group may run while fewer than 4 run; a non-member queued during the fan-out waits until fewer than 2 run; after the group ends the ceiling is 2 again for its former members too | U2 | **PASS** |  |
| `Q2.ceiling-two-projects` Two projects' active fan-outs share one ceiling of 4: exceptions never stack past 4 | U2 | **PASS** |  |
| `Q2.ceiling-unit` The ceiling rule as a pure function: 2 for everyone, 4 only for members of an active group, never more | U2 | **PASS** |  |
| `Q2.compare` Compare data per candidate (diff stat, files, final summary, elapsed time in turns, cost from its usage rows, state) matches what each candidate actually did | U2 | **PASS** |  |
| `Q2.refusals` A fan-out is refused in words for a count outside 2..4, a project without a repository, a repository with worktrees off, and while another group is active in the project | U2 | **PASS** |  |
| `Q2.pick` Picking a winner merges exactly that candidate through the guarded merge (Hub::merge), and only then archives the others | U2 | **PASS** |  |
| `Q2.archive-lossless` Archived candidates keep branch, transcript, checkpoints (an archive checkpoint with its own ref) and comments, lose their worktree, refuse messages and merges in words, and reopen as normal threads with exactly their files, uncommitted and untracked included | U2 | **PASS** |  |
| `Q2.blocked` A pick the guarded merge refuses (uncommitted winner), blocks (dirty main checkout) or that conflicts archives nothing, leaves the group active and says why | U2 | **PASS** |  |
| `Q2.recovery` A quit mid fan-out leaves the group whole and active (the exception still holds); a quit between merge and archive, or mid-archive, is finished at the next launch; a reopened loser is never archived again | U2 | **PASS** |  |
| `Q2.suggest` The coordinator's suggest_fanout only produces a card (count brought into 2..4, unknown repository refused); starting it is the ordinary FanOut and marks the card | U2 | **PASS** |  |
| `Q2.ui-flow` UI: the Fan out dialog (prompt, 3 preselected, ceiling line, dirty-checkout line), the group in the Overview, the compare cards and their contents, a candidate's full diff with a comment on a line and Back to the comparison, picking a winner, an archived candidate and its Reopen | U2 | **PASS** |  |
| `Q2.ui-suggestion` UI: the coordinator's fan-out suggestion card with Fan out and Dismiss | U2 | **PASS** |  |
| `Q2.scene.compare` Scene: the compare view with three attempts in different states (finished, working, finished with uncommitted work) | U2 | **PASS** |  |
| `Q2.scene.fanout-dialog` Scene: the Fan out dialog with the ceiling and dirty-checkout lines | U2 | **PASS** |  |
| `Q2.scene.compare-picked` Scene: a picked group: the winner merged, two attempts archived with Reopen | U2 | **PASS** |  |
| `Q2.scene.fanout-overview` Scene: the fan-out in the Overview and its card in the conversation | U2 | **PASS** |  |
| `Q2.scene.fanout-suggestion` Scene: the coordinator's fan-out suggestion card | U2 | **PASS** |  |
| `Q2.real.R19` REAL: a real fan-out of 2 on a trivial task: both from one pinned commit, both compared, one picked and merged, the other archived and reopened with its files | U2 | **PASS** | 2 attempts from 89fd353: t-0001 ReadyForReview +1 commit(s), t-0002 ReadyForReview +1 commit(s); compared [t-0001: +1 -0 ["greeting.txt"] 7s $0.01; t-0002: +1 -0 ["greeting.txt"] 5s $0.01]; picked t-0001, merged into main; t-0002 archived (worktree removed, branch loom/smoke/t-0002-greeting-2-of-2 k |
| `Q2.windowed` Windowed screenshot of the fan-out compare view is in evidence/phase3/windowed (recorded; not re-run here) | U2 | **PASS** |  |
| `Q3.engine-list` Both CLI stores are listed from fixture directories in their real formats: newest first, first-prompt preview, last active, cwd; other folders and look-alike siblings left out; a subfolder and a linked worktree included; bookkeeping-only, empty, torn and sidechain records tolerated | U3 | **PASS** |  |
| `Q3.engine-parse` A stored claude or pi session parses into Loom's item kinds (user, assistant, tool with its result), with the cumulative cost a resume continues from | U3 | **PASS** |  |
| `Q3.engine-unit` Store folder names match the real CLIs', ISO times parse, containment is by path component, CLI noise is not a prompt | U3 | **PASS** |  |
| `Q3.fake-store` The fake CLI writes claude- and pi-format records when a store is named (never the real ones) and resumes a record it never ran | U3 | **PASS** |  |
| `Q3.list` The project's import list: this project's repositories only (folder, subfolder, linked worktree), newest first, with place, 'differs from the project folder', provider and kind; sessions Loom already holds (its own threads', imported ones) are left out | U3 | **PASS** |  |
| `Q3.bind` Importing binds a thread to the native id (resume on first spawn, the session's own folder, origin import) and sends nothing; the transcript renders from the record | U3 | **PASS** |  |
| `Q3.true-resume` The next message resumes that same session (--resume <id>, no --name, the session's third message): the record for that id grows with Loom's message and no new session file appears | U3 | **PASS** |  |
| `Q3.usage-baseline` The first usage row after an import is the new turn's cost only; the session's earlier spend is the baseline, never booked (claude and pi) | U3 | **PASS** |  |
| `Q3.checkpoints` Checkpoints start at the import (chat only; no file snapshot in a folder Loom did not create, said in place), then each Loom-run turn | U3 | **PASS** |  |
| `Q3.worktree` A session in a linked worktree runs there, is reviewable against the base from the merge base, gets no Loom refs, and survives a project delete with 'remove worktrees' | U3 | **PASS** |  |
| `Q3.pi-resume` pi sessions import as resumable: the thread continues the record by file (--session <file>), which grows; no new file | U3 | **PASS** |  |
| `Q3.read-only` A session whose folder is gone imports read-only: sends and handoffs are refused in words; Continue as new thread starts a fresh ordinary thread whose first message carries a Q1 packet from the imported transcript | U3 | **PASS** |  |
| `Q3.restart` An import survives a relaunch (nothing sent) and resumes the same session afterwards | U3 | **PASS** |  |
| `Q3.handoff-after` An imported thread can be handed off (Q1): the imported session becomes the first segment, the new provider gets its own session and the packet | U3 | **PASS** |  |
| `Q3.refusals` A file outside the provider's store, or a session outside the project's repositories, is not imported, in words | U3 | **PASS** |  |
| `Q3.ui-list` UI: Import session from the Overview; rows newest first with preview, last active, directory, 'differs from the project folder', provider and the kind in words; one sentence per row to VoiceOver | U3 | **PASS** |  |
| `Q3.ui-import` UI: importing opens the thread with its imported transcript and where it works; a turn from its composer resumes the session | U3 | **PASS** |  |
| `Q3.ui-read-only` UI: a read-only import says why, its composer is disabled, and Continue as new thread starts the new thread | U3 | **PASS** |  |
| `Q3.scene.import-list` Scene: the import list with claude and pi, same and different folders, resumable and read-only | U3 | **PASS** |  |
| `Q3.scene.import-thread` Scene: an imported thread with its imported transcript and Loom's first turn | U3 | **PASS** |  |
| `Q3.scene.import-readonly` Scene: a read-only import with Continue as new thread | U3 | **PASS** |  |
| `Q3.real.R20` REAL: a real claude session made in a scratch repository is imported; a turn from Loom recalls its code word; the CLI's record for that id grew with Loom's message; no other session file appeared | U3 | **PASS** | a real claude session 7df5f6f6-9e28-4280-b85d-5c1d4da96a08 told MAGNOLIA-84142 in /Volumes/Mini-External/Development/Builds/loom/scratch/smoke-real/r20/demo was imported as t-0001 (native id = the session's); a Loom turn resumed it and answered "MAGNOLIA-84142 MAGNOLIA-84142"; the record grew 25 ->  |
| `Q3.real.R21` REAL: the same for a real pi session (pi resumes by file) | U3 | **PASS** | a real pi session 01a22ef5-2bdd-72cb-b2a4-8772c5716535 told MAGNOLIA-84149 in /Volumes/Mini-External/Development/Builds/loom/scratch/smoke-real/r21/demo was imported as t-0001 (native id = the session's); a Loom turn resumed it and answered "MAGNOLIA-84149 MAGNOLIA-84149"; the record grew 6 -> 9 lin |
| `Q3.windowed` Windowed screenshot of the import list is in evidence/phase3/windowed (recorded; not re-run here) | U3 | **PASS** |  |
| `Q4.fuzzy` Fuzzy matcher: every query word is an ordered subsequence of the name, description or body (ignoring case, not too spread out); contiguous, word-start and name matches rank first, project prompts win ties | U4 | **PASS** |  |
| `Q4.todo-logic` Todos: only unchecked blocking todos refuse, the refusal names each one; a comment's todo keeps its file:line reference (ranges, removed lines); one-line bounded text; count sentence | U4 | **PASS** |  |
| `Q4.prompts` Hub: prompts are saved, edited and deleted, globally (LOOM_HOME/prompts.json) and per project, ids never reused, and they survive a restart; nothing reaches the CLI | U4 | **PASS** |  |
| `Q4.todos` Hub: todos are added, checked, flagged, edited and deleted (projects/<slug>/todos.json) and survive a restart | U4 | **PASS** |  |
| `Q4.merge-guard` Hub: a merge with an unchecked blocking todo is refused in the hub's merge path, the refusal names the blocker, the base branch is untouched; after the check-off the same merge goes through | U4 | **PASS** |  |
| `Q4.non-blocking` Hub: an unchecked todo that does not block (and a checked blocking one) refuses nothing | U4 | **PASS** |  |
| `Q4.comment-todo` Hub: Make todo on a diff comment turns it into a todo that keeps its file:line reference (single line, range, removed line, removed range) and survives a restart | U4 | **PASS** |  |
| `Q4.suggest` Hub: the coordinator's suggest_todos only shows a card; todos exist only for the items accepted (one, then the rest); a dismissed card adds nothing | U4 | **PASS** |  |
| `Q4.ui-picker` UI: the picker opens by button (popover entrance) and by Cmd+P (instant) from both composers; fuzzy filtering, Up/Down and Enter; the chosen prompt lands in the composer it was opened from and the fake CLI receives nothing | U4 | **PASS** |  |
| `Q4.ui-manage` UI: prompts are added, edited (including a move to every project) and deleted in the picker and in Settings > Prompts | U4 | **PASS** |  |
| `Q4.ui-guard` UI: the todo list lives in the Context tab; Review refuses the merge naming the blocker, with its checkbox; checking it there enables the same Merge button, which merges | U4 | **PASS** |  |
| `Q4.ui-make-todo` UI: Make todo on a comment card moves it to the todo list with its file:line reference, shown in the Context tab | U4 | **PASS** |  |
| `Q4.ui-suggest` UI: the suggested-todos card; Accept adds that one todo, Dismiss adds nothing more | U4 | **PASS** |  |
| `Q4.no-text-glyph-visuals` Hard rule holds with the new picker, todo list and cards: no text glyphs as visuals | U4 | **PASS** |  |
| `Q4.scene.prompt-picker` Scene: the prompt picker over the coordinator composer with a filter typed | U4 | **PASS** |  |
| `Q4.scene.prompt-picker-thread` Scene: the prompt picker over a thread's composer | U4 | **PASS** |  |
| `Q4.scene.review-blocked` Scene: Review with the merge refused by two blocking todos, named, with their checkboxes | U4 | **PASS** |  |
| `Q4.scene.context-todos` Scene: the Context tab with the todo list (a todo from a comment shows its reference) | U4 | **PASS** |  |
| `Q4.scene.settings-prompts` Scene: Settings > Prompts with both libraries and a prompt being edited | U4 | **PASS** |  |
| `Q4.scene.todo-suggestions` Scene: the coordinator's suggested-todos card, one accepted | U4 | **PASS** |  |
| `Q4.pick-guard` Integration with fan-out: an unchecked blocking todo refuses Pick as winner too (it is a merge), the compare card says so beforehand, the refusal names the todo, nothing is archived, and the same pick goes through after the check-off | U4 | **PASS** |  |
| `Q4.windowed` Windowed screenshots of the prompt picker and of a merge refused by a blocking todo are in evidence/phase3/windowed (recorded; not re-run here) | U4 | **PASS** |  |
| `Q5.icon-set` Icon set: ten built-in icons (letter-mark in six colors, four dither tiles), unique ids with spoken names; an empty or unknown id resolves to the default letter-mark; the hub stores only known ids; the letter is the name's first letter or digit (accents folded, other scripts draw Loom's woven mark) | U5 | **PASS** |  |
| `Q5.icon-drawing` Icons are drawn, not typed: every letter and digit has a distinct 5x7 dot matrix, every id has a look, the four dither tiles differ in structure and density at sidebar size (R5.19: was distinct Bayer patterns), the letter-marks keep their hues | U5 | **PASS** |  |
| `Q5.icon-hub` Hub: UpdateProject stores a chosen icon in project.json, refuses an unknown id (falls back to the default), leaves it alone on other edits, and the restarted hub reports it; nothing reaches the CLI | U5 | **PASS** |  |
| `Q5.ui-icons` UI: a new project shows the default letter-mark in its sidebar row and the Overview; the Settings picker offers every icon as a named radio; choosing a teal letter-mark, then a dither tile, shows in the sidebar and the Overview without changing the row height, and survives a relaunch | U5 | **PASS** |  |
| `Q5.ui-test-notification` UI: Send test notification posts one labelled test through the poster seam even with Loom in front; unbundled (the real path in this test binary) and unavailable it says so in words and posts nothing; a real park posts only when Loom is not in front, an ordinary turn does not | U5 | **PASS** |  |
| `Q5.park-notice` Hub: a thread parked on a usage limit notifies as thread_parked saying 'Parked on a usage limit' with when Loom resumes it, or that it is manual-resume only (no reset reported; auto-resume off), never as needs-input | U5 | **PASS** |  |
| `Q5.notify-policy` The per-project notification policy test still passes unchanged (default / every turn / off) | U5 | **PASS** |  |
| `Q5.no-text-glyph-visuals` Hard rule holds with the icons and the picker: no text glyphs as visuals (the letter-mark is a dot matrix drawn as geometry) | U5 | **PASS** |  |
| `Q5.scene.settings-icon` Scene: the icon picker in Settings > General with every built-in icon and one chosen | U5 | **PASS** |  |
| `Q5.scene.sidebar-icons` Scene: the sidebar with projects carrying different icons (the default included) beside the selected, working, waiting and unread row states | U5 | **PASS** |  |
| `Q5.scene.settings-notify` Scene: Settings with the Send test notification button and what it says when notifications are unavailable | U5 | **PASS** |  |
| `Q5.windowed` Windowed screenshot of the project icon picker is in evidence/phase3/windowed (recorded; not re-run here) | U5 | **PASS** |  |
| `R1.perm-one-card` One live permission card: with the thread open, perm:req-1:allow once, no cperm: key, the mirror line in the conversation, Allow once on screen once | V1 | **PASS** |  |
| `R1.perm-two-requests` Two open requests, one thread open: two mirror lines, one live card (the open thread's), no decision buttons for the other thread anywhere | V1 | **PASS** |  |
| `R1.perm-live-look` The live card differs in kind: the raised surface with its shadow and a solid warning rule on its leading edge; the mirror line is lighter (no fill, no shadow) | V1 | **PASS** |  |
| `R1.perm-mirror-tracks` UI: the mirror and the live card are one request: the mirror opens the thread, answering there closes both in the same update, a second request brings both back with its own id (fake CLI) | V1 | **PASS** |  |
| `R1.pick-refusal-unit` One refusal prediction (Option<reason>): still working, merging, the hub's block, uncommitted changes, blocking todos (counted, plural), the checkout blocker; a stale mid-turn block yields to the live state | V1 | **PASS** |  |
| `R1.diff-summary-unit` The card's one-line diff summary: count, then the file with the most lines changed and its +a -b; the count alone without per-file numbers | V1 | **PASS** |  |
| `R1.compare-honest` Compare, 3 attempts: the uncommitted and the working attempt have Pick disabled with the cause directly above it; the clean one is enabled with no reason line; a diff summary per card | V1 | **PASS** |  |
| `R1.compare-shape` Compare cards size to their content: no card taller than 1.4x the extent of its children (tree assertion) | V1 | **PASS** |  |
| `R1.compare-todos` Blocking todos refuse every pick and say so at the button ('2 blocking todos unchecked') | V1 | **PASS** |  |
| `R1.pick-follows-prediction` UI: an enabled Pick is only ever shown when the prediction is None, and the reason line exactly when it is not, as the candidate, the live state and the todos change | V1 | **PASS** |  |
| `R1.compare-sizes` UI: compare cards measured headless: height at most 1.4x their content, and each carries its diff summary | V1 | **PASS** |  |
| `R1.strip-fit-unit` The strip's pure priority fit: order (waiting, parked, stall, working, coordinator, queued), the waiting segment never drops, the summary counts what dropped, the exact-fit edge, a lone segment squeezed | V1 | **PASS** |  |
| `R1.strip-1280` Crowded strip at 1280: every segment and the summary lie inside strip-line; waiting on you is shown | V1 | **PASS** |  |
| `R1.strip-900` Crowded strip at 900x600: '+N more' present, every shown segment inside strip-line, waiting on you kept | V1 | **PASS** |  |
| `R1.strip-no-cut` UI: in the fitted strip no text is cut (text_cut) or reaches under the right-edge fade, at 1280 and 900; every segment is shown or counted | V1 | **PASS** |  |
| `R1.strip-field-blocks` At strip size the field draws coarse density blocks (a quarter of the cells, each at least two pitches): density reads, waiting is an even tone, same lit fraction as the dot field | V1 | **PASS** |  |
| `R1.no-text-glyph-visuals` Hard rule holds with the mirror line, the reason line and the strip summary | V1 | **PASS** |  |
| `R1.scene.permission-two` Scene: two open requests, one live card and two mirror lines | V1 | **PASS** |  |
| `R1.scene.compare-todos` Scene: compare with every kind of refused pick | V1 | **PASS** |  |
| `R1.scene.strip-crowded` Scene: the strip with seven segments at once | V1 | **PASS** |  |
| `R1.windowed.permission` Windowed screenshot of a pending permission with its buttons in exactly one place is in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R1.windowed.compare` Windowed screenshot of the 3-attempt compare with a refusal-predicted attempt disabled and its reason is in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R1.windowed.strip` Windowed screenshots of the crowded strip at standard width and at 900 px, dropped segments summarised and nothing cut, are in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R2.trunc-unit` The one truncation component: exactly three modes; display_path makes a path relative to the deepest root holding it (a named root prefixes its name), abbreviates home to ~ outside every root, rewrites paths inside tool details and leaves the rest | V2 | **PASS** |  |
| `R2.lint` Lint: no .truncate*(), .max_lines( or clip( in crates/loom-app/src outside trunc.rs (empty allowlist) | V2 | **PASS** |  |
| `R2.middle-mode` UI: middle mode keeps head and tail (the header's 60-character branch, a deep tool path, a path outside the roots), the whole value as tooltip; the id and model never shrink | V2 | **PASS** |  |
| `R2.end-mode` UI: end mode cuts the long prompt description at the end with the whole text as tooltip; a preview that fits has no tooltip | V2 | **PASS** |  |
| `R2.wrap-mode` UI: wrap mode: the 90-character title occupies two lines in the thread header; longer still it stays at two lines, cut, with the tooltip; a short title is one line | V2 | **PASS** |  |
| `R2.chips` UI: context chips are at most their max width, cut the path in the middle with the whole path as tooltip, and keep the remove control whole and full size | V2 | **PASS** |  |
| `R2.header-meta` Thread header meta: t-0001 · opus · <branch>, the repository dropped, the branch middle-cut with its tooltip, the title in the header whole on two lines | V2 | **PASS** |  |
| `R2.paths-thread` Tool rows: a path in the worktree reads relative to it, one outside reads from ~, no /Users/you path on screen | V2 | **PASS** |  |
| `R2.paths-import` Import list: directories relative to the project root (~ outside it); an absolute path only in a folder-difference warning, middle-cut | V2 | **PASS** |  |
| `R2.chips-scene` New project dialog with long chips: every chip at most 420 pt wide, each remove control inside its chip | V2 | **PASS** |  |
| `R2.system-line-900` At 900x600 with a thread open, the conversation's system line ('Saved to memory: ...') wraps inside the column (failed before R2) | V2 | **PASS** |  |
| `R2.toolbar-title` At 900x600 the toolbar's project title is cut with the whole name as tooltip (R6: the scene's project has a long name, since the coordinator pane now keeps 316 pt at 900 and the short name fits) | V2 | **PASS** |  |
| `R2.group-header` Overview group headers: the count is its own element, the header reads as words ('Waiting on you, 1 thread') | V2 | **PASS** |  |
| `R2.counts-unit` One counting helper: plural, irregular plural and counted phrases read right at 0, 1, 2, 100 and past 999 | V2 | **PASS** |  |
| `R2.counts-strip` Strip counts at 0, 1, 2 and 100: waiting on you, the coordinator's 'waiting on n threads', queued messages | V2 | **PASS** |  |
| `R2.strip-whole-titles` The strip model passes thread titles whole (no character clipping); the view cuts them to the room there is | V2 | **PASS** |  |
| `R2.counts-ui` UI: generated counts 0, 1, 2 and 100 rendered: group headers (label, count element, words), the strip's waiting and coordinator counts, the checkpoint files-changed pill | V2 | **PASS** |  |
| `R2.no-text-glyph-visuals` Hard rule holds with the truncation component and the meta separators | V2 | **PASS** |  |
| `R2.scene.long-values` Scene: long values on every surface that cuts text (each truncation mode) | V2 | **PASS** |  |
| `R2.scene.long-values-dialog` Scene: the New project dialog with long context chips | V2 | **PASS** |  |
| `R3.thinking-once` Thinking state: 'Coordinator is thinking' is on screen exactly once (the strip); no conversation live row before text streams; the only dither field outside a thread panel is strip-field (the open thread's own status field stays) | V3 | **PASS** |  |
| `R3.strip-thinking` The phase 2 thinking scene says it once too: the sentence only in the strip, no conversation live row (P1.scene.strip-thinking's key list re-pointed from conv-stream) | V3 | **PASS** |  |
| `R3.sidebar-goal` Sidebar: a busy project's row shows its goal, never activity text or a busy mark; a project without a goal shows its open-thread count; Paused is a word beside the name with the goal kept; every project row has the same height | V3 | **PASS** |  |
| `R3.ui-once` UI: through a real run (fake CLI) the thinking sentence is on screen once, with no conversation live row and no second dither field, and the sidebar row keeps its line; the thread card that lands shows title, id and what was asked with no state or branch, the rail row carries the live state, one press opens the thread | V3 | **PASS** |  |
| `R3.ui-sidebar-wrap` UI: the sidebar goal wraps to two lines, cut past them with the whole goal as tooltip (none when it fits); rows of one height; the row is a list item with the name and goal as its name and Paused in its description; a press selects the project | V3 | **PASS** |  |
| `R3.dispatch-card` Conversation thread cards are dispatch records: thread-card:t-0002 shows no state label while thread:t-0002 in the rail carries Working; the card shows its id and what was asked | V3 | **PASS** |  |
| `R3.fanout-record` The conversation's fan-out card is the record plus Compare: no per-attempt live counts or dots (the rail has them) | V3 | **PASS** |  |
| `R3.handoff-card` The handoff card is titled 'Handoff packet' with the subline 'From claude to pi · written by pi (haiku), one call, no tools' (the thread's name is not repeated on the card) | V3 | **PASS** |  |
| `R3.handoff-continued` The 'Continued as a new thread' variant keeps its own wording in the same two-line shape | V3 | **PASS** |  |
| `R3.handoff-unit` The handoff event's author sentence reads back (written, assembled from the record, unrecognised), and the card's two lines are assembled from the event's fields, honest about a summary assembled from the record | V3 | **PASS** |  |
| `R3.no-text-glyph-visuals` Hard rule holds with the rebuilt project row and cards | V3 | **PASS** |  |
| `R3.lint` Truncation lint holds: the sidebar goal is cut by the one component | V3 | **PASS** |  |
| `R3.scene.say-once` Scene: the coordinator thinking said once (the strip), with a thread working in its panel and the sidebar's goals | V3 | **PASS** |  |
| `R3.scene.dispatch-records` Scene: thread cards and a fan-out card as dispatch records beside the rail | V3 | **PASS** |  |
| `R3.scene.handoff-continued` Scene: the handoff card's 'Continued as a new thread' variant | V3 | **PASS** |  |
| `R3.scene.handoff-card` Scene: the handoff card with its packet closed: 'Handoff packet' over 'From claude to pi · written by …', the thread's name nowhere on the card | V3 | **PASS** |  |
| `R3.handoff-card-shown` The handoff card in view: its title says 'Handoff packet', its subline 'From claude to pi', and the thread's name appears once in the thread panel (its header) | V3 | **PASS** |  |
| `R3.windowed.thinking` Windowed screenshot of the thinking state with the sentence in exactly one place is in evidence/phase4/windowed (recorded; not re-run here) | V3 | **PASS** |  |
| `R3.windowed.records` Windowed screenshots of the dispatch-record cards beside the rail and of the handoff packet card are in evidence/phase4/windowed (recorded; not re-run here) | V3 | **PASS** |  |
| `R4.send-unit` Every state of both composers: the send control's label is the mode Enter sends (Send idle, Queue mid-turn for the coordinator, Steer mid-turn for a thread, Queue for a provider that cannot steer), the tooltip says what Enter and the modifiers do, a refusing state keeps its label and gives the reason | V4 | **PASS** |  |
| `R4.composers-idle` Both composers idle: 'Send' on each send control, its tooltip the Enter rule, no hint paragraph, no inline 'Goes straight to this thread', no Stop | V4 | **PASS** |  |
| `R4.composers-midturn` Both composers mid-turn: 'Queue' with Stop beside it (both visible, Stop with its tooltip), 'Steer' on the thread, tooltips naming Cmd+Enter and Option+Enter, no hint paragraph | V4 | **PASS** |  |
| `R4.composer-fits-900` At 900x600, idle and mid-turn (Stop, Queue and Fan out in the row), nothing in either composer leaves its composer (failed before R4: the last control crossed the border) | V4 | **PASS** |  |
| `R4.readonly-card` A read-only import says why inside its composer card (no hint line under it, no send control) | V4 | **PASS** |  |
| `R4.ui-send` UI: through a run (fake CLI) the coordinator's control says Send, then Queue mid-turn with Stop beside it; pressing it queues; Stop ends the turn and Send returns; the thread's says Steer while its turn runs and Send after; no hint paragraph anywhere | V4 | **PASS** |  |
| `R4.checkpoints-four` Checkpoints tab with Start and four checkpoints: exactly four Revert controls, none on the Start row, no three-button rows; the stopped revert is one sentence plus Details | V4 | **PASS** |  |
| `R4.checkpoints-menu` The open Revert menu: Revert files, Revert chat, Revert both under its trigger (right edges aligned), Revert both as its own label (its warning colour is asserted in R4.ui-revert-menu: the tree JSON carries no colours) | V4 | **PASS** |  |
| `R4.checkpoints-details` Details opens the hub's full explanation (Nothing was reverted, the file names) under the one sentence | V4 | **PASS** |  |
| `R4.ui-revert-menu` UI: four Revert controls and none on Start; the menu enters with the house motion (faded and scaled just after the press), sits under its trigger with right edges aligned, Revert both in the warning colour; while the thread works every option is disabled with its reason and does nothing | V4 | **PASS** |  |
| `R4.blocked-unit` The hub's stopped revert carries the files changed outside the thread (so the banner can be one sentence with the names behind Details); other refusals carry none | V4 | **PASS** |  |
| `R4.tooltip-lint` Lint: no bare IconButton::new( in crates/loom-app/src outside theme::icon_button, which sets the label and the tooltip | V4 | **PASS** |  |
| `R4.tooltips-main` Main screen: every icon-only control has a tooltip (toolbar settings and Overview toggle, sidebar toggle, library button, strip field) | V4 | **PASS** |  |
| `R4.tooltips-thread` Thread panel and composers: back, thread actions, library, Stop and the queued messages' remove controls have tooltips | V4 | **PASS** |  |
| `R4.tooltips-cards` Cards and lists: suggestion Start, prompt edit and delete (picker and Settings), library open / reveal / remove, schedule delete, comment delete, todo delete, chip remove, icon tiles and the sidebar's dots all have tooltips | V4 | **PASS** |  |
| `R4.ui-tooltip-timing` UI: the house tooltip waits a short delay before showing an icon's label, then shows the next icon's label along the toolbar at once | V4 | **PASS** |  |
| `R4.picker-anchored` The picker opened by each composer's library button: its bottom edge meets the composer's top edge (within the gap) and it shares the composer's horizontal extent, at 1280 and at 900x600 (it spilled over the neighbouring pane at 460 pt before R4) | V4 | **PASS** |  |
| `R4.ui-picker` UI: the picker opened by the button is attached to its composer's top edge at its width and enters with the appear motion, for both composers at 900 and 1280; opened by Cmd+P it is in the same place with no entrance | V4 | **PASS** |  |
| `R4.materialize` MATERIALIZE is 0.5 s with its ease unchanged; the motion token test covers it and the tooltip timing | V4 | **PASS** |  |
| `R4.no-text-glyph-visuals` Hard rule holds with the labelled send controls, the Revert menu and the tooltips | V4 | **PASS** |  |
| `R4.lint` Truncation lint holds: the composer's model line and the stopped revert's file names are cut by the one component | V4 | **PASS** |  |
| `R4.scene.composer-idle` Scene: both composers idle, each send control labelled Send | V4 | **PASS** |  |
| `R4.scene.composer-midturn` Scene: both composers mid-turn: Stop beside Queue, Steer on the thread | V4 | **PASS** |  |
| `R4.scene.checkpoints-menu` Scene: the checkpoints tab with one Revert menu open | V4 | **PASS** |  |
| `R4.scene.checkpoints-details` Scene: a stopped revert with its Details open | V4 | **PASS** |  |
| `R4.scene.picker-composer` Scene: the picker attached to the coordinator composer | V4 | **PASS** |  |
| `R4.scene.picker-thread-composer` Scene: the picker attached to the thread composer | V4 | **PASS** |  |
| `R4.windowed.composers` Windowed screenshots of both composers idle and mid-turn (labels on the send controls, no hint paragraph) are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R4.windowed.checkpoints` Windowed screenshots of the checkpoints tab (one Revert per checkpoint) and of its open menu are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R4.windowed.tooltip` Windowed screenshot showing a tooltip on an icon-only control, and one of the picker attached to its composer, are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R5.display-unit` One mapping from the engine's states to seven display states (Waiting on you, Ready for review, Parked on limit, Working, Queued, Merging, Done): a limit park (auto or manual) is Parked, Landing is Merging, Idle and Resolved are Done; seven labels and group keys, none of them Landing / Idle / Resolved; ThreadMeta::display_state reads the park | V5 | **PASS** |  |
| `R5.prompt-states` The coordinator's thread table names states as the user sees them (Done, Merging, Queued, Parked on limit (reason), Ready for review), never landing / idle / (queued); the system prompt says neither Landing nor Idle; set_thread_state keeps its identifiers so an old-vocabulary reply still works | V5 | **PASS** |  |
| `R5.state-names-lint` Lint: no string literal in crates/loom-app/src or in the coordinator prompt contains Landing or Idle as a state name (the one allowed match is set_thread_state's quoted identifier list) | V5 | **PASS** |  |
| `R5.overview-states` Overview rail with all seven display states: groups in the table's order, the manual park in its own group (not Waiting on you), idle and resolved both under Done, Merging for the landing thread, no Landing / Idle / Resolved on screen, at most four dot colours by construction (theme::state_color) | V5 | **PASS** |  |
| `R5.ui-overview-groups` UI: the rail groups by display state in order with their labels; the parked thread is outside Waiting on you; what counts as waiting on you (the strip) is unchanged | V5 | **PASS** |  |
| `R5.settings-general` Settings General: no Save or Discard control anywhere, the copy in the user's terms (the coordinator Provider says what the choice means: whose plan it uses; nothing about structured replies or JSON blocks) | V5 | **PASS** |  |
| `R5.ui-settings` UI: edit the name, leave the field: the hub stores it and Saved shows beside it, then goes; Escape restores the saved value and stays on the page; Enter commits; a switch applies at once with Saved; leaving the page commits a half-typed goal; with nothing to restore Escape still leaves | V5 | **PASS** |  |
| `R5.tiles-pairwise` The four dither tiles rendered at the sidebar's 16 pt to coverage grids: every pair differs by at least 0.12 mean coverage per pixel at 2x and 0.06 at a 4x4 glance; the diagonal is sparse, the gradient dense, the ring hollow | V5 | **PASS** |  |
| `R5.letter-colours` The letter-marks keep their hues with chroma pulled toward the accent family (at most three quarters of before and six tenths of the accent's) | V5 | **PASS** |  |
| `R5.sidebar-icons` Every built-in icon in the sidebar at its own 16 pt, light and dark | V5 | **PASS** |  |
| `R5.light-theme` Measured: in light, base / muted / faint text contrast on the page and on a card, the page-sidebar, page-card and card-raised lightness steps and a card border against the page are each at least dark's (light pass only; dark untouched) | V5 | **PASS** |  |
| `R5.banner` Merge-refused banner spans the content width; every todo row has the same two lines (file:line and thread, or 'no file reference' in the same slot); every checkbox is at least the kit's 24 pt control size | V5 | **PASS** |  |
| `R5.no-text-glyph-visuals` Hard rule holds with the redesigned tiles and the Saved marks | V5 | **PASS** |  |
| `R5.lint` Truncation lint holds with the banner's reference slot and the Settings fields | V5 | **PASS** |  |
| `R5.scene.overview-states` Scene: the Overview rail with all seven display states | V5 | **PASS** |  |
| `R5.scene.sidebar-icons-all` Scene: every built-in icon in the sidebar | V5 | **PASS** |  |
| `R5.banner-says-once` The merge-refused banner gives the count and what to do; each blocking todo is named once, by its row | V5 | **PASS** |  |
| `R6.rail-unit` Pane widths at a window width: at 1280 every pane keeps its width (rail 440); the coordinator yields first to its minimum (316), then the rail to its minimum (384), then the sidebar; the empty-project rule (hide once per entry, restore what it hid, a first thread opens the rail unless it was closed by hand, the saved layout keeps the user's open rail) | V6 | **PASS** |  |
| `R6.prose-unit` Inline code wraps whole: every break opportunity inside a code span is closed (word joiners, no-break spaces), prose and fenced code are untouched, copying gives back exactly what was written | V6 | **PASS** |  |
| `R6.chars-per-line` UI: in thread-open at 1280x800 every full line of a known paragraph of thread prose holds at least 45 characters (the panel opens at 440 pt); narrowed by hand to its minimum it still averages 44 or more | V6 | **PASS** |  |
| `R6.yield-order` UI: at 1000x700 the coordinator pane is at its minimum and the thread panel has given only the rest; at 900x560 the panel is at its minimum, the coordinator at its own and the sidebar has given the remainder | V6 | **PASS** |  |
| `R6.code-whole` UI: in code-wrap the inline code span that falls at a line end is one fragment, one line tall, starting a line (it moved down whole) | V6 | **PASS** |  |
| `R6.code-whole-scene` code-wrap at 1280x800: the code span is one mark, one line tall, inside the thread panel | V6 | **PASS** |  |
| `R6.no-overflow-900` UI: at 900x560 (the app's minimum) no element crosses its container horizontally in fifteen main scenes (conversation, thread open, Overview, permission, composers mid-turn, Context, Scheduled, long values, code-wrap, both empty-rail scenes, Compare, Review, Settings, the crowded strip); the composer's action row fits | V6 | **PASS** |  |
| `R6.composer-900` thread-open at 900x560: the coordinator composer's actions lie inside the composer (failed before R6) and the thread panel is at its 384 pt minimum | V6 | **PASS** |  |
| `R6.rail-empty` rail-empty: a fresh project with no threads has the rail hidden and the conversation using the width; the toggle is there | V6 | **PASS** |  |
| `R6.rail-empty-opened` rail-empty-opened: opened by hand, the rail shows the empty Threads tab with Context and Scheduled beside it | V6 | **PASS** |  |
| `R6.ui-rail` UI: a fresh project opens with the rail hidden and the width given to the conversation; the toggle still opens it; untouched, the first thread opens it by itself; closed by hand in the session, it stays closed (fake CLI) | V6 | **PASS** |  |
| `R6.chrome` UI: Compare, Review and Settings keep the main screen's titlebar row (no key in it the main screen lacks; the project's name in the middle; no Back); Back and the surface's title share the content header below it; Escape goes back from each | V6 | **PASS** |  |
| `R6.chrome-scenes` compare, review and settings-general: Back is below the titlebar inset, inside the page header with the title, and the toolbar's title is the project's name | V6 | **PASS** |  |
| `R6.no-text-glyph-visuals` Hard rule holds with the page header and the code chips | V6 | **PASS** |  |
| `R6.lint` Truncation lint holds with the page header's title | V6 | **PASS** |  |
| `R6.tooltips` Tooltip lint holds | V6 | **PASS** |  |
| `R6.scene.rail-empty` Scene: a fresh project, rail hidden | V6 | **PASS** |  |
| `R6.scene.rail-empty-opened` Scene: a fresh project, rail opened by hand | V6 | **PASS** |  |
| `R6.scene.code-wrap` Scene: inline code at a line end in the thread panel | V6 | **PASS** |  |
| `R6.windowed.fresh-project` Windowed screenshot of a fresh project using the width the hidden rail gives back is in evidence/phase4/windowed (recorded; not re-run here) | V6 | **PASS** |  |
| `R6.windowed.panel-chrome` Windowed screenshots of the wider thread panel (standard and 900 px) and of Compare and Settings with Back in the content header are in evidence/phase4/windowed (recorded; not re-run here) | V6 | **PASS** |  |
<!-- SCORECARD:END -->

## Blocked or deferred, and why

These are also rows in the scorecard above.

- **`M7.limit-real` BLOCKED.** What a genuine usage-limit stop looks like on the wire was not observed: provoking one means exhausting your plan. The detection heuristic is tested only against the fake CLI.
- **`M9.notify-delivery` DEFERRED.** Notifications are available from the bundle and the policy is tested, but none was posted and seen: the first post raises macOS's permission prompt, which is yours to answer. Since phase 3, Settings > General has "Send test notification" for exactly that.
- **`M7.project-icon`** was DEFERRED in this first build (not built). Phase 3 built it (Q5); the row now passes.
- **`M10.import-session`** was DEFERRED in this first build (the plan's stretch item). Phase 3 built it (Q3); the row now takes the verdict of the real import check `Q3.real.R20`.

## Known gaps that are not checks

- **macOS consent prompt.** The first time the bundled app touches a repository or worktree on the external drive, macOS asks whether Loom may access a removable volume, and Loom waits on it. With `LOOM_HOME` itself on the external drive the app sat at "Checking for the claude CLI…" until I moved the home; the default home is on the internal disk and does not prompt. The empty state now says what it is waiting on after eight seconds.
- **`auto` permission mode does not mean "asks about risky things".** In spike S6 the CLI's own classifier ran an `rm -rf` outside the working directory without asking. It is still the default (Decision 1 in STATUS.md). `acceptEdits` and `manual` do route prompts into the thread, and those are tested.
- **`AskUserQuestion` from a worker is denied** with a message telling it to ask through its report. There is no in-thread question form.
- **Lists are not virtualized.** Settled rows are memoized; a frame with about 600 conversation entries and 600 transcript rows costs about 6 ms in a debug build (`M9.perf`). Histories in the many thousands will get slow.
- **One writable worktree per thread.** Other project repositories are readable. The setup command applies to the first repository only.
- **pi threads run unattended** (pi has no permission prompts) and are labelled so. A pi coordinator has read-only access through pi's `read` tool only.
- **A crash in the few milliseconds of `git worktree add`** can leave a half-made worktree; the thread then reports "workspace could not be created" instead of repairing it.
- **Raw CLI output is not archived** per thread (the plan's `raw.jsonl`); the normalized transcript is.
- **The app is ad-hoc signed, not notarized.** macOS treats each rebuild as a new app for permission purposes.
- **Real-CLI checks depend on a model following the smoke prompts.** In one full run `M3.real.R7` failed: the CLI's Bash tool refused a bare `sleep 90`, so the worker (correctly) reported itself blocked and there was no turn to interrupt. The prompt now uses a command the tool accepts (passed 3 of 3 afterwards), and a worker that declines the long command is reported BLOCKED rather than FAIL. The product behaviour under test did not change.
- **Visual review is my own.** `evidence/visual-review.json` records what I looked at in which theme; five visual defects I found that way are fixed, but nobody else has looked.

## What an independent review found

After M9 I had a second agent review the hub read-only. It reported twelve defects; all are fixed
and each has a regression test in `crates/loom-core/tests/hub_safety.rs` or a unit test:

1. A message queued mid-turn runs as its own turn; the first turn's end freed the worker slot, so three workers could run. Now a slot is held until every owed turn has ended. (Phase 2: the real CLI usually folds such a message into the running turn instead; the hub now learns which from the CLI and no longer holds a slot for a turn that will not come. See S13 in SPIKES.md.)
2. Worktree preparation was not fenced: pausing during it still dispatched the prompt afterwards.
3. A second message during preparation started a second preparation, which could fail and take the live worker down.
4. The report guard checked only the event type, so a report could reach `start_thread` through a `read_thread` hop; first-run "propose only" was enforced by prompt text alone. Origin is now carried across hops.
5. The pinned base commit was written off the hub thread and could be overwritten, leaving the thread permanently without a review diff.
6. Quitting during setup marked the thread as interrupted work and skipped the setup command on relaunch.
7. Limit auto-continue could re-arm itself and loop.
8. A crash between writing to the worker and recording it could re-send the prompt.
9. Memory candidates were deleted before the turn carrying them succeeded; pause dropped queued messages silently; a digest turn could be assembled before the current envelope finished.
10. A permission prompt stayed "open" in the transcript after its turn ended.
11. A model-supplied `base` was accepted as any revision expression and interpolated unquoted into the copyable merge command.
12. Two panics reachable from model input (cron step overflow, non-ASCII memory file name).

Two more I found myself while testing: an ignored state event wiped the thread's reason line, and
a click helper in the tests fired at elements that were still animating.

## Evidence

- `evidence/m0` … `evidence/m9`, `evidence/all`: `scorecard.md`, `verify.json`, `logs/`, and `scenes/` (light and dark PNG plus element tree for each fixture scene: 17 in phase 1, 28 since phase 2).
- `evidence/windowed/`: the windowed run (screenshot, conversation and usage records).
- `evidence/strips/open_thread.png`: a scripted interaction filmstrip.
- `evidence/visual-review.json`: the visual rubric as I scored it.
- `fixtures/claude/`, `fixtures/pi/`: real protocol captures the adapters are tested against.

## How to check this report

```sh
cd ~/Developer/loom
scripts/verify.sh all                # fake-CLI checks; real-CLI verdicts are carried and labelled
LOOM_REAL=1 scripts/verify.sh all    # reruns the real-CLI checks too (about 8 minutes since phase 2, haiku at low effort)
python3 scripts/scorecard.py --check # the scorecard above matches evidence/all/verify.json
```

# Phase 2: Tier 1

Built 2026-11-29 on branch `phase2/tier1`, in its own worktree
(`~/Developer/Worktrees/loom/phase2-tier1`), on top of `m10`, as a ladder `p1` … `p5`: the five
Tier 1 items from the competitive analysis. `main` is untouched, and merging is your call.

- **App:** the same path, `/Volumes/Mini-External/Development/Builds/loom/Loom.app`, rebuilt from this branch (`M10.bundle`, `M10.finder-path`, `M10.release-headless` ran against the rebuilt bundle).
- **Decisions for you:** the numbered list under "Phase 2: decisions for Derek" in [STATUS-phases-1-4.md](STATUS-phases-1-4.md). Nothing was blocked on them; each names the default I used.
- **Real-CLI checks** ran as before: `claude` 2.1.326 and `pi` 1.7.0, haiku at low effort, `--max-budget-usd 0.25` per call, throwaway homes and repositories. pi is now found on your PATH (the repo-local fallback is still there).

## What phase 2 added

Each line names the checks that prove it.

- **P1 · Activity strip and dither field.** A one-line strip along the bottom of every screen that states one current truth per subject: "All quiet.", "Coordinator is thinking…", the coordinator's outcomes as sentences, a chip per running thread with the real tool event and elapsed time, "queued", a pinned and counted "waiting on you" (mirrored as the Dock badge count), a named stall, a limit park as a countdown, and "finished" (`P1.strip-model`, `P1.activity-phrases`, `P1.activity-stream`, `P1.ui-strip`, REAL `P1.real.R11`). A worker's approval request is also shown above the coordinator composer and answered there; nothing answers it for you (`P1.ui-strip`). The halftone field is an ordered Bayer dither whose density is a set of continuous, eased values that retarget mid-flight: near-empty and still when quiet, a travelling wave while thinking, denser with a soft pulse while tools run, frozen in the accent while waiting on you, a left-to-right refill while parked, a solid band on completion (`P1.dither-field`). The launch letter-mark fades in under 300 ms and any key or press skips it (`P1.ui-launch`); the first project's name materialises through a dither veil once (`P1.ui-first-project`); empty states carry a still halftone loom. No spinner component, loader or glyph art is left anywhere in the app (`P1.no-text-glyph-visuals`), and the motion tokens are the ones in the brief (`P1.motion-tokens`).
- **P2 · Usage-limit park and resume, and the limits strip.** A limit stop parks the thread; the park is on disk and survives a restart; the thread resumes once at the reported reset plus a 30-second grace period, says "Resumed after the limit reset" in the thread and on the strip, and the user's message reaches the CLI exactly once (`P2.park-resume`, `P2.ui-park`). With no reset time, or with auto-resume off, it is parked for manual resume only and says exactly that (`P2.manual-only`, `P2.ui-manual`). The Overview shows the account's 5-hour and 7-day usage as bars with reset countdowns, from the meters the CLI reports on every turn (`P2.engine-windows`, `P2.meters`, REAL `P2.real.R12`). pi reports neither meters nor a reset time, so nothing is drawn for it and a pi park is always manual; the UI says so (`P2.pi-limit`).
- **P3 · Composer send modes.** Enter steers a running turn (or sends when idle), Cmd+Enter stops the turn and sends, Option+Enter queues; queued messages are listed by the composer with remove controls and the strip says how many are queued (`P3.steer`, `P3.interrupt`, `P3.queue`, `P3.queue-held`, `P3.ui-thread`). The hint line under each composer says what Enter will do right now (`P3.hints`). The coordinator's turn cannot be steered, so Enter queues while it is busy and the hint says so (`P3.coordinator`, `P3.ui-coordinator`). pi threads steer through pi's own channel and queue the same way (`P3.pi`, REAL `P3.real.R14`). Steering against the real `claude` CLI was measured first (S13 in SPIKES.md) and is proved end to end (`P3.engine-replay`, REAL `P3.real.R13`).
- **P4 · Per-turn checkpoints and revert.** Every ended turn writes the worktree's full state, untracked files included, into `refs/loom/checkpoints/<project>/<thread>/<turn>`, with the turn's summary, files-changed count, transcript position and session beside it (`P4.git`, `P4.every-turn`). A thread's Checkpoints tab lists them with three actions: revert files, revert chat, revert both; each revert is checkpointed first and can be undone from that row (`P4.revert`, `P4.ui-checkpoints`, REAL `P4.real.R15`). A files revert stops with a plain explanation when the worktree changed outside the thread, and forces nothing (`P4.conflict`). Checkpoints are kept across a pause, left out of the merge, and pruned with the project (`P4.merge-prune`). A thread that works in your checkout rather than a worktree has chat checkpoints only, and says why (`P4.no-worktree`).
- **P5 · Diff line annotation.** On the Review page any line of the diff takes a comment, shown inline under its line; comments are open or resolved, resolved by hand, and counted ("2 open comments · 1 resolved"); "Send comments" posts the open, unsent ones to the thread as one numbered message of `file:line` review feedback, and sent comments stay in the diff (`P5.batch`, `P5.comments`, `P5.ui-comments`, REAL `P5.real.R16`). It is the same for pi (`P5.pi`).

The first build's load-bearing rules were left as they were and are still in the ladder: the 2-worker ceiling (`M4.cap`, `M4.review-slots`), dispatch idempotency (`M3.idempotency`, `M4.review-sending`, `M4.uncertain-dispatch`) and cumulative-delta usage accounting (`M7.usage-unit`, `M3.follow-up`).

## Phase 2 scorecard

The final run re-ran every check, including all the real-CLI ones (nothing carried). The whole
ladder, phase 1 included, is in the first scorecard of this file: PASS 167 · FAIL 0 · BLOCKED 2 ·
DEFERRED 3.

<!-- PHASE2-SCORECARD:BEGIN -->
Phase 2 checks only (P1-P5), from the same run of `evidence/all/verify.json` (2026-11-30T16:17:19-0800, real-CLI checks on): **PASS 56 · FAIL 0 · BLOCKED 1 · DEFERRED 0**.

| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |
|---|---|---|---|---|---|
| T1 Phase 2 · Activity strip + dither field | 17 | 17 | 0 | 0 | 0 |
| T2 Phase 2 · Usage-limit park and resume | 10 | 9 | 0 | 1 | 0 |
| T3 Phase 2 · Composer send modes | 13 | 13 | 0 | 0 | 0 |
| T4 Phase 2 · Checkpoints and revert | 10 | 10 | 0 | 0 | 0 |
| T5 Phase 2 · Diff line annotation | 7 | 7 | 0 | 0 | 0 |

| Check | Feature | Result | Detail |
|---|---|---|---|
| `P1.activity-phrases` Tool events become specific plain-language phrases (running cargo test, editing src/main.rs) | T1 | **PASS** |  |
| `P1.activity-stream` Hub: the activity stream names each real tool event, a permission wait, and empties when the turn ends; coordinator outcomes are sentences | T1 | **PASS** |  |
| `P1.strip-model` Strip: one truth per subject (All quiet, coordinator, per-thread chip with action + elapsed, queued, waiting pinned + counted, stall named, park countdown, finished) | T1 | **PASS** |  |
| `P1.dither-field` Dither field: real Bayer matrix; quiet still, thinking wave, tool density, waiting freeze, park refill, finished band; density continuous and retargetable mid-flight | T1 | **PASS** |  |
| `P1.ui-strip` UI: the strip follows a real run (quiet -> thinking -> outcome -> waiting with Dock count -> tool with elapsed -> finished -> quiet); a worker's approval is mirrored above the coordinator composer and answered in the thread (re-pointed by R1) | T1 | **PASS** |  |
| `P1.ui-launch` UI: the launch letter-mark is gone within 300 ms and a key or press skips it | T1 | **PASS** |  |
| `P1.ui-first-project` UI: the first project's name materialises through a dither veil once (not for a second project, not after relaunch); the empty state carries the still halftone illustration | T1 | **PASS** |  |
| `P1.no-text-glyph-visuals` Hard rule: no ASCII or text glyphs as visuals (no spinner/loader component, no glyph-art characters) anywhere in the app's sources | T1 | **PASS** |  |
| `P1.motion-tokens` Motion tokens: the two cubic-bezier curves, durations in range, press 0.97, entrance 0.95, exits 20% faster, non-uniform 30-80 ms stagger | T1 | **PASS** |  |
| `P1.scene.strip-quiet` Scene: strip, quiet | T1 | **PASS** |  |
| `P1.scene.strip-thinking` Scene: strip, coordinator thinking | T1 | **PASS** |  |
| `P1.scene.strip-tool` Scene: strip, tool running + queued | T1 | **PASS** |  |
| `P1.scene.strip-waiting` Scene: strip, waiting on you, with the mirror line above the composer (re-pointed by R1) | T1 | **PASS** |  |
| `P1.scene.strip-parked` Scene: strip, parked on a limit | T1 | **PASS** |  |
| `P1.scene.strip-finished` Scene: strip, finished | T1 | **PASS** |  |
| `P1.windowed` Windowed screenshots of the strip in each state (quiet, thinking, tool, waiting, parked, finished) are in evidence/phase2/windowed (recorded; not re-run here) | T1 | **PASS** |  |
| `P2.engine-windows` Engine: each limit window's own reset time is parsed from the real captures (five-hour and seven-day) | T2 | **PASS** |  |
| `P2.park-resume` A usage-limit stop parks the thread; the park survives a restart; it resumes once at reset + grace, says so in the thread and to the strip, and the user's message reaches the CLI exactly once | T2 | **PASS** |  |
| `P2.manual-only` No reset time (or auto-resume off): parked for manual resume only, said in those words; no wait resumes it; Resume does | T2 | **PASS** |  |
| `P2.pi-limit` pi parity: a pi limit stop parks for manual resume (pi reports no reset time) and no pi meters are invented | T2 | **PASS** |  |
| `P2.meters` Plan-limit meters are kept per window for the account, announced on change, and survive a restart (limits.json) | T2 | **PASS** |  |
| `P2.ui-park` UI: a park is a strip countdown (not 'waiting on you'), the thread says when it resumes, the Overview shows 5h and 7d bars with reset countdowns, and the resume is named on the strip and in the thread | T2 | **PASS** |  |
| `P2.ui-manual` UI: a limit with no reset time is counted as waiting on you, the thread says 'manual resume only', it does not resume by itself, and Resume now resumes it | T2 | **PASS** |  |
| `P2.scene.thread-parked` Scene: a parked thread with its park line and Resume now | T2 | **PASS** |  |
| `P2.real.R12` REAL: a real claude turn reports both windows with their own reset times; the limits strip's data is live and persisted | T2 | **PASS** | claude reported 5h 5% (resets in 271 min) and 7d 57% (resets in 2.8 d), status allowed; persisted to limits.json |
| `P2.limit-real` REAL: a genuine usage-limit stop parks and resumes a thread | T2 | **BLOCKED** | a real usage-limit stop cannot be provoked on purpose without exhausting Derek's plan (the brief forbids it). Park, restart-survival, reset + grace resume, manual-only and the no-re-send rule are proved against the fake CLI (P2.park-resume, P2.manual-only, P2.ui-park, P2.ui-manual); what a real stop looks like on the wire is still the S8 heuristic (M7.limit-real). |
| `P3.engine-replay` Engine: the CLI's replay of a user message tells a mid-turn steer from the start of a turn (a live capture of a real steer, and its shapes) | T3 | **PASS** |  |
| `P3.steer` Enter while a turn runs steers it: the message is folded into the running turn (one turn, marked steered, no slot held for a turn that never comes); with no tool step left it runs as its own turn and does not claim otherwise | T3 | **PASS** |  |
| `P3.queue` Option+Enter queues: held by Loom (nothing written to the worker), counted for the strip, removable, sent one per completed turn in order | T3 | **PASS** |  |
| `P3.interrupt` Cmd+Enter interrupts the running turn, then sends: same session, the message delivered once after the stop | T3 | **PASS** |  |
| `P3.queue-held` Queued messages are not sent by a stop or at launch: they stay queued across a restart and can be sent by hand | T3 | **PASS** |  |
| `P3.coordinator` Coordinator composer: its one-shot turn cannot be steered, so Enter and Option+Enter queue while it is busy (listed, removable, in order); Cmd+Enter stops the turn and sends | T3 | **PASS** |  |
| `P3.pi` pi parity: Enter uses pi's own steering channel mid-run; Option+Enter is held by Loom and sent as a plain prompt after the run | T3 | **PASS** |  |
| `P3.hints` The modifier picks the mode, and the send control says what Enter does right now (R4.12: its label Send / Steer / Queue, queue-because-it-cannot-steer named in its tooltip with the other modes); every state's label is the mode Enter sends | T3 | **PASS** |  |
| `P3.ui-thread` UI: thread composer: Enter steers (transcript says steered), Option+Enter lists queued messages with remove controls and the strip says queued, Cmd+Enter interrupts and sends; the send control's label and tooltip follow the thread's state (R4.12, was the hint line); each message reaches the CLI once | T3 | **PASS** |  |
| `P3.ui-coordinator` UI: coordinator composer: the send control says Queue while busy and its tooltip why (R4.12, was the hint line), Stop beside it, queued messages are listed and removable, Cmd+Enter stops the turn and sends | T3 | **PASS** |  |
| `P3.scene.composer-queue` Scene: both composers with queued messages and their state-aware send controls (R4.12: the hint lines are gone) | T3 | **PASS** |  |
| `P3.real.R13` REAL: a message sent while a real claude turn runs is taken into that turn (acknowledged mid-turn, one turn) and shapes the reply | T3 | **PASS** | a message sent mid-turn was acknowledged by the CLI inside the running turn (1 turn, marked steered) and shaped the reply: "DONE  The 90-second sleep ran in the foreground and exited …" |
| `P3.real.R14` REAL: a real pi run accepts a mid-run steer on its steering channel (one settled run, reply shows it) | T3 | **PASS** | pi 1.7.0 accepted a mid-run steer on its RPC steering channel: one settled run, and the reply shows it |
| `P4.git` Checkpoint plumbing: a snapshot holds tracked, staged and untracked files through a temporary index and moves nothing; restore writes files back, removes new ones, leaves HEAD alone and is undoable; an outside change is detected; a plain folder gets a private repository | T4 | **PASS** |  |
| `P4.every-turn` Every ended turn writes a checkpoint: full worktree state incl. untracked files in refs/loom/checkpoints/<project>/<thread>/<turn>, with summary, files-changed count, transcript position and session alongside; hidden from branches and the worktree | T4 | **PASS** |  |
| `P4.revert` Revert files only / chat only / both; each revert is checkpointed first and undone from that row; a chat revert starts a fresh provider session briefed with the conversation so far, and undoing it resumes the original session; nothing outside the worktree and transcript is touched | T4 | **PASS** |  |
| `P4.conflict` A files revert stops with a plain explanation when the worktree changed outside the thread (no force, no checkpoint written, chat revert still available) and nothing is reverted under a running turn; a stopped turn is checkpointed too | T4 | **PASS** |  |
| `P4.no-worktree` A thread that works in the shared repository says in place that its files are not checkpointed; a files revert is refused with that reason | T4 | **PASS** |  |
| `P4.merge-prune` Checkpoints are excluded from the in-app merge (no checkpoint commit on the base branch), kept across the merge and a pause, and pruned when the project is deleted; a research thread keeps its own in a private repository | T4 | **PASS** |  |
| `P4.ui-checkpoints` UI: the checkpoint list shows each turn (time, summary, files changed) with its revert actions (R4.13: one Revert control opening files / chat / both, none on Start); revert files and undo from the list; a conflict is explained in place (one sentence, the hub's explanation behind Details) and forces nothing; chat revert rewinds the conversation | T4 | **PASS** |  |
| `P4.scene.thread-checkpoints` Scene: checkpoint list with a stopped revert's explanation | T4 | **PASS** |  |
| `P4.windowed` Windowed screenshot of the checkpoint list is in evidence/phase2/windowed (recorded; not re-run here) | T4 | **PASS** |  |
| `P4.real.R15` REAL: a real claude thread is checkpointed (hidden refs, untracked file in the snapshot); files revert and undo; a chat revert continues on a fresh real session | T4 | **PASS** | 2 hidden refs; the turn's snapshot held an untracked file; files reverted to the start and back; chat reverted to the start ran on a fresh session, which answered "NO NO" when asked whether it had created a file |
| `P5.batch` Comments: file:line references (ranges, removed lines), the count sentence, and the batch message (numbered, open + unsent only, phrased as review feedback) | T5 | **PASS** |  |
| `P5.comments` Diff comments are saved per thread, resolved by hand, and Send comments posts one batched message into the owning thread; sent comments stay (open until checked off), nothing is sent twice, and they survive a restart | T5 | **PASS** |  |
| `P5.pi` pi parity: the same batch reaches a pi thread (diff-level, not stream-level) | T5 | **PASS** |  |
| `P5.ui-comments` UI: the + on any diff line opens a composer under it; the comment shows inline under its line; counts read '2 open comments'; Resolve is manual; Send comments posts one batch and the sent comment stays in the diff, also after a refresh; Escape cancels a draft | T5 | **PASS** |  |
| `P5.scene.review-comments` Scene: Review with open, resolved and sent comments, one on a line no longer in the diff, and a comment being written | T5 | **PASS** |  |
| `P5.windowed` Windowed screenshot of diff comments is in evidence/phase2/windowed (recorded; not re-run here) | T5 | **PASS** |  |
| `P5.real.R16` REAL: a comment on a diff line, sent to a real claude thread as one batch, is addressed in its worktree; the comment stays, marked sent | T5 | **PASS** | one batched message ("1. greeting.txt:1 …") reached the thread; it changed the line from "hello" to "goodbye"; the comment is marked sent and stays open until checked off |
| `P1.real.R11` REAL: a real claude Bash call is named in the activity stream and the list empties when the turn ends | T1 | **PASS** | a real Bash call was named "running python3 -c 'import time; time.sleep(90)'" with its turn start; the list emptied when the turn ended |
<!-- PHASE2-SCORECARD:END -->

## Blocked or deferred in phase 2, and why

- **`P2.limit-real` BLOCKED**, for the same reason as `M7.limit-real`: a real usage-limit stop cannot be provoked without exhausting your plan, and the brief rules that out. Everything about parking and resuming is proved against the fake CLI; what a real stop looks like on the wire is still the S8 heuristic.

Nothing in phase 2 is DEFERRED. The three DEFERRED rows above are phase 1's and unchanged.

## What phase 2 found in phase 1's code, and fixed

1. **A thread could stay "queued" forever (a spawn race).** The most important find, and it came from a flaky check, not from a feature. In three full verify runs a real-CLI check timed out with its thread never leaving "queued" (twice `P5.real.R16`, once phase 1's own `M3.real.R3`), while passing every time it was run alone. A sample of the stuck process showed worktree preparation blocked reading the output of a `git rev-parse` that had already exited (it was a zombie), with `caffeinate` the only live child, started in the same second. On macOS a pipe is created and then marked close-on-exec in two steps; a child spawned by another thread in between inherits the pipe, and the reader never sees end of file until that child exits. Phase 1 starts `caffeinate` on the hub thread at the moment a preparation thread starts running git, which is exactly that overlap; a worker session spawned at the wrong instant would do the same to any git call. Every process Loom starts now goes through one lock that covers pipe creation and fork (`loom_engine::proc::spawn_locked`), with a stress test of the pattern. In the app this would have looked like a new thread that sits at "Waiting for a free worker slot" until Loom is quit.
2. **Mid-turn messages were modelled wrongly.** Phase 1 assumed (from the fake CLI) that a message sent while a turn runs becomes its own turn, and held a worker slot for that turn. The real CLI folds it into the running turn at the next tool boundary, so the slot was held for up to 30 seconds for a turn that never came. The CLI now acknowledges each message (`--replay-user-messages`) and the hub counts accordingly (`P3.steer`).
3. **A pi adapter race.** A line pi printed between accepting a prompt and starting its run cleared the adapter's "run in flight" flag; a message sent in that gap went out without `streamingBehavior` and pi rejected it (`P3.pi`).
4. **A limit stop with no reset time had no way to continue from the UI.** The Continue button only appeared when a reset time was armed. It is now "Resume now" on every park (`P2.ui-manual`).
5. **Long system lines in a thread were clipped** instead of wrapped (found on the park line; `P2.scene.thread-parked`).
6. **The parser logged the CLI's `task_started` / `task_notification` lines as unknown.** They bracket a long Bash call; they are now recognised (`P3.engine-replay`).
7. Smaller: the fake CLI's limit step could not omit a reset time, and its tool steps had no duration; one loomctl test and one hub test asserted wording or timing that phase 2 changed on purpose (each is noted where it was changed). Checkpoint git calls also carry a 120-second limit, and a real-check timeout now reports whether the hub still answers and which child processes are outstanding.

## Known gaps in phase 2 that are not checks

- **The spawn race (item 1 of the list above) is fixed for every process Loom starts itself.** A process started by a system framework inside the app (none that I know of) would not go through the lock.
- **The Dock badge was not looked at.** The count is set through Rune's taskbar API and the driven test checks the number Loom asks for (`P1.ui-strip`); nobody looked at the Dock.
- **Reduce Motion is honoured in code but was not exercised under the real macOS setting.** The field's still picture is unit-tested; the switch itself comes from Rune.
- **The launch mark and the first-project moment were tested headless** (timing, skip, once-only) and not captured in a window.
- **Kit overlays, controls and pane disclosure use zero-bounce springs at the token durations**, not the literal cubic-bezier curves: Rune's kit types those slots as springs. Everything Loom draws itself uses the exact curves.
- **The moving field re-runs the view about 30 times a second** while something is active (Rune has no per-frame canvas hook). At rest it asks for no frames. I did not profile a long active session.
- **The windowed screenshots are fixture scenes** in the release binary (`evidence/phase2/windowed/README.md`), not live runs. Live behaviour is what the driven tests and real checks cover.
- **Checkpoints are not capped or collected.** One hidden ref per ended turn per thread, until the project is deleted. Ignored files are not in them.
- **A files revert leaves commits where they are**, so after reverting past a commit the worktree differs from `HEAD` and the thread's status shows uncommitted changes. That is deliberate (no history is rewritten), and it can look odd.
- **A chat revert for a pi thread** takes the same code path (fresh session, briefed with the conversation) but was only tested with claude.
- **Comments are anchored by file, side and line number.** When the thread changes the code they are not re-anchored; a comment whose line has left the diff is listed above it.
- **Visual review is still only mine** (`evidence/visual-review.json` says what I opened, in which theme).

## Evidence for phase 2

- `evidence/p1` … `evidence/p5`: `scorecard.md`, `verify.json`, `logs/`, `scenes/` for each milestone run, and `evidence/all` for the final full run.
- `evidence/phase2/windowed/`: the strip in each of its six states, the checkpoint list, diff comments and the composer queue, captured from the rebuilt Loom.app's window, with a README saying how.
- `fixtures/claude/claude-2.1.326-replay-steer.stream.jsonl`: a real mid-turn steer, as the CLI streamed it.
- Tags `p1` … `p5` on `phase2/tier1`.

## How to check phase 2

```sh
cd ~/Developer/Worktrees/loom/phase2-tier1
scripts/verify.sh p5                 # the ladder up to P5; earlier milestones' real-CLI verdicts are carried and labelled
scripts/verify.sh all                # everything; real-CLI verdicts carried from the last full real run
LOOM_REAL=1 scripts/verify.sh all    # reruns every real-CLI check (haiku, low effort; the final run took 8 minutes)
python3 scripts/scorecard.py --check # both scorecards in this file match evidence/all/verify.json
```

## What phase 3 added

Phase 3 is the five Tier 2 items, as a ladder Q1-Q5 on branch `phase3/tier2`. Each line names
the checks that prove it. How the work was organised (Fable as orchestrator and reviewer, each
milestone implemented by an Opus worker) and the review verdict on each milestone are in
[STATUS-phases-1-4.md](STATUS-phases-1-4.md).

- **Q1 · Same-thread provider handoff.** A thread continues on the other provider in place ("Continue on pi" / "Continue on claude" in the thread menu): same thread, worktree, branch and checkpoints; the provider is recorded per segment and the header says "Ran on claude, then pi" (`Q1.both-ways`, `Q1.ui-menu`). The receiving provider starts a fresh native session whose first message carries the handoff packet: the project instructions, a summary in four parts (goal, decisions made, current state of the work, open questions) written by exactly one tool-less one-shot on the receiving provider, and the last 10 turns verbatim; the packet is one click away on the event in the thread, and the strip says "Fix tests handed off from claude to pi" (`Q1.packet`, `Q1.packet-unit`, `Q1.summary-oneshot`, `Q1.ui-menu`). A summary call that fails does not stop the handoff; the packet is then assembled from the thread record and says so (`Q1.fallback`). Checkpoints, the diff and diff comments work across a handoff, and a chat revert across one goes back to the earlier provider's session when that is the point in time asked for (`Q1.git-level`, `Q1.chat-revert`). A thread parked on a usage limit offers the handoff beside "Resume now"; it clears the park and runs the pending turn on the new provider, with zero further writes to the parked provider's session, counted (`Q1.parked`, `Q1.ui-parked`). It is refused in words while a turn runs, and a quit or crash mid-handoff leaves the thread on its old provider (`Q1.refusals`, `Q1.quit`). Usage rows go to the right provider and the cost checkpoint restarts with the new session (`Q1.usage`). The coordinator can only propose a handoff, as a card (`Q1.suggest`, `Q1.ui-suggestion`); with the other provider missing the control is disabled and says why (`Q1.ui-unavailable`). REAL, one per direction: the receiving agent answers a code word only the earlier conversation held (`Q1.real.R17` claude to pi, `Q1.real.R18` pi to claude).
- **Q2 · Fan-out compare.** "Fan out" by the composer takes a prompt and a count (2 to 4, 3 preselected) and starts that many attempts, each an ordinary code thread in its own worktree, all forked from one commit pinned when the group is created (`Q2.fan-out`, `Q2.pinned-base`, `Q2.refusals`). The ceiling exception is exactly the brief's: members of an active group may run while fewer than 4 workers run in total, every other thread still needs fewer than 2, two projects cannot stack it past 4, and the phase-1 ceiling tests pass unchanged (`Q2.ceiling`, `Q2.ceiling-two-projects`, `Q2.ceiling-unit`, `M4.cap`, `M4.review-slots`). The compare page has one card per attempt with diff stat, files, the final summary, time in turns and cost; a card opens the attempt's full diff, where the phase-2 diff comments work, and Back returns to the comparison (`Q2.compare`, `Q2.ui-flow`). "Pick as winner" runs the existing guarded merge; only when it has merged are the others archived: a final checkpoint is taken and verified equal to the worktree before the worktree is removed, the branch, transcript, checkpoints and comments are kept, and an archived attempt reopens as an ordinary thread with exactly its files, uncommitted and untracked ones included (`Q2.pick`, `Q2.archive-lossless`). A refused, blocked or conflicting merge archives nothing and says why, and a quit between merge and archive leaves a consistent group (`Q2.blocked`, `Q2.recovery`). The coordinator can only propose a fan-out, as a card (`Q2.suggest`, `Q2.ui-suggestion`). REAL: a fan-out of 2 on a trivial task, both from one pinned commit, one picked and merged, the other archived and reopened with its files (`Q2.real.R19`).
- **Q3 · Session import.** "Import session" in the Overview lists the CLIs' own sessions for the project's repository, newest first, with the first prompt, when it was last active, its folder (and that it differs from the project folder when it does), the provider, and the kind in words (`Q3.engine-list`, `Q3.engine-unit`, `Q3.list`, `Q3.ui-list`). Importing binds a thread to the native session id and sends nothing; the transcript is rendered from the CLI's record; the next message resumes that same session through the CLI's own resume, so its record grows and no new session file appears (`Q3.engine-parse`, `Q3.bind`, `Q3.true-resume`, `Q3.fake-store`, `Q3.ui-import`). A session in another folder works there, and in a folder Loom did not create it takes chat checkpoints only and never snapshots, cleans or removes anything, said in place (`Q3.worktree`, `Q3.checkpoints`). The first usage row after an import starts from the cost the record already holds (`Q3.usage-baseline`). pi keeps a session store with a resume path, so pi sessions import the same way (`Q3.pi-resume`); a session whose folder is gone, for either provider, imports read-only with "Continue as new thread", which starts a fresh thread briefed with a Q1 packet built from the imported transcript (`Q3.read-only`, `Q3.refusals`, `Q3.ui-read-only`). An import survives a restart and can itself be handed off (`Q3.restart`, `Q3.handoff-after`). REAL: a real claude session and a real pi session, each created outside Loom in a scratch repository, imported, continued from Loom; the CLI's own record for that id grew with Loom's message and no other session file appeared (`Q3.real.R20`, `Q3.real.R21`). This closes phase 1's deferred `M10.import-session`.
- **Q4 · Prompt library and merge-blocking todos.** Saved prompts (name, body, optional one-line description), global and per project, kept across a restart (`Q4.prompts`). Both composers have a library button and Cmd+P opens a fuzzy picker (instantly from the keyboard); arrow keys and Enter choose; the prompt is inserted into the composer it was opened from and nothing is sent; prompts are added, edited and deleted in the picker and in Settings > Prompts (`Q4.fuzzy`, `Q4.ui-picker`, `Q4.ui-manage`). The project's todo list sits with the library in the Context tab: text, a done checkbox, a "blocks merge" flag (`Q4.todos`, `Q4.todo-logic`). The guarded merge refuses while any blocking todo is unchecked and names the blockers, the base branch untouched; the Review page lists them with their checkboxes, and checking the last one enables the same Merge button (`Q4.merge-guard`, `Q4.non-blocking`, `Q4.ui-guard`). The guard is in the hub's merge path, so a fan-out's "Pick as winner" is held by it too (`Q4.pick-guard`). "Make todo" on a diff comment moves it to the list with its `file:line` reference (`Q4.comment-todo`, `Q4.ui-make-todo`). The coordinator can propose todos; they exist only once accepted (`Q4.suggest`, `Q4.ui-suggest`).
- **Q5 · Project icons and the notification path.** Each project carries an icon from a built-in set of ten, all drawn by the app (the letter-mark as a dot matrix in six colors, four Bayer dither tiles), chosen in Settings > General, stored and validated by the hub, shown in the sidebar and the Overview (`Q5.icon-set`, `Q5.icon-drawing`, `Q5.icon-hub`, `Q5.ui-icons`). This closes phase 1's deferred `M7.project-icon`. Settings has "Send test notification", which posts one labelled test whatever the window focus and says in place what happened or that this build cannot post (`Q5.ui-test-notification`); what posts for real is unchanged (`Q5.notify-policy`) except that a usage-limit park now says "parked" and when it resumes (`Q5.park-notice`). Delivery itself is still yours to allow (`M9.notify-delivery`, DEFERRED).

The load-bearing rules of the earlier phases were left as they were and are still in the ladder: the 2-worker ceiling outside a fan-out (`M4.cap`, `M4.review-slots`), dispatch idempotency (`M3.idempotency`, `M4.review-sending`, `M4.uncertain-dispatch`), the serialized spawns, no text glyphs as visuals (`P1.no-text-glyph-visuals`) and cumulative-delta usage accounting (`M7.usage-unit`, `M3.follow-up`).

## Phase 3 scorecard

The final run (2026-11-29T19:41:17-0800) re-ran every check, including all the real-CLI ones (nothing carried). The whole
ladder, phases 1 and 2 included, is in the first scorecard of this file: PASS 272 · FAIL 0 · BLOCKED 2 ·
DEFERRED 1. Phase 3's own checks: PASS 103 · FAIL 0 · BLOCKED 0 · DEFERRED 0. After the scorecards were written from that run,
`M10.report` was run once more by itself against the finished report (`LOOM_ONLY='^M10\.report$' scripts/verify.sh all`).

<!-- PHASE3-SCORECARD:BEGIN -->
Phase 3 checks only (Q1-Q5), from the same run of `evidence/all/verify.json` (2026-11-30T16:17:19-0800, real-CLI checks on): **PASS 103 · FAIL 0 · BLOCKED 0 · DEFERRED 0**.

| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |
|---|---|---|---|---|---|
| U1 Phase 3 · Same-thread provider handoff | 24 | 24 | 0 | 0 | 0 |
| U2 Phase 3 · Fan-out compare | 21 | 21 | 0 | 0 | 0 |
| U3 Phase 3 · Session import | 24 | 24 | 0 | 0 | 0 |
| U4 Phase 3 · Prompt library and merge-blocking todos | 22 | 22 | 0 | 0 | 0 |
| U5 Phase 3 · Project icons and notification path | 12 | 12 | 0 | 0 | 0 |

| Check | Feature | Result | Detail |
|---|---|---|---|
| `Q1.both-ways` A claude thread continues on pi and a pi thread continues on claude, in place: same id, worktree, branch and checkpoints, a new provider session recorded as a segment, the trail claude then pi | U1 | **PASS** |  |
| `Q1.packet` What the new provider is actually sent: the packet with the project instructions, the four summary parts and the last 10 turns verbatim (not the 11th-oldest), on its first message; a handoff alone spends nothing | U1 | **PASS** |  |
| `Q1.summary-oneshot` The summary is written by exactly one stripped one-shot on the receiving provider (no tools, no session; schema output on claude), never by a conversational session | U1 | **PASS** |  |
| `Q1.fallback` A summary call that fails or answers with no usable summary does not stop the handoff: the packet is assembled from the thread record and says so, in the packet and in the event | U1 | **PASS** |  |
| `Q1.parked` A parked thread's handoff clears the park and runs the pending turn on the new provider in one app-written message, with zero further writes to the parked provider's session (counted) | U1 | **PASS** |  |
| `Q1.refusals` A handoff is refused in words while a turn runs, while one is being prepared, and onto the provider it is already on; messages written during preparation go to the new provider | U1 | **PASS** |  |
| `Q1.quit` A handoff cut off by a quit (or a crash) leaves the thread on its old provider, says so, and never sends what was written meanwhile | U1 | **PASS** |  |
| `Q1.git-level` Checkpoints, the diff and diff comments work across a handoff: a pre-handoff checkpoint reverts files after it, and comments reach the new provider | U1 | **PASS** |  |
| `Q1.chat-revert` A chat revert across a handoff goes back to the earlier provider's session when it is that point in time, otherwise a fresh session on the current provider; no packet either way | U1 | **PASS** |  |
| `Q1.usage` Usage rows are attributed to the right provider (the summary call to the receiving one) and the cost checkpoint restarts with the new session | U1 | **PASS** |  |
| `Q1.suggest` The coordinator's suggest_handoff only produces a card (dismissable; accepting it is the ordinary handoff), and its thread table shows each thread's provider | U1 | **PASS** |  |
| `Q1.ui-menu` UI: Continue on pi from the thread menu; the event card with its Show packet disclosure; the strip says 'Fix tests handed off from claude to pi'; the header shows 'claude, then pi' | U1 | **PASS** |  |
| `Q1.ui-parked` UI: a parked thread offers Continue on pi beside Resume now, and pressing it runs the pending turn on pi | U1 | **PASS** |  |
| `Q1.ui-unavailable` UI: with pi missing the control is disabled and the reason is written beside it (and in the menu) | U1 | **PASS** |  |
| `Q1.ui-suggestion` UI: the coordinator's suggestion card with Continue and Dismiss | U1 | **PASS** |  |
| `Q1.packet-unit` Packet assembly: last 10 turns verbatim, messages never sent left out, long messages cut with a pointer, summary parsed from schema / fence / bare object, models and efforts translated | U1 | **PASS** |  |
| `Q1.scene.handoff-packet` Scene: a thread handed off from claude to pi with its packet open and the trail in the header | U1 | **PASS** |  |
| `Q1.scene.handoff-preparing` Scene: a handoff being prepared (dither field and words) | U1 | **PASS** |  |
| `Q1.scene.parked-handoff` Scene: a parked thread offering Continue on pi beside Resume now | U1 | **PASS** |  |
| `Q1.scene.handoff-unavailable` Scene: the handoff control disabled with its reason when pi is missing | U1 | **PASS** |  |
| `Q1.scene.handoff-suggestion` Scene: the coordinator's handoff suggestion card | U1 | **PASS** |  |
| `Q1.real.R17` REAL: a real claude thread told a code word continues on real pi, which answers the code word from the packet alone | U1 | **PASS** | a thread told ORCHID-84032 on claude was handed off to pi (a summary written by the receiving provider's one-shot); the fresh pi session answered "ORCHID-84032 Answered the code-word question without using …"; usage rows by provider: claude 1, pi 2 |
| `Q1.real.R18` REAL: a real pi thread told a code word continues on real claude, which answers the code word from the packet alone | U1 | **PASS** | a thread told ORCHID-84040 on pi was handed off to claude (a summary written by the receiving provider's one-shot); the fresh claude session answered "ORCHID-84040 ORCHID-84040"; usage rows by provider: pi 1, claude 2 |
| `Q1.windowed` Windowed screenshot of the handoff event with its packet open is in evidence/phase3/windowed (recorded; not re-run here) | U1 | **PASS** |  |
| `Q2.fan-out` A fan-out of 3 starts three code threads with distinct outcomes (different files, different summaries, one with uncommitted and untracked work), each in its own worktree, one card in the conversation, nothing written to the main checkout | U2 | **PASS** |  |
| `Q2.pinned-base` Every attempt forks from the one commit pinned when the group is created, even when the base branch moves before the last attempt is prepared | U2 | **PASS** |  |
| `Q2.ceiling` Ceiling, counted at every step: members of an active group may run while fewer than 4 run; a non-member queued during the fan-out waits until fewer than 2 run; after the group ends the ceiling is 2 again for its former members too | U2 | **PASS** |  |
| `Q2.ceiling-two-projects` Two projects' active fan-outs share one ceiling of 4: exceptions never stack past 4 | U2 | **PASS** |  |
| `Q2.ceiling-unit` The ceiling rule as a pure function: 2 for everyone, 4 only for members of an active group, never more | U2 | **PASS** |  |
| `Q2.compare` Compare data per candidate (diff stat, files, final summary, elapsed time in turns, cost from its usage rows, state) matches what each candidate actually did | U2 | **PASS** |  |
| `Q2.refusals` A fan-out is refused in words for a count outside 2..4, a project without a repository, a repository with worktrees off, and while another group is active in the project | U2 | **PASS** |  |
| `Q2.pick` Picking a winner merges exactly that candidate through the guarded merge (Hub::merge), and only then archives the others | U2 | **PASS** |  |
| `Q2.archive-lossless` Archived candidates keep branch, transcript, checkpoints (an archive checkpoint with its own ref) and comments, lose their worktree, refuse messages and merges in words, and reopen as normal threads with exactly their files, uncommitted and untracked included | U2 | **PASS** |  |
| `Q2.blocked` A pick the guarded merge refuses (uncommitted winner), blocks (dirty main checkout) or that conflicts archives nothing, leaves the group active and says why | U2 | **PASS** |  |
| `Q2.recovery` A quit mid fan-out leaves the group whole and active (the exception still holds); a quit between merge and archive, or mid-archive, is finished at the next launch; a reopened loser is never archived again | U2 | **PASS** |  |
| `Q2.suggest` The coordinator's suggest_fanout only produces a card (count brought into 2..4, unknown repository refused); starting it is the ordinary FanOut and marks the card | U2 | **PASS** |  |
| `Q2.ui-flow` UI: the Fan out dialog (prompt, 3 preselected, ceiling line, dirty-checkout line), the group in the Overview, the compare cards and their contents, a candidate's full diff with a comment on a line and Back to the comparison, picking a winner, an archived candidate and its Reopen | U2 | **PASS** |  |
| `Q2.ui-suggestion` UI: the coordinator's fan-out suggestion card with Fan out and Dismiss | U2 | **PASS** |  |
| `Q2.scene.compare` Scene: the compare view with three attempts in different states (finished, working, finished with uncommitted work) | U2 | **PASS** |  |
| `Q2.scene.fanout-dialog` Scene: the Fan out dialog with the ceiling and dirty-checkout lines | U2 | **PASS** |  |
| `Q2.scene.compare-picked` Scene: a picked group: the winner merged, two attempts archived with Reopen | U2 | **PASS** |  |
| `Q2.scene.fanout-overview` Scene: the fan-out in the Overview and its card in the conversation | U2 | **PASS** |  |
| `Q2.scene.fanout-suggestion` Scene: the coordinator's fan-out suggestion card | U2 | **PASS** |  |
| `Q2.real.R19` REAL: a real fan-out of 2 on a trivial task: both from one pinned commit, both compared, one picked and merged, the other archived and reopened with its files | U2 | **PASS** | 2 attempts from 89fd353: t-0001 ReadyForReview +1 commit(s), t-0002 ReadyForReview +1 commit(s); compared [t-0001: +1 -0 ["greeting.txt"] 7s $0.01; t-0002: +1 -0 ["greeting.txt"] 5s $0.01]; picked t-0001, merged into main; t-0002 archived (worktree removed, branch loom/smoke/t-0002-greeting-2-of-2 k |
| `Q2.windowed` Windowed screenshot of the fan-out compare view is in evidence/phase3/windowed (recorded; not re-run here) | U2 | **PASS** |  |
| `Q3.engine-list` Both CLI stores are listed from fixture directories in their real formats: newest first, first-prompt preview, last active, cwd; other folders and look-alike siblings left out; a subfolder and a linked worktree included; bookkeeping-only, empty, torn and sidechain records tolerated | U3 | **PASS** |  |
| `Q3.engine-parse` A stored claude or pi session parses into Loom's item kinds (user, assistant, tool with its result), with the cumulative cost a resume continues from | U3 | **PASS** |  |
| `Q3.engine-unit` Store folder names match the real CLIs', ISO times parse, containment is by path component, CLI noise is not a prompt | U3 | **PASS** |  |
| `Q3.fake-store` The fake CLI writes claude- and pi-format records when a store is named (never the real ones) and resumes a record it never ran | U3 | **PASS** |  |
| `Q3.list` The project's import list: this project's repositories only (folder, subfolder, linked worktree), newest first, with place, 'differs from the project folder', provider and kind; sessions Loom already holds (its own threads', imported ones) are left out | U3 | **PASS** |  |
| `Q3.bind` Importing binds a thread to the native id (resume on first spawn, the session's own folder, origin import) and sends nothing; the transcript renders from the record | U3 | **PASS** |  |
| `Q3.true-resume` The next message resumes that same session (--resume <id>, no --name, the session's third message): the record for that id grows with Loom's message and no new session file appears | U3 | **PASS** |  |
| `Q3.usage-baseline` The first usage row after an import is the new turn's cost only; the session's earlier spend is the baseline, never booked (claude and pi) | U3 | **PASS** |  |
| `Q3.checkpoints` Checkpoints start at the import (chat only; no file snapshot in a folder Loom did not create, said in place), then each Loom-run turn | U3 | **PASS** |  |
| `Q3.worktree` A session in a linked worktree runs there, is reviewable against the base from the merge base, gets no Loom refs, and survives a project delete with 'remove worktrees' | U3 | **PASS** |  |
| `Q3.pi-resume` pi sessions import as resumable: the thread continues the record by file (--session <file>), which grows; no new file | U3 | **PASS** |  |
| `Q3.read-only` A session whose folder is gone imports read-only: sends and handoffs are refused in words; Continue as new thread starts a fresh ordinary thread whose first message carries a Q1 packet from the imported transcript | U3 | **PASS** |  |
| `Q3.restart` An import survives a relaunch (nothing sent) and resumes the same session afterwards | U3 | **PASS** |  |
| `Q3.handoff-after` An imported thread can be handed off (Q1): the imported session becomes the first segment, the new provider gets its own session and the packet | U3 | **PASS** |  |
| `Q3.refusals` A file outside the provider's store, or a session outside the project's repositories, is not imported, in words | U3 | **PASS** |  |
| `Q3.ui-list` UI: Import session from the Overview; rows newest first with preview, last active, directory, 'differs from the project folder', provider and the kind in words; one sentence per row to VoiceOver | U3 | **PASS** |  |
| `Q3.ui-import` UI: importing opens the thread with its imported transcript and where it works; a turn from its composer resumes the session | U3 | **PASS** |  |
| `Q3.ui-read-only` UI: a read-only import says why, its composer is disabled, and Continue as new thread starts the new thread | U3 | **PASS** |  |
| `Q3.scene.import-list` Scene: the import list with claude and pi, same and different folders, resumable and read-only | U3 | **PASS** |  |
| `Q3.scene.import-thread` Scene: an imported thread with its imported transcript and Loom's first turn | U3 | **PASS** |  |
| `Q3.scene.import-readonly` Scene: a read-only import with Continue as new thread | U3 | **PASS** |  |
| `Q3.real.R20` REAL: a real claude session made in a scratch repository is imported; a turn from Loom recalls its code word; the CLI's record for that id grew with Loom's message; no other session file appeared | U3 | **PASS** | a real claude session 7df5f6f6-9e28-4280-b85d-5c1d4da96a08 told MAGNOLIA-84142 in /Volumes/Mini-External/Development/Builds/loom/scratch/smoke-real/r20/demo was imported as t-0001 (native id = the session's); a Loom turn resumed it and answered "MAGNOLIA-84142 MAGNOLIA-84142"; the record grew 25 ->  |
| `Q3.real.R21` REAL: the same for a real pi session (pi resumes by file) | U3 | **PASS** | a real pi session 01a22ef5-2bdd-72cb-b2a4-8772c5716535 told MAGNOLIA-84149 in /Volumes/Mini-External/Development/Builds/loom/scratch/smoke-real/r21/demo was imported as t-0001 (native id = the session's); a Loom turn resumed it and answered "MAGNOLIA-84149 MAGNOLIA-84149"; the record grew 6 -> 9 lin |
| `Q3.windowed` Windowed screenshot of the import list is in evidence/phase3/windowed (recorded; not re-run here) | U3 | **PASS** |  |
| `Q4.fuzzy` Fuzzy matcher: every query word is an ordered subsequence of the name, description or body (ignoring case, not too spread out); contiguous, word-start and name matches rank first, project prompts win ties | U4 | **PASS** |  |
| `Q4.todo-logic` Todos: only unchecked blocking todos refuse, the refusal names each one; a comment's todo keeps its file:line reference (ranges, removed lines); one-line bounded text; count sentence | U4 | **PASS** |  |
| `Q4.prompts` Hub: prompts are saved, edited and deleted, globally (LOOM_HOME/prompts.json) and per project, ids never reused, and they survive a restart; nothing reaches the CLI | U4 | **PASS** |  |
| `Q4.todos` Hub: todos are added, checked, flagged, edited and deleted (projects/<slug>/todos.json) and survive a restart | U4 | **PASS** |  |
| `Q4.merge-guard` Hub: a merge with an unchecked blocking todo is refused in the hub's merge path, the refusal names the blocker, the base branch is untouched; after the check-off the same merge goes through | U4 | **PASS** |  |
| `Q4.non-blocking` Hub: an unchecked todo that does not block (and a checked blocking one) refuses nothing | U4 | **PASS** |  |
| `Q4.comment-todo` Hub: Make todo on a diff comment turns it into a todo that keeps its file:line reference (single line, range, removed line, removed range) and survives a restart | U4 | **PASS** |  |
| `Q4.suggest` Hub: the coordinator's suggest_todos only shows a card; todos exist only for the items accepted (one, then the rest); a dismissed card adds nothing | U4 | **PASS** |  |
| `Q4.ui-picker` UI: the picker opens by button (popover entrance) and by Cmd+P (instant) from both composers; fuzzy filtering, Up/Down and Enter; the chosen prompt lands in the composer it was opened from and the fake CLI receives nothing | U4 | **PASS** |  |
| `Q4.ui-manage` UI: prompts are added, edited (including a move to every project) and deleted in the picker and in Settings > Prompts | U4 | **PASS** |  |
| `Q4.ui-guard` UI: the todo list lives in the Context tab; Review refuses the merge naming the blocker, with its checkbox; checking it there enables the same Merge button, which merges | U4 | **PASS** |  |
| `Q4.ui-make-todo` UI: Make todo on a comment card moves it to the todo list with its file:line reference, shown in the Context tab | U4 | **PASS** |  |
| `Q4.ui-suggest` UI: the suggested-todos card; Accept adds that one todo, Dismiss adds nothing more | U4 | **PASS** |  |
| `Q4.no-text-glyph-visuals` Hard rule holds with the new picker, todo list and cards: no text glyphs as visuals | U4 | **PASS** |  |
| `Q4.scene.prompt-picker` Scene: the prompt picker over the coordinator composer with a filter typed | U4 | **PASS** |  |
| `Q4.scene.prompt-picker-thread` Scene: the prompt picker over a thread's composer | U4 | **PASS** |  |
| `Q4.scene.review-blocked` Scene: Review with the merge refused by two blocking todos, named, with their checkboxes | U4 | **PASS** |  |
| `Q4.scene.context-todos` Scene: the Context tab with the todo list (a todo from a comment shows its reference) | U4 | **PASS** |  |
| `Q4.scene.settings-prompts` Scene: Settings > Prompts with both libraries and a prompt being edited | U4 | **PASS** |  |
| `Q4.scene.todo-suggestions` Scene: the coordinator's suggested-todos card, one accepted | U4 | **PASS** |  |
| `Q4.pick-guard` Integration with fan-out: an unchecked blocking todo refuses Pick as winner too (it is a merge), the compare card says so beforehand, the refusal names the todo, nothing is archived, and the same pick goes through after the check-off | U4 | **PASS** |  |
| `Q4.windowed` Windowed screenshots of the prompt picker and of a merge refused by a blocking todo are in evidence/phase3/windowed (recorded; not re-run here) | U4 | **PASS** |  |
| `Q5.icon-set` Icon set: ten built-in icons (letter-mark in six colors, four dither tiles), unique ids with spoken names; an empty or unknown id resolves to the default letter-mark; the hub stores only known ids; the letter is the name's first letter or digit (accents folded, other scripts draw Loom's woven mark) | U5 | **PASS** |  |
| `Q5.icon-drawing` Icons are drawn, not typed: every letter and digit has a distinct 5x7 dot matrix, every id has a look, the four dither tiles differ in structure and density at sidebar size (R5.19: was distinct Bayer patterns), the letter-marks keep their hues | U5 | **PASS** |  |
| `Q5.icon-hub` Hub: UpdateProject stores a chosen icon in project.json, refuses an unknown id (falls back to the default), leaves it alone on other edits, and the restarted hub reports it; nothing reaches the CLI | U5 | **PASS** |  |
| `Q5.ui-icons` UI: a new project shows the default letter-mark in its sidebar row and the Overview; the Settings picker offers every icon as a named radio; choosing a teal letter-mark, then a dither tile, shows in the sidebar and the Overview without changing the row height, and survives a relaunch | U5 | **PASS** |  |
| `Q5.ui-test-notification` UI: Send test notification posts one labelled test through the poster seam even with Loom in front; unbundled (the real path in this test binary) and unavailable it says so in words and posts nothing; a real park posts only when Loom is not in front, an ordinary turn does not | U5 | **PASS** |  |
| `Q5.park-notice` Hub: a thread parked on a usage limit notifies as thread_parked saying 'Parked on a usage limit' with when Loom resumes it, or that it is manual-resume only (no reset reported; auto-resume off), never as needs-input | U5 | **PASS** |  |
| `Q5.notify-policy` The per-project notification policy test still passes unchanged (default / every turn / off) | U5 | **PASS** |  |
| `Q5.no-text-glyph-visuals` Hard rule holds with the icons and the picker: no text glyphs as visuals (the letter-mark is a dot matrix drawn as geometry) | U5 | **PASS** |  |
| `Q5.scene.settings-icon` Scene: the icon picker in Settings > General with every built-in icon and one chosen | U5 | **PASS** |  |
| `Q5.scene.sidebar-icons` Scene: the sidebar with projects carrying different icons (the default included) beside the selected, working, waiting and unread row states | U5 | **PASS** |  |
| `Q5.scene.settings-notify` Scene: Settings with the Send test notification button and what it says when notifications are unavailable | U5 | **PASS** |  |
| `Q5.windowed` Windowed screenshot of the project icon picker is in evidence/phase3/windowed (recorded; not re-run here) | U5 | **PASS** |  |
<!-- PHASE3-SCORECARD:END -->

## Blocked or deferred after phase 3, and why

- **`M7.limit-real` and `P2.limit-real` BLOCKED**, as before: a real usage-limit stop cannot be provoked without exhausting your plan, and the brief rules that out. The parked-thread handoff of Q1 is therefore also proved against the fake CLI only (`Q1.parked`).
- **`M9.notify-delivery` DEFERRED**: no notification was delivered and the macOS permission prompt was never raised; pressing "Send test notification" in the bundled app is what raises it, on your timing.

Nothing new is blocked or deferred in phase 3, and two of phase 1's three deferred rows are closed (`M7.project-icon`, `M10.import-session`).

## What phase 3 found, and fixed

1. **Hub tests that asserted an event had "already arrived".** The hub persists first and tells the UI a moment later. Tests that waited on disk state and then asserted on the events collected so far could lose that race on a busy machine: it failed once each in a Q1 test, a Q3 test and one phase-2 checkpoint test, always passing alone. Every such positive assertion in the phase-2 and phase-3 hub tests is now a wait on the same condition; one UI test had the same shape and was fixed the same way.
2. **A row of an earlier milestone could not be closed by a later one.** A milestone run carries earlier milestones' real-check verdicts from their own evidence, so `M10.import-session` kept its old "not built" text after Q3 built it. `scripts/verify.py` has a new `alias` check kind: the row takes the verdict of `Q3.real.R20` in the same run.
3. **The thread header was overfull once a thread had a provider trail** (found in the scene renders, not by a test): the id, model and place were squeezed to "t…". The trail has its own line.
4. **claude 2.1.326 keeps its cost counter across `--resume`** (measured for Q3, recorded in the session's own record). Loom's cumulative-delta accounting already handled that for its own threads; for an imported session the baseline is now read from the record so earlier spend is never booked to Loom.

## Known gaps in phase 3 that are not checks

- **The handoff out of a parked thread was not run against a real limit** (see above). Its two real checks hand off idle threads.
- **A handoff, a fan-out and an import were each run for real once per direction or kind**, on haiku, on trivial tasks. Long conversations (a packet with a large summary input), four-way fan-outs and very large session records were exercised only against the fake CLI and fixtures.
- **Archiving does not keep gitignored files.** Checkpoints never held them; the archive note names them. Everything else is verified against the final checkpoint before a worktree is removed.
- **An imported session resumes on the project's thread model**, not necessarily the model it was started on, and Loom's thread brief is appended for the resumed process.
- **The coordinator is not shown the todo list**; it can propose todos but may repeat ones that exist.
- **No confirmation on deleting a prompt or a todo.**
- **Permission state for notifications is not shown**: the library cannot read it without raising the prompt.
- **The windowed screenshots are fixture scenes** in the release binary (`evidence/phase3/windowed/README.md`), as in phase 2. Live behaviour is what the driven tests and real checks cover.
- **Visual review is the orchestrator's** (`evidence/visual-review.json` says which renders were opened, in which theme); the workers also looked at their own scenes.
- **One probe exceeded the per-call cap**: while measuring how a resumed claude session reports cost, a worker ran the real CLI directly from a shell (about $0.82 over two turns; the budget flag did not stop it). Every check in the ladder runs through `loomctl` on haiku at low effort with the cap.

## Evidence for phase 3

- `evidence/q1` … `evidence/q5`: `scorecard.md`, `verify.json`, `logs/`, `scenes/` for each milestone run, and `evidence/all` for the final full run.
- `evidence/phase3/windowed/`: the handoff event with its packet, the fan-out compare view, the import list, the prompt picker, a merge refused by a blocking todo, and the project icon picker, captured from the rebuilt Loom.app's window, with a README saying how.
- `docs/design/PHASE3-tier2.md`: the brief and the architecture each milestone was built to.
- Tags `q1` … `q5` on `phase3/tier2`.

## How to check phase 3

```sh
cd ~/Developer/Worktrees/loom/phase3-tier2
scripts/verify.sh q5                 # the ladder up to Q5; earlier milestones' real-CLI verdicts are carried and labelled
scripts/verify.sh all                # everything; real-CLI verdicts carried from the last full real run
LOOM_REAL=1 scripts/verify.sh all    # reruns every real-CLI check (haiku, low effort, capped)
python3 scripts/scorecard.py --check # the three scorecards in this file match evidence/all/verify.json
```

# Phase 4: design critique fixes

On 2026-11-30 Derek commissioned a harsh design critique of the shipped app and directed that
every finding be addressed. Phase 4 is that work: a ladder R1-R6 on branch `phase4/polish`,
tags `r1` … `r6`, on top of phase 3. Nothing here is merged to `main`. How the work was
organised (Fable as orchestrator and reviewer, each milestone implemented by an Opus worker,
one at a time), the review verdict on each milestone, the numbered decisions and the tooltip
inventory are in [STATUS-phases-1-4.md](STATUS-phases-1-4.md). The design each milestone was built to is
[docs/design/PHASE4-polish.md](docs/design/PHASE4-polish.md).

The critique's verdict was that the screens "spend their budget saying the same thing three
times while cutting off the things worth reading", and that the fix is subtraction. That is
what this phase is: one live decision instead of two, one sentence instead of three, one
truncation component instead of several, one Enter rule per composer, one Revert control per
checkpoint, one save model, seven state names instead of eight.

## What phase 4 changed

Each line names the checks that prove it.

- **R1 · Truth on the surface.** A thread's permission request has one live card, in the thread panel, drawn differently in kind (the raised surface and a solid warning rule); the coordinator conversation shows a read-only mirror line that opens the thread, with no Allow or Deny anywhere else (`R1.perm-one-card`, `R1.perm-two-requests`, `R1.perm-live-look`, `R1.perm-mirror-tracks`). On the compare page one prediction of a refused pick drives both the reason and the button: "Pick as winner" is disabled with the cause directly above it whenever the merge would refuse (uncommitted changes, blocking todos, still working), cards size to their content, and each carries a one-line diff summary (`R1.pick-refusal-unit`, `R1.compare-honest`, `R1.compare-shape`, `R1.compare-todos`, `R1.pick-follows-prediction`, `R1.compare-sizes`, `R1.diff-summary-unit`). The activity strip fits whole segments in priority order (waiting on you, parked, working, coordinator, queued) and replaces what does not fit with one "+N more" that opens the Overview; no text is cut at 1280 or at 900, and the strip's dither field draws coarse density blocks instead of a texture that read as a QR code (`R1.strip-fit-unit`, `R1.strip-1280`, `R1.strip-900`, `R1.strip-no-cut`, `R1.strip-field-blocks`).
- **R2 · Text integrity.** One truncation component with exactly three modes: middle for values that differ at the end, end for previews, wrap for identity text in its own surface; a truncated value's tooltip is its whole value, shown only while it is cut; a lint with an empty allowlist keeps every text cut going through it (`R2.trunc-unit`, `R2.lint`, `R2.middle-mode`, `R2.end-mode`, `R2.wrap-mode`). Paths read relative to the project root in tool rows, the import list and context chips, with the home folder as `~` outside every root; a permission card stays verbatim (`R2.paths-thread`, `R2.paths-import`). The thread header is the title on up to two lines, then "t-0002 · opus · branch" on its own row with the branch cut in the middle (`R2.header-meta`). Context chips in the New project dialog are capped and keep their remove control whole (`R2.chips`, `R2.chips-scene`). Every counted phrase goes through one helper, with generated tests at 0, 1, 2 and 100 (`R2.counts-unit`, `R2.counts-strip`, `R2.counts-ui`, `R2.group-header`).
- **R3 · Say it once.** The strip is the one activity surface: in the thinking state "Coordinator is thinking…" is on screen once; the sidebar row shows the project's goal on two lines with no busy mark, and the conversation has no status line or dither field of its own (`R3.thinking-once`, `R3.ui-once`, `R3.strip-thinking`, `R3.sidebar-goal`, `R3.ui-sidebar-wrap` and the re-pointed `P1.ui-strip`). Conversation thread cards are dispatch records (title, id, what was asked) with live state in the rail only (`R3.dispatch-card`, `R3.fanout-record`). The handoff card is titled "Handoff packet" with a "From claude to pi · written by pi (haiku), one call, no tools" subline, and the packet itself no longer opens with a heading that repeats the thread's name (`R3.handoff-unit`, `R3.handoff-card`, `R3.handoff-card-shown`, `R3.handoff-continued`).
- **R4 · Interaction rules.** Each composer's send control is a labelled button that says what Enter does in the composer's current state (Send, Queue, Steer), with the modifiers in its tooltip; both hint paragraphs are gone; mid-turn the coordinator shows Stop beside Queue; a unit test walks every state and checks the label against the mode that is sent (`R4.send-unit`, `R4.blocked-unit`, `R4.ui-send`, `R4.composers-idle`, `R4.composers-midturn`, `R4.composer-fits-900`, `R4.readonly-card` and the re-pointed `P3.*`). Each checkpoint has one Revert control opening a menu (files, chat, both; "both" in the warning colour), the Start checkpoint has none, and the outside-changes banner is one sentence with Details (`R4.checkpoints-four`, `R4.checkpoints-menu`, `R4.checkpoints-details`, `R4.ui-revert-menu` and the re-pointed `P4.ui-checkpoints`). Every icon-only control has a tooltip in one house look, kept by a lint; the inventory is in STATUS.md (`R4.tooltip-lint`, `R4.tooltips-main`, `R4.tooltips-thread`, `R4.tooltips-cards`, `R4.ui-tooltip-timing`). The prompt picker is attached to the composer that summoned it, at its width (`R4.picker-anchored`, `R4.ui-picker`). `MATERIALIZE` is 0.5 s (`R4.materialize`).
- **R5 · Language, settings, icons, light.** Seven user-facing states with four dot colours: Waiting on you, Ready for review, Parked on limit, Working, Queued, Merging, Done. It is a display mapping (`DisplayState` in `loom-core`) shared by the app and the coordinator's prompt; the engine's states and everything on disk are unchanged, and a lint keeps "Landing" and "Idle" out of UI strings (`R5.display-unit`, `R5.prompt-states`, `R5.state-names-lint`, `R5.overview-states`, `R5.ui-overview-groups`). Settings saves as you go: fields commit on blur or Enter with an inline "Saved", Escape restores, there is no Save button, and the copy says what you decide (`R5.ui-settings`, `R5.settings-general`). The four dither tiles are redrawn to differ in structure at sidebar size, held by a pairwise test, and the letter-mark colours are muted toward the accent (`R5.tiles-pairwise`, `R5.letter-colours`, `R5.sidebar-icons`). The light theme is measured against dark: text tiers, pane separation and card borders meet or beat dark's numbers (`R5.light-theme`). The merge-refused banner spans the content width, every todo row has one shape, and each blocker is named once (`R5.banner`, `R5.banner-says-once`).
- **R6 · Space and navigation.** The thread panel opens at 440 points (minimum 384): its prose measures 57 to 61 characters per line at the standard window, and when the window narrows the coordinator pane yields first, then the rail, then the sidebar (`R6.rail-unit`, `R6.chars-per-line`, `R6.yield-order`). An inline code span wraps whole instead of splitting across lines, in the thread and in the conversation (`R6.prose-unit`, `R6.code-whole`, `R6.code-whole-scene`). At the app's minimum window, 900x560, a tree check over fifteen scenes finds nothing crossing its container (`R6.no-overflow-900`, `R6.composer-900`). A project with no threads opens with the right rail hidden and the conversation using the width; the toolbar toggle still opens it, and the project's first thread brings it back unless you closed it by hand (`R6.rail-empty`, `R6.rail-empty-opened`, `R6.ui-rail`). Compare, Review and Settings share one content header (Back, the title, the surface's own actions) under the standard titlebar row, so nothing sits beside the traffic lights on any surface (`R6.chrome`, `R6.chrome-scenes`).

The load-bearing rules of the earlier phases were left as they were and are still in the ladder: the 2-worker ceiling outside a fan-out, dispatch idempotency, persist-first, the serialized spawns, no text glyphs as visuals, and the motion tokens (only `MATERIALIZE` changed; two tooltip timings were added).

## Phase 4 scorecard

The final run (2026-11-30T16:17:19-0800) re-ran every check, including all the real-CLI ones (nothing carried). The whole
ladder, phases 1 to 3 included, is in the first scorecard of this file: PASS 402 · FAIL 0 · BLOCKED 2 ·
DEFERRED 1. The checks of phases 1 to 3 alone: PASS 272 · FAIL 0 · BLOCKED 2 · DEFERRED 1
(the 272 baseline, intact). Phase 4's own checks: PASS 130 · FAIL 0 · BLOCKED 0 · DEFERRED 0.
After the scorecards were written from that run, `M10.report` was run once more by itself against the finished
report (`LOOM_ONLY='^M10\.report$' scripts/verify.sh all`), and `scripts/scorecard.py --check` passes.

<!-- PHASE4-SCORECARD:BEGIN -->
Phase 4 checks only (R1-R6), from the same run of `evidence/all/verify.json` (2026-11-30T16:17:19-0800, real-CLI checks on): **PASS 130 · FAIL 0 · BLOCKED 0 · DEFERRED 0**.

| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |
|---|---|---|---|---|---|
| V1 Phase 4 · Truth on the surface | 23 | 23 | 0 | 0 | 0 |
| V2 Phase 4 · Text integrity | 20 | 20 | 0 | 0 | 0 |
| V3 Phase 4 · Say it once | 19 | 19 | 0 | 0 | 0 |
| V4 Phase 4 · Interaction rules | 30 | 30 | 0 | 0 | 0 |
| V5 Phase 4 · Language, settings, icons, light | 17 | 17 | 0 | 0 | 0 |
| V6 Phase 4 · Space and navigation | 21 | 21 | 0 | 0 | 0 |

| Check | Feature | Result | Detail |
|---|---|---|---|
| `R1.perm-one-card` One live permission card: with the thread open, perm:req-1:allow once, no cperm: key, the mirror line in the conversation, Allow once on screen once | V1 | **PASS** |  |
| `R1.perm-two-requests` Two open requests, one thread open: two mirror lines, one live card (the open thread's), no decision buttons for the other thread anywhere | V1 | **PASS** |  |
| `R1.perm-live-look` The live card differs in kind: the raised surface with its shadow and a solid warning rule on its leading edge; the mirror line is lighter (no fill, no shadow) | V1 | **PASS** |  |
| `R1.perm-mirror-tracks` UI: the mirror and the live card are one request: the mirror opens the thread, answering there closes both in the same update, a second request brings both back with its own id (fake CLI) | V1 | **PASS** |  |
| `R1.pick-refusal-unit` One refusal prediction (Option<reason>): still working, merging, the hub's block, uncommitted changes, blocking todos (counted, plural), the checkout blocker; a stale mid-turn block yields to the live state | V1 | **PASS** |  |
| `R1.diff-summary-unit` The card's one-line diff summary: count, then the file with the most lines changed and its +a -b; the count alone without per-file numbers | V1 | **PASS** |  |
| `R1.compare-honest` Compare, 3 attempts: the uncommitted and the working attempt have Pick disabled with the cause directly above it; the clean one is enabled with no reason line; a diff summary per card | V1 | **PASS** |  |
| `R1.compare-shape` Compare cards size to their content: no card taller than 1.4x the extent of its children (tree assertion) | V1 | **PASS** |  |
| `R1.compare-todos` Blocking todos refuse every pick and say so at the button ('2 blocking todos unchecked') | V1 | **PASS** |  |
| `R1.pick-follows-prediction` UI: an enabled Pick is only ever shown when the prediction is None, and the reason line exactly when it is not, as the candidate, the live state and the todos change | V1 | **PASS** |  |
| `R1.compare-sizes` UI: compare cards measured headless: height at most 1.4x their content, and each carries its diff summary | V1 | **PASS** |  |
| `R1.strip-fit-unit` The strip's pure priority fit: order (waiting, parked, stall, working, coordinator, queued), the waiting segment never drops, the summary counts what dropped, the exact-fit edge, a lone segment squeezed | V1 | **PASS** |  |
| `R1.strip-1280` Crowded strip at 1280: every segment and the summary lie inside strip-line; waiting on you is shown | V1 | **PASS** |  |
| `R1.strip-900` Crowded strip at 900x600: '+N more' present, every shown segment inside strip-line, waiting on you kept | V1 | **PASS** |  |
| `R1.strip-no-cut` UI: in the fitted strip no text is cut (text_cut) or reaches under the right-edge fade, at 1280 and 900; every segment is shown or counted | V1 | **PASS** |  |
| `R1.strip-field-blocks` At strip size the field draws coarse density blocks (a quarter of the cells, each at least two pitches): density reads, waiting is an even tone, same lit fraction as the dot field | V1 | **PASS** |  |
| `R1.no-text-glyph-visuals` Hard rule holds with the mirror line, the reason line and the strip summary | V1 | **PASS** |  |
| `R1.scene.permission-two` Scene: two open requests, one live card and two mirror lines | V1 | **PASS** |  |
| `R1.scene.compare-todos` Scene: compare with every kind of refused pick | V1 | **PASS** |  |
| `R1.scene.strip-crowded` Scene: the strip with seven segments at once | V1 | **PASS** |  |
| `R1.windowed.permission` Windowed screenshot of a pending permission with its buttons in exactly one place is in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R1.windowed.compare` Windowed screenshot of the 3-attempt compare with a refusal-predicted attempt disabled and its reason is in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R1.windowed.strip` Windowed screenshots of the crowded strip at standard width and at 900 px, dropped segments summarised and nothing cut, are in evidence/phase4/windowed (recorded; not re-run here) | V1 | **PASS** |  |
| `R2.trunc-unit` The one truncation component: exactly three modes; display_path makes a path relative to the deepest root holding it (a named root prefixes its name), abbreviates home to ~ outside every root, rewrites paths inside tool details and leaves the rest | V2 | **PASS** |  |
| `R2.lint` Lint: no .truncate*(), .max_lines( or clip( in crates/loom-app/src outside trunc.rs (empty allowlist) | V2 | **PASS** |  |
| `R2.middle-mode` UI: middle mode keeps head and tail (the header's 60-character branch, a deep tool path, a path outside the roots), the whole value as tooltip; the id and model never shrink | V2 | **PASS** |  |
| `R2.end-mode` UI: end mode cuts the long prompt description at the end with the whole text as tooltip; a preview that fits has no tooltip | V2 | **PASS** |  |
| `R2.wrap-mode` UI: wrap mode: the 90-character title occupies two lines in the thread header; longer still it stays at two lines, cut, with the tooltip; a short title is one line | V2 | **PASS** |  |
| `R2.chips` UI: context chips are at most their max width, cut the path in the middle with the whole path as tooltip, and keep the remove control whole and full size | V2 | **PASS** |  |
| `R2.header-meta` Thread header meta: t-0001 · opus · <branch>, the repository dropped, the branch middle-cut with its tooltip, the title in the header whole on two lines | V2 | **PASS** |  |
| `R2.paths-thread` Tool rows: a path in the worktree reads relative to it, one outside reads from ~, no /Users/you path on screen | V2 | **PASS** |  |
| `R2.paths-import` Import list: directories relative to the project root (~ outside it); an absolute path only in a folder-difference warning, middle-cut | V2 | **PASS** |  |
| `R2.chips-scene` New project dialog with long chips: every chip at most 420 pt wide, each remove control inside its chip | V2 | **PASS** |  |
| `R2.system-line-900` At 900x600 with a thread open, the conversation's system line ('Saved to memory: ...') wraps inside the column (failed before R2) | V2 | **PASS** |  |
| `R2.toolbar-title` At 900x600 the toolbar's project title is cut with the whole name as tooltip (R6: the scene's project has a long name, since the coordinator pane now keeps 316 pt at 900 and the short name fits) | V2 | **PASS** |  |
| `R2.group-header` Overview group headers: the count is its own element, the header reads as words ('Waiting on you, 1 thread') | V2 | **PASS** |  |
| `R2.counts-unit` One counting helper: plural, irregular plural and counted phrases read right at 0, 1, 2, 100 and past 999 | V2 | **PASS** |  |
| `R2.counts-strip` Strip counts at 0, 1, 2 and 100: waiting on you, the coordinator's 'waiting on n threads', queued messages | V2 | **PASS** |  |
| `R2.strip-whole-titles` The strip model passes thread titles whole (no character clipping); the view cuts them to the room there is | V2 | **PASS** |  |
| `R2.counts-ui` UI: generated counts 0, 1, 2 and 100 rendered: group headers (label, count element, words), the strip's waiting and coordinator counts, the checkpoint files-changed pill | V2 | **PASS** |  |
| `R2.no-text-glyph-visuals` Hard rule holds with the truncation component and the meta separators | V2 | **PASS** |  |
| `R2.scene.long-values` Scene: long values on every surface that cuts text (each truncation mode) | V2 | **PASS** |  |
| `R2.scene.long-values-dialog` Scene: the New project dialog with long context chips | V2 | **PASS** |  |
| `R3.thinking-once` Thinking state: 'Coordinator is thinking' is on screen exactly once (the strip); no conversation live row before text streams; the only dither field outside a thread panel is strip-field (the open thread's own status field stays) | V3 | **PASS** |  |
| `R3.strip-thinking` The phase 2 thinking scene says it once too: the sentence only in the strip, no conversation live row (P1.scene.strip-thinking's key list re-pointed from conv-stream) | V3 | **PASS** |  |
| `R3.sidebar-goal` Sidebar: a busy project's row shows its goal, never activity text or a busy mark; a project without a goal shows its open-thread count; Paused is a word beside the name with the goal kept; every project row has the same height | V3 | **PASS** |  |
| `R3.ui-once` UI: through a real run (fake CLI) the thinking sentence is on screen once, with no conversation live row and no second dither field, and the sidebar row keeps its line; the thread card that lands shows title, id and what was asked with no state or branch, the rail row carries the live state, one press opens the thread | V3 | **PASS** |  |
| `R3.ui-sidebar-wrap` UI: the sidebar goal wraps to two lines, cut past them with the whole goal as tooltip (none when it fits); rows of one height; the row is a list item with the name and goal as its name and Paused in its description; a press selects the project | V3 | **PASS** |  |
| `R3.dispatch-card` Conversation thread cards are dispatch records: thread-card:t-0002 shows no state label while thread:t-0002 in the rail carries Working; the card shows its id and what was asked | V3 | **PASS** |  |
| `R3.fanout-record` The conversation's fan-out card is the record plus Compare: no per-attempt live counts or dots (the rail has them) | V3 | **PASS** |  |
| `R3.handoff-card` The handoff card is titled 'Handoff packet' with the subline 'From claude to pi · written by pi (haiku), one call, no tools' (the thread's name is not repeated on the card) | V3 | **PASS** |  |
| `R3.handoff-continued` The 'Continued as a new thread' variant keeps its own wording in the same two-line shape | V3 | **PASS** |  |
| `R3.handoff-unit` The handoff event's author sentence reads back (written, assembled from the record, unrecognised), and the card's two lines are assembled from the event's fields, honest about a summary assembled from the record | V3 | **PASS** |  |
| `R3.no-text-glyph-visuals` Hard rule holds with the rebuilt project row and cards | V3 | **PASS** |  |
| `R3.lint` Truncation lint holds: the sidebar goal is cut by the one component | V3 | **PASS** |  |
| `R3.scene.say-once` Scene: the coordinator thinking said once (the strip), with a thread working in its panel and the sidebar's goals | V3 | **PASS** |  |
| `R3.scene.dispatch-records` Scene: thread cards and a fan-out card as dispatch records beside the rail | V3 | **PASS** |  |
| `R3.scene.handoff-continued` Scene: the handoff card's 'Continued as a new thread' variant | V3 | **PASS** |  |
| `R3.scene.handoff-card` Scene: the handoff card with its packet closed: 'Handoff packet' over 'From claude to pi · written by …', the thread's name nowhere on the card | V3 | **PASS** |  |
| `R3.handoff-card-shown` The handoff card in view: its title says 'Handoff packet', its subline 'From claude to pi', and the thread's name appears once in the thread panel (its header) | V3 | **PASS** |  |
| `R3.windowed.thinking` Windowed screenshot of the thinking state with the sentence in exactly one place is in evidence/phase4/windowed (recorded; not re-run here) | V3 | **PASS** |  |
| `R3.windowed.records` Windowed screenshots of the dispatch-record cards beside the rail and of the handoff packet card are in evidence/phase4/windowed (recorded; not re-run here) | V3 | **PASS** |  |
| `R4.send-unit` Every state of both composers: the send control's label is the mode Enter sends (Send idle, Queue mid-turn for the coordinator, Steer mid-turn for a thread, Queue for a provider that cannot steer), the tooltip says what Enter and the modifiers do, a refusing state keeps its label and gives the reason | V4 | **PASS** |  |
| `R4.composers-idle` Both composers idle: 'Send' on each send control, its tooltip the Enter rule, no hint paragraph, no inline 'Goes straight to this thread', no Stop | V4 | **PASS** |  |
| `R4.composers-midturn` Both composers mid-turn: 'Queue' with Stop beside it (both visible, Stop with its tooltip), 'Steer' on the thread, tooltips naming Cmd+Enter and Option+Enter, no hint paragraph | V4 | **PASS** |  |
| `R4.composer-fits-900` At 900x600, idle and mid-turn (Stop, Queue and Fan out in the row), nothing in either composer leaves its composer (failed before R4: the last control crossed the border) | V4 | **PASS** |  |
| `R4.readonly-card` A read-only import says why inside its composer card (no hint line under it, no send control) | V4 | **PASS** |  |
| `R4.ui-send` UI: through a run (fake CLI) the coordinator's control says Send, then Queue mid-turn with Stop beside it; pressing it queues; Stop ends the turn and Send returns; the thread's says Steer while its turn runs and Send after; no hint paragraph anywhere | V4 | **PASS** |  |
| `R4.checkpoints-four` Checkpoints tab with Start and four checkpoints: exactly four Revert controls, none on the Start row, no three-button rows; the stopped revert is one sentence plus Details | V4 | **PASS** |  |
| `R4.checkpoints-menu` The open Revert menu: Revert files, Revert chat, Revert both under its trigger (right edges aligned), Revert both as its own label (its warning colour is asserted in R4.ui-revert-menu: the tree JSON carries no colours) | V4 | **PASS** |  |
| `R4.checkpoints-details` Details opens the hub's full explanation (Nothing was reverted, the file names) under the one sentence | V4 | **PASS** |  |
| `R4.ui-revert-menu` UI: four Revert controls and none on Start; the menu enters with the house motion (faded and scaled just after the press), sits under its trigger with right edges aligned, Revert both in the warning colour; while the thread works every option is disabled with its reason and does nothing | V4 | **PASS** |  |
| `R4.blocked-unit` The hub's stopped revert carries the files changed outside the thread (so the banner can be one sentence with the names behind Details); other refusals carry none | V4 | **PASS** |  |
| `R4.tooltip-lint` Lint: no bare IconButton::new( in crates/loom-app/src outside theme::icon_button, which sets the label and the tooltip | V4 | **PASS** |  |
| `R4.tooltips-main` Main screen: every icon-only control has a tooltip (toolbar settings and Overview toggle, sidebar toggle, library button, strip field) | V4 | **PASS** |  |
| `R4.tooltips-thread` Thread panel and composers: back, thread actions, library, Stop and the queued messages' remove controls have tooltips | V4 | **PASS** |  |
| `R4.tooltips-cards` Cards and lists: suggestion Start, prompt edit and delete (picker and Settings), library open / reveal / remove, schedule delete, comment delete, todo delete, chip remove, icon tiles and the sidebar's dots all have tooltips | V4 | **PASS** |  |
| `R4.ui-tooltip-timing` UI: the house tooltip waits a short delay before showing an icon's label, then shows the next icon's label along the toolbar at once | V4 | **PASS** |  |
| `R4.picker-anchored` The picker opened by each composer's library button: its bottom edge meets the composer's top edge (within the gap) and it shares the composer's horizontal extent, at 1280 and at 900x600 (it spilled over the neighbouring pane at 460 pt before R4) | V4 | **PASS** |  |
| `R4.ui-picker` UI: the picker opened by the button is attached to its composer's top edge at its width and enters with the appear motion, for both composers at 900 and 1280; opened by Cmd+P it is in the same place with no entrance | V4 | **PASS** |  |
| `R4.materialize` MATERIALIZE is 0.5 s with its ease unchanged; the motion token test covers it and the tooltip timing | V4 | **PASS** |  |
| `R4.no-text-glyph-visuals` Hard rule holds with the labelled send controls, the Revert menu and the tooltips | V4 | **PASS** |  |
| `R4.lint` Truncation lint holds: the composer's model line and the stopped revert's file names are cut by the one component | V4 | **PASS** |  |
| `R4.scene.composer-idle` Scene: both composers idle, each send control labelled Send | V4 | **PASS** |  |
| `R4.scene.composer-midturn` Scene: both composers mid-turn: Stop beside Queue, Steer on the thread | V4 | **PASS** |  |
| `R4.scene.checkpoints-menu` Scene: the checkpoints tab with one Revert menu open | V4 | **PASS** |  |
| `R4.scene.checkpoints-details` Scene: a stopped revert with its Details open | V4 | **PASS** |  |
| `R4.scene.picker-composer` Scene: the picker attached to the coordinator composer | V4 | **PASS** |  |
| `R4.scene.picker-thread-composer` Scene: the picker attached to the thread composer | V4 | **PASS** |  |
| `R4.windowed.composers` Windowed screenshots of both composers idle and mid-turn (labels on the send controls, no hint paragraph) are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R4.windowed.checkpoints` Windowed screenshots of the checkpoints tab (one Revert per checkpoint) and of its open menu are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R4.windowed.tooltip` Windowed screenshot showing a tooltip on an icon-only control, and one of the picker attached to its composer, are in evidence/phase4/windowed (recorded; not re-run here) | V4 | **PASS** |  |
| `R5.display-unit` One mapping from the engine's states to seven display states (Waiting on you, Ready for review, Parked on limit, Working, Queued, Merging, Done): a limit park (auto or manual) is Parked, Landing is Merging, Idle and Resolved are Done; seven labels and group keys, none of them Landing / Idle / Resolved; ThreadMeta::display_state reads the park | V5 | **PASS** |  |
| `R5.prompt-states` The coordinator's thread table names states as the user sees them (Done, Merging, Queued, Parked on limit (reason), Ready for review), never landing / idle / (queued); the system prompt says neither Landing nor Idle; set_thread_state keeps its identifiers so an old-vocabulary reply still works | V5 | **PASS** |  |
| `R5.state-names-lint` Lint: no string literal in crates/loom-app/src or in the coordinator prompt contains Landing or Idle as a state name (the one allowed match is set_thread_state's quoted identifier list) | V5 | **PASS** |  |
| `R5.overview-states` Overview rail with all seven display states: groups in the table's order, the manual park in its own group (not Waiting on you), idle and resolved both under Done, Merging for the landing thread, no Landing / Idle / Resolved on screen, at most four dot colours by construction (theme::state_color) | V5 | **PASS** |  |
| `R5.ui-overview-groups` UI: the rail groups by display state in order with their labels; the parked thread is outside Waiting on you; what counts as waiting on you (the strip) is unchanged | V5 | **PASS** |  |
| `R5.settings-general` Settings General: no Save or Discard control anywhere, the copy in the user's terms (the coordinator Provider says what the choice means: whose plan it uses; nothing about structured replies or JSON blocks) | V5 | **PASS** |  |
| `R5.ui-settings` UI: edit the name, leave the field: the hub stores it and Saved shows beside it, then goes; Escape restores the saved value and stays on the page; Enter commits; a switch applies at once with Saved; leaving the page commits a half-typed goal; with nothing to restore Escape still leaves | V5 | **PASS** |  |
| `R5.tiles-pairwise` The four dither tiles rendered at the sidebar's 16 pt to coverage grids: every pair differs by at least 0.12 mean coverage per pixel at 2x and 0.06 at a 4x4 glance; the diagonal is sparse, the gradient dense, the ring hollow | V5 | **PASS** |  |
| `R5.letter-colours` The letter-marks keep their hues with chroma pulled toward the accent family (at most three quarters of before and six tenths of the accent's) | V5 | **PASS** |  |
| `R5.sidebar-icons` Every built-in icon in the sidebar at its own 16 pt, light and dark | V5 | **PASS** |  |
| `R5.light-theme` Measured: in light, base / muted / faint text contrast on the page and on a card, the page-sidebar, page-card and card-raised lightness steps and a card border against the page are each at least dark's (light pass only; dark untouched) | V5 | **PASS** |  |
| `R5.banner` Merge-refused banner spans the content width; every todo row has the same two lines (file:line and thread, or 'no file reference' in the same slot); every checkbox is at least the kit's 24 pt control size | V5 | **PASS** |  |
| `R5.no-text-glyph-visuals` Hard rule holds with the redesigned tiles and the Saved marks | V5 | **PASS** |  |
| `R5.lint` Truncation lint holds with the banner's reference slot and the Settings fields | V5 | **PASS** |  |
| `R5.scene.overview-states` Scene: the Overview rail with all seven display states | V5 | **PASS** |  |
| `R5.scene.sidebar-icons-all` Scene: every built-in icon in the sidebar | V5 | **PASS** |  |
| `R5.banner-says-once` The merge-refused banner gives the count and what to do; each blocking todo is named once, by its row | V5 | **PASS** |  |
| `R6.rail-unit` Pane widths at a window width: at 1280 every pane keeps its width (rail 440); the coordinator yields first to its minimum (316), then the rail to its minimum (384), then the sidebar; the empty-project rule (hide once per entry, restore what it hid, a first thread opens the rail unless it was closed by hand, the saved layout keeps the user's open rail) | V6 | **PASS** |  |
| `R6.prose-unit` Inline code wraps whole: every break opportunity inside a code span is closed (word joiners, no-break spaces), prose and fenced code are untouched, copying gives back exactly what was written | V6 | **PASS** |  |
| `R6.chars-per-line` UI: in thread-open at 1280x800 every full line of a known paragraph of thread prose holds at least 45 characters (the panel opens at 440 pt); narrowed by hand to its minimum it still averages 44 or more | V6 | **PASS** |  |
| `R6.yield-order` UI: at 1000x700 the coordinator pane is at its minimum and the thread panel has given only the rest; at 900x560 the panel is at its minimum, the coordinator at its own and the sidebar has given the remainder | V6 | **PASS** |  |
| `R6.code-whole` UI: in code-wrap the inline code span that falls at a line end is one fragment, one line tall, starting a line (it moved down whole) | V6 | **PASS** |  |
| `R6.code-whole-scene` code-wrap at 1280x800: the code span is one mark, one line tall, inside the thread panel | V6 | **PASS** |  |
| `R6.no-overflow-900` UI: at 900x560 (the app's minimum) no element crosses its container horizontally in fifteen main scenes (conversation, thread open, Overview, permission, composers mid-turn, Context, Scheduled, long values, code-wrap, both empty-rail scenes, Compare, Review, Settings, the crowded strip); the composer's action row fits | V6 | **PASS** |  |
| `R6.composer-900` thread-open at 900x560: the coordinator composer's actions lie inside the composer (failed before R6) and the thread panel is at its 384 pt minimum | V6 | **PASS** |  |
| `R6.rail-empty` rail-empty: a fresh project with no threads has the rail hidden and the conversation using the width; the toggle is there | V6 | **PASS** |  |
| `R6.rail-empty-opened` rail-empty-opened: opened by hand, the rail shows the empty Threads tab with Context and Scheduled beside it | V6 | **PASS** |  |
| `R6.ui-rail` UI: a fresh project opens with the rail hidden and the width given to the conversation; the toggle still opens it; untouched, the first thread opens it by itself; closed by hand in the session, it stays closed (fake CLI) | V6 | **PASS** |  |
| `R6.chrome` UI: Compare, Review and Settings keep the main screen's titlebar row (no key in it the main screen lacks; the project's name in the middle; no Back); Back and the surface's title share the content header below it; Escape goes back from each | V6 | **PASS** |  |
| `R6.chrome-scenes` compare, review and settings-general: Back is below the titlebar inset, inside the page header with the title, and the toolbar's title is the project's name | V6 | **PASS** |  |
| `R6.no-text-glyph-visuals` Hard rule holds with the page header and the code chips | V6 | **PASS** |  |
| `R6.lint` Truncation lint holds with the page header's title | V6 | **PASS** |  |
| `R6.tooltips` Tooltip lint holds | V6 | **PASS** |  |
| `R6.scene.rail-empty` Scene: a fresh project, rail hidden | V6 | **PASS** |  |
| `R6.scene.rail-empty-opened` Scene: a fresh project, rail opened by hand | V6 | **PASS** |  |
| `R6.scene.code-wrap` Scene: inline code at a line end in the thread panel | V6 | **PASS** |  |
| `R6.windowed.fresh-project` Windowed screenshot of a fresh project using the width the hidden rail gives back is in evidence/phase4/windowed (recorded; not re-run here) | V6 | **PASS** |  |
| `R6.windowed.panel-chrome` Windowed screenshots of the wider thread panel (standard and 900 px) and of Compare and Settings with Back in the content header are in evidence/phase4/windowed (recorded; not re-run here) | V6 | **PASS** |  |
<!-- PHASE4-SCORECARD:END -->

## Earlier checks that were re-pointed

The 272 checks of phases 1 to 3 are all still in the ladder and all still pass. About thirty of
them described a surface the brief deleted or renamed; each keeps its id and now proves the
same thing about the new surface. They are listed per milestone in STATUS.md. In short: the
approval card above the coordinator composer became the mirror line (`P1.ui-strip`,
`P1.scene.strip-waiting`); the hint lines became the send control's label and tooltip
(`P3.hints`, `P3.ui-thread`, `P3.ui-coordinator`, `P3.scene.composer-queue`); the three revert
buttons became the one Revert menu (`P4.ui-checkpoints`, `P4.scene.thread-checkpoints`); the
Save button became save-on-blur (`M5.ui-settings`, `M5.scene.settings-general`); the Landing,
Idle and Resolved groups became Merging and Done (`M4.scene.overview-groups`,
`M4.ui-suggestions`); the handoff card and packet changed their first lines (`Q1.ui-menu`,
`Q1.packet-unit`, `Q1.both-ways`); the import row shows its folder relative to the project (`Q3.ui-list`); the
tile test measures difference instead of pattern (`Q5.icon-drawing`).

## Light and dark, side by side

The light theme pass (R5.20) is measured by a test; these are the same scenes in both themes
from the final run (`evidence/all/scenes/`).

| Scene | Light | Dark |
|---|---|---|
| The project conversation (`conversation`) | ![conversation, light](evidence/all/scenes/conversation-light.png) | ![conversation, dark](evidence/all/scenes/conversation-dark.png) |
| A thread open in the rail (`thread-open`) | ![thread-open, light](evidence/all/scenes/thread-open-light.png) | ![thread-open, dark](evidence/all/scenes/thread-open-dark.png) |
| The Overview rail, grouped by state (`overview-groups`) | ![overview-groups, light](evidence/all/scenes/overview-groups-light.png) | ![overview-groups, dark](evidence/all/scenes/overview-groups-dark.png) |
| Fan-out compare (`compare`) | ![compare, light](evidence/all/scenes/compare-light.png) | ![compare, dark](evidence/all/scenes/compare-dark.png) |
| Review (`review`) | ![review, light](evidence/all/scenes/review-light.png) | ![review, dark](evidence/all/scenes/review-dark.png) |
| Settings (`settings-general`) | ![settings-general, light](evidence/all/scenes/settings-general-light.png) | ![settings-general, dark](evidence/all/scenes/settings-general-dark.png) |
| New project (`new-project`) | ![new-project, light](evidence/all/scenes/new-project-light.png) | ![new-project, dark](evidence/all/scenes/new-project-dark.png) |
| A permission request (`permission`) | ![permission, light](evidence/all/scenes/permission-light.png) | ![permission, dark](evidence/all/scenes/permission-dark.png) |
| A crowded strip (`strip-crowded`) | ![strip-crowded, light](evidence/all/scenes/strip-crowded-light.png) | ![strip-crowded, dark](evidence/all/scenes/strip-crowded-dark.png) |
| The prompt picker (`prompt-picker`) | ![prompt-picker, light](evidence/all/scenes/prompt-picker-light.png) | ![prompt-picker, dark](evidence/all/scenes/prompt-picker-dark.png) |

## Blocked or deferred after phase 4, and why

- **`M7.limit-real` and `P2.limit-real` BLOCKED**, as before and by design: a real usage-limit stop cannot be provoked without exhausting your plan. Every limit flow touched in this phase (the Parked on limit group, the strip's parked segment) is proved against the fake CLI only.
- **`M9.notify-delivery` DEFERRED**, as before: the macOS permission prompt is yours ("Send test notification" in Settings > General raises it).

Nothing new is blocked or deferred in phase 4.

## What phase 4 found, and fixed

1. **An open compare page could keep saying "cost not reported".** A turn's usage row can land after its last state change, and the page was only recomputed on state changes. `Q2.ui-flow` exposed it by failing about 1 run in 8 on this branch. The hub now recomputes a fan-out's cards when a member's usage row is recorded.
2. **The hub's echo of a saved instruction replaced the field while typing** (and moved the caret). Found by R5's save-on-blur test; the field is now replaced only when the text differs.
3. **Three driven tests read the screen in the same frame an element was leaving or an event arriving** (`R1.perm-mirror-tracks`, `M9.a11y`, `Q2.ui-flow`). Each now waits for what it asserts on.
4. **The demo fixtures' tool rows carried made-up paths** ("/src/cart/total.ts"), so relative-path rendering could not be seen. They now carry absolute worktree paths, as a real CLI does.
5. **At 900 px several things overflowed their container**: the coordinator composer's action row, the prompt picker, a system line in the conversation. Each is fixed and held by a tree assertion.

## Known gaps in phase 4 that are not checks

- **Two critique findings had no ladder item and were addressed inside R1**: the strip's dither field (coarser cells at strip size) and "one grey weight" (the live permission card's treatment; the rest is R5's measured light pass). Dark-theme surface weights were otherwise left as they were.
- **The strip drops whole segments only**, so a crowded strip can leave part of the line unused when the next segment in priority order does not fit (STATUS.md, decision 11).
- **The kit's Dialog and Toast close buttons have no tooltip.** The kit builds them and has no option for one; they have an accessible label. It needs a change in Rune.
- **The windowed screenshots are fixture scenes** in the branch's own build, captured from a real window at 1280x690 (this Mac's display is 1280x720) and 900x600; `evidence/phase4/windowed/README.md` says how. Live behaviour is what the driven tests and the real-CLI checks cover.
- **Visual review is the orchestrator's** for every render named in STATUS.md's review verdicts; the workers also opened their own renders and recorded the rubric entries for new scenes (`evidence/visual-review.json`).
- **The coordinator's prompt now names states as the user sees them.** That it still routes correctly is proved by the real-CLI checks of the final run, on haiku, on trivial tasks; nothing longer was run.
- **Closing the rail by dragging its grip is not counted as closing it by hand** (the kit gives no signal for it), so a project's first thread opens it again (STATUS.md, decision 35).
- **Thread prose keeps break-anywhere wrapping** for a single word longer than the line (a long path), which is the brief's own exception; the split code chip was fixed inside the code span instead (decision 34).

## Evidence for phase 4

- `evidence/r1` … `evidence/r6`: `scorecard.md`, `verify.json`, `logs/`, `scenes/` for each milestone run, and `evidence/all` for the final full run.
- `evidence/phase4/scenes/`: renders with tree assertions (`scripts/scene_assert.py`), light and dark, including the long-value, crowded-strip and 900 px cases.
- `evidence/phase4/windowed/`: real-window captures for R1, R3, R4 and R6, the phase 3 "before" captures, and a README saying how they were made.
- `docs/design/PHASE4-polish.md`: the design each milestone was built to. The brief and the critique are at `~/loom-briefs/` on this Mac.
- Tags `r1` … `r6` on `phase4/polish`.

## How to check phase 4

```sh
cd ~/Developer/Worktrees/loom/phase4-polish
scripts/verify.sh r6                 # the ladder up to R6; earlier milestones' real-CLI verdicts are carried and labelled
scripts/verify.sh all                # everything; real-CLI verdicts carried from the last full real run
LOOM_REAL=1 scripts/verify.sh all    # reruns every real-CLI check (haiku, low effort, capped)
python3 scripts/scorecard.py --check # the four scorecards in this file match evidence/all/verify.json
python3 scripts/check_truncation.py; python3 scripts/check_tooltips.py; python3 scripts/check_state_names.py
```
