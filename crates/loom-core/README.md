# loom-core

`loom-core` holds Loom's domain model, file store, coordinator protocol, git worktree manager, and single-threaded hub actor.

`loom-core` has no UI or Rune dependency. `loom-app` (the desktop UI) and `loomctl` (the CLI) both drive it through the hub's `Command` and `UiEvent` channels. The hub is the only writer of files under `LOOM_HOME`. It writes to disk before it acts, and it dispatches each coordinator action once. It keeps strict worker-slot caps: each project's own cap, and `HARD_MAX_PARALLEL = 8` for the app.

## Modules

| Module | Responsibility |
|---|---|
| `hub/` | The single-threaded hub actor. Its files are listed in the next table. |
| `html_review.rs` | Shared ephemeral dual-origin loopback HTTP server (`bar_port` + `content_port`) and resolver for reviewing thread-owned HTML artifacts (used by `loom-app`). |
| `model.rs` | Plain serde data types for projects, threads, conversation entries, transcripts, and settings. |
| `store.rs` | Plain JSON and JSONL persistence under `LOOM_HOME` with no database. Includes `StoreFs`, `OsFs`, and `FaultFs` for deterministic `EIO` and partial-write crash tests. While a turn runs, `transcript.jsonl` gets a finished tool call as an appended row marked `"supersedes":true`; `fold_transcript`, which every reader uses, puts it in the place of the row with its `n`, and the end of the turn writes the file whole. |
| `clock.rs` | Injectable wall + monotonic `Clock` trait (`MonoInstant`, `SystemClock`, `ManualClock`) so Hub timers (stall watchdog, stop grace, retry backoff, away catch-up) advance deterministically without wall-clock sleeps. |
| `logstream.rs` | Pure log-line model for the log card. Parses JSON lines, logfmt, `·`-separated, and plain output into levels and fields inside a bounded stream. |
| `thread_fsm.rs` | The pure `step(state, event) -> (state, reason)` table for thread display states. |
| `tour.rs` | Phase 2 interactive feature-discovery onboarding: 8 core feature steps, disposable Tour sandbox (`is_tour: true`, 0 tokens), and pure simulated fixtures/terminal output. |
| `coordinator/` | Stateless coordinator prompt assembly (`prompt.rs`), reply envelope checks (`envelope.rs`), and `read_thread` digests (`digest.rs`). Digests list state, waits, and workspace first, then reports and recent activity. |
| `devsync.rs` | Loom Dev › Rebuild & Relaunch sync. Fetches the branch with a timeout, fast-forwards when remote is ahead and clean, and otherwise keeps local and explains why. Never resets, rebases, or stashes. |
| `diagnostics.rs` | Fast deterministic post-failure "What was missing?" matcher (< 5 ms), optional 1-shot AI diagnosis schema/parser, and idempotent 1-click fix / atomic undo payloads. |
| `git.rs` | Local-only git operations: worktree creation with hooks off, pinned base OIDs, diffs, and guarded merges. |
| `host_scope.rs` | Scoped content-addressed input hashing for `HostCheck` receipt caching: compiles repo-relative globs (`*`, `**`, `?`, `!exclude`) via `regex::Regex`, hashes `git ls-tree -r -z <head>` entries plus `is_carry_forward_sensitive` files with SHA-256, and fails closed when 0 files match. |
| `build_identity.rs` | Parses `LOOM_BUILD_CHANNEL` (`release`/`tot`), `LOOM_BUILD_SHA`, `LOOM_BUILD_BRANCH`, and `LOOM_BUILD_DIRTY` from `Info.plist` (absent channel defaults to Release), plus the `tot-swap-result.json` receipt and backup path helpers. |
| `builds.rs` | Build folders in thread worktrees. Runs the hourly sweep that removes ignored build output (`target`, `node_modules`, ...) from unlocked done worktrees. Keeps per-repo seeds for APFS `clonefile(2)` reuse. |
| `procs.rs` | Off-thread macOS `libproc` inspection. Maps worktree holders to `.app` bundles, idle shells, cwds, and listening TCP ports. Formats refusal sentences and detects active terminal commands. |
| `pr.rs` | The opt-in Open PR path. It pushes a thread branch to `origin` and opens or refreshes a PR with `gh`. Merge on a thread with no open PR asks GitHub first, so a PR already merged there is never merged again on this Mac. |
| `checkpoint.rs` | Worktree snapshots through a temporary index, under `refs/loom/checkpoints/...`, and safe revert checks. |
| `scope.rs` | The static scope guard. It sorts each tool call as inside the worktree, narrowly grantable outside it, or always-ask. |
| `perm_review.rs` | Phase 1 tiered AI-reviewed permission policy: non-negotiable Layer 0 floor, Layer 1 preset + narrow Allow/Ask/Block rules, and Layer 2 tool-free cross-model reviewer helpers (4 s fail-closed timeout). |
| `search.rs` | Full-text message search across `conversation.jsonl` and `threads/<tid>/transcript.jsonl`, bounded Damerau-Levenshtein typo tolerance (`fuzzy_typo`), and 14-day half-life `⌘K` frecency (`FrecencyTable`). |
| `runnable.rs` | Which code in prose is a shell command the user can run in the bottom terminal, and whether Run presses Return or stages it (the risk list). Reuses the `scope` tokenizer. |
| `handoff.rs` | Assembles the handoff packet that briefs a new pi session when a thread starts fresh. |
| `readiness.rs` | Pure readiness facts for landing a thread (commits, dirty files, conflict, PR, safeguards, skipped tests, comments). Shared by Ready to land cards and Details. |
| `land_queue.rs` | Pure file-overlap telemetry, connected-component PR clustering, recommended landing order (by thread title), and opt-in "Land in order" Auto-pilot (`RebasePolicy::AtLand`) rebase sequencing helper. |
| `remote.rs` | Gated Coordinator remote-write previews and pinned execution (`push`, `merge_pr`, `land`, `sync_base`) with explicit `--force-with-lease`, hard Safeguards gating, and non-interactive bounded git execution. |
| `report.rs` | Parses fenced `loom-report` blocks in worker replies and strips them from the reply. |
| `review.rs` | Pure Review diff intelligence: 5-tier explain-first file ordering (`DiffBucket`, `DiffOrder`), Advisor finding location parsing and scoped `Fix this` prompts, and deterministic diff comment re-anchoring (`CommentAnchor`, `anchor_comment`). |
| `routing.rs` | Pure-Rust local routing calibration loop: model ID normalization, task archetypes, and 14-day EWMA scoring (excluding `LoopBudget::Rebase`, 14-day `CatalogDebut` grace). Formats `<= 600`-char `<routing_calibration>` blocks. |
| `plan.rs` | The coordinator's plan: one Markdown document per project that the coordinator rewrites whole (`update_plan`). Pure parsing of its sections, `- [ ]` steps, thread mentions, progress, and changes since the user last looked. |
| `principles.rs` | Per-project Lasting Principles shelf (`principles.json` + `principles/*.md`): live repo file pointers with hash-based staleness detection and bounded `<= 2,400 B` static-prefix digest formatting for `compose_brief()`. |
| `steps.rs` | A thread's task list, folded from the agent's `TodoWrite` calls (the tool Loom's pi extension registers). |
| `files.rs` | Lists what each thread made for Overview's Files tab: research work folders or code diff files (changed, new, removed). Extracts a title and 8 KB excerpt. |
| `stall.rs` | Pure stall detection, planned-wait parsing (`loom-wait` fences), and heuristics that recognize a long-running wait command. |
| `transient.rs` | Classifies transient service errors: 529, a 429 that is not a usage limit, timeouts, and 5xx. Statuses count only as `loom_engine::event::http_statuses` reads them, and words only outside file paths and URLs. It also holds the words for the automatic single retry after `RETRY_DELAY_SECS` (60 s). |
| `checkin.rs` | Noise rules for report batches. When a batch goes to the coordinator, each report is checked against live thread state: one report for each thread, and stale reports are dropped. |
| `memory/` | Project memory topic files, the generated `MEMORY.md` index, `.history/` undo snapshots, forget tombstones, path-glob scoping, search, and curation/dream operations (`mod.rs`, `types.rs`, `format.rs`, `paths.rs`, `index.rs`, `curation.rs`). |
| `library.rs`, `attach.rs` | Project context library snapshots (`library/`) and coordinator attachment staging (`attachments/`). |
| `prompts.rs`, `checks.rs`, `comments.rs` | The saved prompt library with fuzzy ranking, safeguards for each thread (including HostCheck-backed mechanical gates), and diff line comments. |
| `schedule.rs` | Pure per-project recurring schedule presets, guardrails (`$1.50`/run, `$15`/mo, 3× failure breaker, quiet hours), catch-up coalescing, and `SleepCheckpoint` data types. |
| `pi_addons.rs` | Lists the MCP servers, packages, extensions and skills pi loads (global and per repository), and switches them on and off with in-place JSON edits. |
| `skills.rs` | Reads `SKILL.md` frontmatter from pi's skill folders and packages. |
| `questions.rs`, `openui` (re-exported from `crates/loom-genui`), `pills.rs` | Worker `AskUserQuestion` parsing, a safe OpenUI Lang parser, and `[[Word]]` status pills. |
| `ideas.rs` | Ideas Engine & Constellation backend. Extracts `ProjectSignal`s locally in <10 ms (Memory, friction, pipeline, landed threads). Includes 4 Creative Lenses, `SynthMode` digests, deduplication, and ColdStart sparks. |
| `activity.rs`, `advisor.rs`, `artifacts.rs`, `autopilot.rs`, `improve.rs`, `usage.rs`, `icons.rs`, `words.rs` | Activity sentences, pre-land Advisor packets/parsers, Review artifact discovery, and the 7-stage Auto-pilot FSM. Also holds Depth prompt improvement, delta cost accounting, icon ids, and counted phrases. |

The hub is one actor (`hub/mod.rs`), split by domain into these files:

| Module | Responsibility |
|---|---|
| `hub/mod.rs` | The hub thread, its `Command` and `UiEvent` types, and the safety contracts (persist first, single writer). |
| `hub/coord.rs` | Coordinator turns: the input queue in priority order, one stateless one-shot at a time, and the executor that checks every action before it acts. |
| `hub/threads.rs` | Worker threads: creation, worktrees, sessions, delivery, the event stream, the report loop, and slots. |
| `hub/maint.rs` | Timers, crash recovery, process bookkeeping, project lifecycle, review and merge, schedules, and watchers. |
| `hub/advisor.rs` | Async pre-land Advisor runner: spawns bounded read-only `Read`/`Grep` one-shots off the hub thread, books `advisor` usage rows, persists `advisor.json`, and escalates findings into Safeguards. |
| `hub/autopilot.rs` | Opt-in Auto-pilot shepherding loop for Safeguards, Advisor findings, conflict rebases, and PR pushes. Enforces hard guardrails: zero merge path, NeedsYou/Failed stop, retry circuit breaker, and human preemption. |
| `hub/away.rs` | Hold-while-away catch-up and report batching while other threads work. |
| `hub/plan.rs` | Stores the coordinator's plan, rewrites it whole on `update_plan`, and pushes it to the UI. |
| `hub/steps.rs` | Folds a thread's task-tool calls into its steps and saves them on the thread. |
| `hub/watchdog.rs` | The stall watchdog for each project, and the nudge handler. It runs at most once every 60 s from `Hub::tick`. It publishes `UiEvent::Stalls` only when the set of stalled threads changes, and it tells the coordinator once per stall. |
| `hub/transient.rs` | The automatic single retry for a thread that a transient service error stopped. Its state lives on `ThreadMeta` (`retry_at`, `retry_cause`, `retry_stopped_at`, `retried`), so `thread_fsm.rs` does not change. |
| `hub/checkpoints.rs` | A checkpoint for each ended turn, and revert of files, chat, or both. A revert makes a checkpoint first, so the revert can itself be reverted. |
| `hub/comments.rs` | Diff comments: saved for each thread and sent to it as one batched review message. |
| `hub/handoff.rs` | Start fresh: a thread continues in a new pi session, in the same thread and worktree. It also keeps the threads an earlier Loom imported from a pi session: resume by file, no file snapshots, and Continue as new thread. |
| `hub/checks.rs` | The prompt library (global and per project) and each thread's safeguards (agent-verified, Advisor-escalated, mechanical HostCheck gates, and safeguards made from diff comments). |
| `hub/pr.rs` | Open PR, the opt-in push-and-open path beside the local merge, Merge PR, and the GitHub check before a local merge. |
| `hub/routing.rs` | Pure-Rust routing signal harvester wired into hourly `Hub::tick`, every 5 closed threads, probe catalog sync, and default-model switches (`projects/<slug>/routing/{stats.json,catalog_seen.json,log.jsonl}`). |
| `hub/schedule.rs`, `hub/power.rs` | Per-project recurring scheduler, IOKit `WillSleep`/`DidWake` power observer, stall-clock shift, single-nudge wake resume, budget/failure circuit breakers, and quiet away-digest routing. |
| `hub/diagnostics.rs` | Hub handlers for post-failure diagnostics, optional 1-shot AI diagnosis, idempotent 1-click fixes (`setup_cmd`, instructions, memory pitfalls, principle links), and atomic Undo. |
| `hub/principles.rs` | Hub handlers for `principles.json` linking, local doc editing, digest refresh, static-prefix formatting, and Undo snapshot restore. |
| `hub/links.rs`, `hub/waits.rs` | Land-order links between threads, and threads that wait for a peer's answer. `readiness.rs` derives the holds. |
| `hub/remote.rs` | Gated coordinator remote writes (push, merge PR, land, sync base) and the Land preview. |
| `hub/review_edit.rs` | One-line edits made from Review on a thread's worktree. |

## Testing

To run all unit and integration tests, run this command. It sets `GIT_CONFIG_GLOBAL=/dev/null` and runs against `fakeagent`.

```sh
./bin/agent-cli test -p loom-core
```

To run only the unit tests, or one integration suite:

```sh
./bin/agent-cli test -p loom-core --lib
./bin/agent-cli test -p loom-core --test hub_safety
```

## Test coverage

| Target | What it covers |
|---|---|
| `--lib` unit tests | Every top-level module except `lib.rs`, and the three `coordinator/` files. In `hub/`, 13 of the 25 files have unit tests. |
| `tests/hub_routing.rs` | Coordinator routing (answer in place, a new or an existing thread, suggestions), dispatch that runs once, and the fallback on failure. |
| `tests/hub_lifecycle.rs` | Permissions, stop, crash recovery, pause and resume, rate limits, merge, resolve, memory, library, and schedules. |
| `tests/hub_safety.rs` | Regression tests for slot accounting, fenced worktree setup, the thread-start guard, durable sending, and limit auto-continue. |
| `tests/hub_away.rs` | Hold-while-away catch-up and report batching while threads run. |
| `tests/hub_autopilot.rs` | End-to-end Auto-pilot Hub loop: Safeguards, Advisor routing, conflict rebase, PR push, and hard stop at ReadyToSign. Covers NeedsYou/Failed stop, circuit breaker, and human preemption. |
| `tests/hub_peer.rs` | Messages from one thread to another, and resume of failed threads. |
| `tests/hub_questions.rs` | Worker `AskUserQuestion` parking, option answers, composer replies, and skip. |
| `tests/hub_plan.rs` | The coordinator's plan: `update_plan` stores it, the UI receives it, and the next turn reads it back. |
| `tests/hub_steps.rs` | A thread's task list: `TodoWrite` calls (from Loom's bundled pi extension) become the thread's steps, shown while it works and kept after. |
| `tests/hub_pr.rs` | Opt-in Open PR flow, progress reports, missing-`gh` errors, and remote merge refresh. Proves Merge skips PRs already merged on GitHub. |
| `tests/hub_ux_review.rs` | UX review PR A regressions: landed vs. marked-done truth, Enter preemption, interrupted send recovery, code-thread preservation, and plain-English coordinator errors. |
| `tests/hub_phase2.rs` | The activity stream, usage-limit park and resume, composer send modes, per-turn checkpoints, and diff comments. |
| `tests/hub_phase3.rs` | Start fresh and the worker cap (project, Loom default, app-wide ceiling). |
| `tests/hub_phase3b.rs` | The prompt library, safeguards and their landing guard, safeguards from comments, and coordinator safeguard receipts. |
| `tests/agent_eval_env.rs` | `evals/agent-failures` uses the same worker brief and coordinator prompt that Loom sends. |
| `tests/audit_pr_host.rs` | Open PR takes its host and repository from `origin`, not from the `gh` defaults. |
| `tests/audit_signing.rs` | Loom merge commits never start an x509 or GPG commit-signing prompt. |
| `tests/audit_skills.rs` | Quoted YAML descriptions in `SKILL.md` frontmatter. |
| `tests/pbt_pure.rs` | `tear-pbt` property-based suites for `scope.rs`, `openui` (`loom-genui`), `report.rs`, and `thread_fsm.rs`. |
