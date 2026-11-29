# Loom: overnight build report

Built 2026-11-29 between 00:03 and about 01:35 PT on the Mac mini, from the merged plan
(`docs/design/`). Loom is a local Claude Projects on Rune: a coordinator conversation that routes
work to worker threads (your own signed-in `claude` or `pi` CLI sessions), with project
instructions and memory, a Context library, and an Overview pane.

- **App:** `/Volumes/Mini-External/Development/Builds/loom/Loom.app` (release build, ad-hoc signed, 40 MB). `open` it, or copy it to `/Applications`.
- **Repo:** `~/Developer/loom`, one commit and tag per milestone (`m0` … `m10`).
- **Data:** `~/Library/Application Support/Loom`. Nothing has been written there yet: every test and smoke run used a throwaway home.
- **Status and decisions:** [STATUS.md](STATUS.md). **Unknowns answered:** [SPIKES.md](SPIKES.md).

## What works

Each line names the checks that prove it. "REAL" checks ran against the real `claude` 2.1.326 /
`pi` 1.7.0 CLIs on haiku at low effort with `--max-budget-usd 0.25` per call, through the real hub.

- **A project conversation that routes work.** A quick question is answered in place (`M2.answer-in-place`, REAL `M2.real.R2`); new work becomes a thread with its own git worktree and branch (`M3.new-thread`, REAL `M3.real.R3`); a follow-up goes to the thread that owns the work and resumes the same native session (`M3.follow-up`, REAL `M3.real.R4`); several tasks become several threads (`M4.cap`, REAL `M4.real.R9`). The reply streams as it arrives.
- **Threads you can open and steer.** Transcript, tool pills, permission cards (Allow once / Allow for this thread / Deny), a composer that bypasses the coordinator, Stop (`M3.ui-thread`, `M3.permission`, `M3.stop`, REAL `M3.real.R6`, `M3.real.R7`).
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
Generated from `evidence/all/verify.json` (run 2026-11-29T01:35:00-0800, real-CLI checks on): **PASS 111 · FAIL 0 · BLOCKED 1 · DEFERRED 3**.

| Feature | Checks | PASS | FAIL | BLOCKED | DEFERRED |
|---|---|---|---|---|---|
| F1 Create / open projects | 6 | 5 | 0 | 0 | 1 |
| F2 Conversation and routing | 10 | 10 | 0 | 0 | 0 |
| F3 Worker threads | 16 | 16 | 0 | 0 | 0 |
| F4 Overview and review | 7 | 7 | 0 | 0 | 0 |
| F5 Instructions and memory | 7 | 7 | 0 | 0 | 0 |
| F6 Context library | 4 | 4 | 0 | 0 | 0 |
| F7 Models and providers | 6 | 6 | 0 | 0 | 0 |
| F8 Usage and limits | 4 | 3 | 0 | 1 | 0 |
| F9 Project management | 10 | 9 | 0 | 0 | 1 |
| F10 Schedules and notifications | 6 | 5 | 0 | 0 | 1 |
| A1 Dispatch safety | 15 | 15 | 0 | 0 | 0 |
| A2 Usage truth | 2 | 2 | 0 | 0 | 0 |
| A3 Executable resolution | 4 | 4 | 0 | 0 | 0 |
| A4 Verification honesty / routing fallback | 2 | 2 | 0 | 0 | 0 |
| infra Build and harness | 14 | 14 | 0 | 0 | 0 |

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
| `M1.real.R1` REAL: doctor finds claude, version >= 2.1.280, signed in; pi reported without failing | A3 | **PASS** | claude 2.1.326 at /Users/dtrain/.local/bin/claude (via path), signed in; pi absent (not installed) |
| `M1.real.engine` REAL: engine smoke (deltas, usage, schema, permission, interrupt, resume) through loomctl | F3 | **PASS** | smoke_engine: all checks passed |
| `M2.core-unit` Core unit tests (store, envelope, prompt, report, FSM, memory, usage, git, library, cron) | infra | **PASS** |  |
| `M2.answer-in-place` A quick question is answered in place: no thread, isolated structured coordinator turn, usage row | F2 | **PASS** |  |
| `M2.ui-chat` UI: new project -> ask -> streamed reply; conversation survives quit and relaunch | F1 | **PASS** |  |
| `M2.envelope-fallback` A failed envelope is repaired once, then the manual chooser appears with the text intact | A4 | **PASS** |  |
| `M2.is-error` is_error beats subtype=success; a fenced JSON reply still parses | A2 | **PASS** |  |
| `M2.scene.empty` Scene: empty state | F1 | **PASS** |  |
| `M2.scene.new-project` Scene: New project dialog with the hosted-inference disclosure | F1 | **PASS** |  |
| `M2.scene.conversation` Scene: conversation with thread cards | F2 | **PASS** |  |
| `M2.real.R2` REAL: 'What is 2+2?' answered in place, zero threads, usage > 0 tokens | F2 | **PASS** | answered in place ("4"), 0 threads, 6 in / 89 out tokens, cost Some(0.00059248) |
| `M3.new-thread` New work becomes a thread with its own worktree and branch; the report returns to the coordinator | F3 | **PASS** |  |
| `M3.follow-up` A follow-up reuses the thread and resumes the same native session; cost is a per-turn delta | F2 | **PASS** |  |
| `M3.thread-composer` The thread composer bypasses the coordinator | F3 | **PASS** |  |
| `M3.invalid-actions` Invalid actions (unknown repo, unknown thread, unknown type, cap above ceiling) become notes | A1 | **PASS** |  |
| `M3.idempotency` An action key already in the dispatch ledger is never executed again | A1 | **PASS** |  |
| `M3.report-guard` A thread report cannot start threads by itself (downgraded to suggestions) | A1 | **PASS** |  |
| `M3.permission` Permission prompt parks the thread; allow / deny / allow-for-thread (survives respawn) | F3 | **PASS** |  |
| `M3.stop` Stop interrupts the turn; the next message resumes the same session | F3 | **PASS** |  |
| `M3.ui-thread` UI: message -> thread card -> open thread -> allow permission -> ready for review -> direct follow-up -> review -> merge | F3 | **PASS** |  |
| `M3.real.R3` REAL: 'create hello.txt and commit' -> one thread, commit on its branch, Ready for review | F3 | **PASS** | one thread on loom/smoke/t-0001-create-hello-txt-in-demo, commit has hello.txt=hi, state Ready for review, report: "Created hello.txt with exactly 'hi' (no trailing newline) in the t-0001 worktre…" |
| `M3.real.R4` REAL: follow-up routed with send_to_thread to the same native session | F2 | **PASS** | send_to_thread reused t-0001, same native session 2668bd68, turns 1 -> 2, bye.txt committed |
| `M3.real.R6` REAL: manual mode permission request -> allow -> file exists | F3 | **PASS** | Write asked through the prompt channel, thread went Waiting on you, allow -> perm.txt written |
| `M3.real.R7` REAL: interrupt within 5 s; next message resumes the same session | F3 | **PASS** | interrupted in 0.11s -> Idle; next message resumed session 510aea29 (reply "RESUMED") |
| `M4.fsm` Thread state machine table (six groups) | F4 | **PASS** |  |
| `M4.cap` Three tasks -> three threads; the hard ceiling of 2 queues the third until a slot frees | A1 | **PASS** |  |
| `M4.suggestions` require_go_ahead -> suggestion cards -> Start all (each item starts once) | F2 | **PASS** |  |
| `M4.ui-suggestions` UI: suggestion card starts threads and they land in their Overview group | F2 | **PASS** |  |
| `M4.crash` A worker crash mid-turn parks the thread with the error and frees its slot | A1 | **PASS** |  |
| `M4.quit-recovery` Quitting mid-turn: worker killed, thread Idle, nothing replayed, resumable | A1 | **PASS** |  |
| `M4.uncertain-dispatch` An unconfirmed dispatch is reported after a crash and never retried | A1 | **PASS** |  |
| `M4.resolve` Resolve, reopen, 7-day idle sweep, message reopens a resolved thread | F4 | **PASS** |  |
| `M4.needs-input` needs_input parks the thread with its question and notifies | F4 | **PASS** |  |
| `M4.scene.overview-groups` Scene: Overview with all six groups | F4 | **PASS** |  |
| `M4.scene.suggestions` Scene: suggestion and proposal cards | F2 | **PASS** |  |
| `M4.scene.thread-open` Scene: thread open in the Overview pane | F3 | **PASS** |  |
| `M4.scene.permission` Scene: permission card | F3 | **PASS** |  |
| `M4.real.R8` REAL: kill mid-turn, restart -> thread Idle, orphan reaped, resume works | A1 | **PASS** | after a kill mid-turn the thread came back Idle with a "nothing was re-sent" note; the orphaned worker group was reaped, and a message resumed the same session |
| `M4.real.R9` REAL: two threads on one repository -> distinct worktrees and branches, no cross-talk | F3 | **PASS** | two threads, distinct worktrees and branches (loom/smoke/t-0001-create-a-txt / loom/smoke/t-0002-create-b-txt), each with only its own file |
| `M5.memory-unit` Memory writer: sections, index, history, undo, tombstones, safe file names | F5 | **PASS** |  |
| `M5.memory-flow` Memory: three inlets, curation, brief injection, memory_update, forget, undo, off switch | F5 | **PASS** |  |
| `M5.instructions` Instruction proposals need a click; the 16,000 limit holds in the store | F5 | **PASS** |  |
| `M5.ui-settings` UI: instructions editor (save, limit blocks Save, discard), every Settings tab, Pause | F5 | **PASS** |  |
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
| `M7.project-icon` Per-project icon setting | F9 | **DEFERRED** | not built. Projects have a name and a goal; the icon field exists in project.json but no UI sets it. Cosmetic, cut to protect the vertical slice. |
| `M9.notify-delivery` A desktop notification actually delivered from the bundle | F10 | **DEFERRED** | not observed end to end. From Loom.app notifications are available (M10.notify-bundle) and the policy is tested (M9.notify-policy), but the first post raises the macOS permission prompt, which only Derek can answer. |
| `M10.import-session` Import a local CLI session into a project (the plan's stretch item) | F1 | **DEFERRED** | not built. The plan lists it as a stretch item outside the overnight ladder. |
| `M8.pi-parser` pi adapter: RPC record mapping, argv, usage summed per turn, cumulative cost seeded across resume | F7 | **PASS** |  |
| `M8.pi-engine` pi adapter end to end against fake pi: session, abort, crash, resume, one-shot fenced envelope | F7 | **PASS** |  |
| `M8.pi-hub` pi threads and a pi coordinator through the same hub; per-task provider override | F7 | **PASS** |  |
| `M8.real.R10` REAL: a pi thread streams text, records usage, and resumes its session | F7 | **PASS** | pi 1.7.0 thread streamed PONG, usage 4 in / 308 out tokens (cost Some(0.00025089000000000003)), follow-up resumed the session and recalled BANANA |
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
<!-- SCORECARD:END -->

## Blocked or deferred, and why

These are also rows in the scorecard above.

- **`M7.limit-real` BLOCKED.** What a genuine usage-limit stop looks like on the wire was not observed: provoking one means exhausting your plan. The detection heuristic is tested only against the fake CLI.
- **`M9.notify-delivery` DEFERRED.** Notifications are available from the bundle and the policy is tested, but none was posted and seen: the first post raises macOS's permission prompt, which is yours to answer.
- **`M7.project-icon` DEFERRED.** Not built (cosmetic).
- **`M10.import-session` DEFERRED.** Not built (the plan's stretch item, outside the ladder).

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

1. A message queued mid-turn runs as its own turn; the first turn's end freed the worker slot, so three workers could run. Now a slot is held until every owed turn has ended.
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

- `evidence/m0` … `evidence/m9`, `evidence/all`: `scorecard.md`, `verify.json`, `logs/`, and `scenes/` (light and dark PNG plus element tree for each of 17 fixture scenes).
- `evidence/windowed/`: the windowed run (screenshot, conversation and usage records).
- `evidence/strips/open_thread.png`: a scripted interaction filmstrip.
- `evidence/visual-review.json`: the visual rubric as I scored it.
- `fixtures/claude/`, `fixtures/pi/`: real protocol captures the adapters are tested against.

## How to check this report

```sh
cd ~/Developer/loom
scripts/verify.sh all                # fake-CLI checks; real-CLI verdicts are carried and labelled
LOOM_REAL=1 scripts/verify.sh all    # reruns the real-CLI checks too (about 3 minutes, haiku at low effort)
python3 scripts/scorecard.py --check # the scorecard above matches evidence/all/verify.json
```
