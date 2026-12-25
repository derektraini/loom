# Changelog

What changed for someone who uses Loom, newest first. Releases, with their release notes and known issues, are on
[GitHub Releases](https://github.com/derektraini/loom/releases). The build history of phases 1 to 4 is preserved in git history.

## Unreleased (on `main`)

- **Turns that change many tests finish without a pause:** the check for newly skipped tests runs one `git diff` over the test files, where it ran one more for each changed test file.
- **Landing with Auto-pilot on is quicker:** when a thread lands, Loom looks once at which of its ready Auto-pilot siblings now lack the base. It used to ask git three or more times for each sibling, and the app waited.
- **The feature tour stays open:** If you picked a project and started the tour right away, the project could load late and close the tour.
- **Existing threads get new rules too:** After an update, a thread that you reopen reads the current instructions. Before, it kept the ones it started with.
- **The coordinator knows when it already sent a thread back:** A thread's report now quotes the message it answers, so a thread that stops the same way twice reaches you instead of being sent back again.
- **The Files tab rests when nothing changes:** while it was open, it read every thread's folder again every 10 seconds, which could take most of a core with 20 large worktrees. It now reads again only the folders that changed.

## 0.14.1 (2026-12-25)

Closes two gaps in the permission guard, fixes lost work, and speeds up large projects. Loom asks for permission more often than 0.14.0. Built from `main` after #32.

- **Commands inside another shell are checked:** `bash -c '…'`, `eval`, `env -S`, `$(…)`, backticks, `find -exec` and wrappers such as `timeout` and `xcrun` no longer hide a push, a merge or a delete outside the worktree from the permission guard.
- **A `$` or backtick in a file name no longer skips the check:** Write, Edit and Read of `/etc/a$b` ask as `/etc/ab` does.
- **Faster checkpoints in large repositories (`crates/loom-core/src/checkpoint.rs`):** A checkpoint reads only the files that may have changed, not the whole repository. Repositories under 2,000 files, and repositories that convert files (LFS, `text=auto`, `core.autocrlf`), work as before.
- **Queued messages stay in the file viewer's chat:** a message you sent there while the Coordinator was busy disappeared until the Coordinator read it. It now stays, marked "Queued".
- **Projects with hundreds of threads stay smooth:** drawing a frame no longer slows with the square of the number of threads in the project, resolved ones included.
- **Typing in the file viewer's chat works:** The message box next to an open file kept only the first letter when a thread was open behind it. It now keeps the focus while you type.
- **Less idle work with many threads:** ten times a second, Loom checked every thread of every project for a free slot, even with no scheduled job due. It now checks only when a job is due.
- **Lighter git work:** on a Mac that uses Apple's git, Loom starts the real git directly instead of going through the `/usr/bin/git` stub. Each of Loom's own git commands uses about a third of the CPU it did. Set `LOOM_GIT_SHIM=1` to keep the stub. A project whose environment sets its own `PATH` still gets its commit name from the git on that path.
- **Faster message search in `⌘K` (`crates/loom-core/src/search.rs`):** Searching a project's messages is about 10 times faster (about 10 to 30 ms at 200 threads) and uses much less memory. The results are the same.
- **Review opens faster with many new files:** Loom reads all untracked files with one `git diff`, not one for each file. Review no longer stops at 200 new files, and it shows new files with accents or quotes in their names. It loads up to 2,000 new files and 64 MB. If there are more, a last entry says how many are not shown and names the first 5.
- **Long threads write far less to disk:** Loom no longer writes a thread's whole transcript again each time a tool finishes. It adds the result to the file and writes the file whole when the turn ends. Each result is still saved to disk before Loom goes on, so a power loss costs no more than before.
- **Undo stays after a quick plan edit:** If you edited the Plan right after you pressed Undo, the new edit lost its own Undo button. It keeps it now.
- **Threads finish their checks:** A thread is now told to stay in its turn until its build, tests or gate end, and to keep their exit codes visible. When a thread stops with a check still running or work not committed, the coordinator sends it back to finish.
- **Shorter notes about question cards:** The coordinator names the thread and its recommended option, and leaves the reasons and the other options to the card.
- **Tooling notes stay smooth:** the open Tooling notes list no longer reads the project's repositories from disk for each note on every frame.
- **Delete Anyway keeps new files:** a worktree where a file appeared after its teardown ran stays on disk.
- **One damaged row no longer empties a conversation:** a row cut inside a character (a full disk, a crash) keeps the text that is left of it, and every other row still loads.
- **Project Settings keeps changes made elsewhere:** leaving the page saves only what you edited, never an older goal or setup command.
- **`loomctl update --stage-to` refuses a folder that is not Loom.app.** It used to delete what was there.
- **A report that quotes a code block arrives whole.**
- **Generated `Select`, `Radio` and `Segmented` controls take `{label, value}` options,** as the instructions to agents say.

## 0.14.0 (2026-12-24)

The Cross-Project Coordinator Messaging & Actions, Native HTML Review Bar & Side-by-Side Artifact Viewer, Sleep-Safe Scheduled Jobs, Phase 1 AI-Reviewed Permissions, Scoped Advisor Re-Review, Post-Failure Diagnostics & Lasting Principles, and Transcript Polish release. Built from `main` after #464 (covers #440 through #464).

- **`pi` from Homebrew:** Loom runs on the `pi` package (`brew install pi-coding-agent`, then `/login`). The default models are `google/gemini-4-argon` for the coordinator and `anthropic/claude-opus-5-5` for threads and the Advisor.
- **No Homebrew cask:** Loom installs with the one-line installer or the release DMG, and `loomctl update` upgrades it. The `loom-studio` cask and its tap steps are gone. `pi` still installs from Homebrew.
- **Inline artifact & HTML mockup preview cards in Coordinator chat (#463; `crates/loom-app/src/view/{viewer.rs,conversation.rs}`, `crates/loom-app/src/scenes/image_scenes.rs`):** When a thread produces HTML prototypes (`.html`/`.htm`) or design image artifacts (`.png`/`.svg`/`.webp`/etc.) in its turn-versioned outbox, Coordinator chat now renders a compact lifted preview card inside the reading column (`r.column`) anchored once to the thread's latest outcome (or `catch_up` / `ThreadCard`), with zero UI-thread filesystem reads, a 4-item cap (`+N more in Files`), a one-click `Open viewer` / `Close viewer` toggle for the side-by-side artifact viewer (t-0426), and a `Review Bar` button backed by `loom-app`'s `127.0.0.1:0` loopback server.
- **Direct replies and clickable remote thread pills on cross-project Coordinator cards (#464; `crates/loom-core/src/{model.rs,coordinator/{envelope,prompt}.rs,hub/{mod,coord}.rs}`, `crates/loom-app/src/{state.rs,scenes.rs,view/conversation.rs}`):** Added a quiet hover/focus `Reply` action on Coordinator messages and cross-project receipts (outgoing and incoming) that quotes the message into a compact bar above the composer, switches the fixed 20 pt `composer-header` target pill to `Reply to <Project>` with a depth-1 read-only hint (0 px footer shift, `Esc` or `×` cancels), and routes follow-up oneshots directly to the same target project via `Command::ProjectQuery { op: ProjectQueryOp::FollowUp }` while strictly preserving t-0429's `depth = 1` read-only schema and policy/trust gates. Relayed cross-project answers now resolve referenced remote threads (`RemoteThreadRef`), scrub raw `t-NNNN` IDs from displayed text, and render 1-click thread title pills (with live state dot) that switch to the remote project and open the thread immediately.

- **Scoped Advisor re-review, Blocker-only safeguard promotion, Auto-pilot rebase hygiene, and Review Advisor escape hatch (#461; `crates/loom-core/src/{advisor,autopilot,hub/advisor,hub/autopilot,hub/pr}.rs`, `crates/loom-app/src/{state,view/checks,view/mod}.rs`):** Pass 2+ Advisor reviews now run in Scoped Verification mode over prior findings and the incremental `prev_head..HEAD` fix diff instead of re-auditing unchanged branch code. Advisor safeguard promotion now escalates only `Severity::Blocker` or `Category::IrreversibleRisk` (capped at 5 `Origin::Advisor` safeguards per thread) while Major findings remain auto-fixable under `MajorAndAbove` without becoming hard merge blockers. Rebase-only stale safeguard refreshes no longer burn Review loops or trip the circuit breaker on settled `ReadyToSign` rebase churn. Review exposes 1-click inline `Confirm` and `Dismiss` on open `Origin::Advisor` safeguards plus a batch `Dismiss N Advisor checks` action (with Undo) when 2 or more are open.

- **Phase 1 AI-reviewed permissions (#455; `crates/loom-core/src/{perm_review.rs,model.rs,hub/threads.rs}`, `crates/loom-app/src/view/{thread,queue,settings}.rs`):** Added an opt-in, fail-closed 3-layer permission reviewer per project. Layer 0 enforces a non-negotiable Rust floor (never auto-allowing `scope::AlwaysAsk`, merge/pull ops, commit-signing overrides, credential exfiltration, `preTool` blocks, or `LoopGuard` trips — escalating merge/signing calls to manual `AlwaysAsk` cards so users keep agency while AI/rules/Auto never bypass them). Layer 1 applies flag-restricted deterministic presets (`Conservative` / `Balanced` / `Autonomous`) and per-segment narrow `Allow` / `Ask` / `Block` rule overrides persisted on `Project` and revocable in Project Settings › Workflow › Permission grants. Layer 2 runs an opt-in tool-free cross-model reviewer via `Provider::oneshot` (`effort: off`, strict JSON `allow|ask|block`, 4 s timeout failing closed to `Ask`, booked in `usage.jsonl` under `TurnPhase::PermissionReview`). Auto-approved and auto-blocked calls fold to 24 pt `settled_permission` receipts with 1-click Outline `Ask next time` / `Block` overrides and never enter `Needs you`; escalated cards show the reviewer's 1-line caution; in-flight reviews past 1 s show plain status words beside a still Bayer field with zero spinners and Single Focal Strand preserved.
- **Gated cross-project action cards (`spawn_thread` & `open_thread_in_project`) (#462; `crates/loom-core/src/{model.rs,coordinator/{envelope,prompt}.rs,hub/coord.rs}`, `crates/loom-app/src/{state.rs,urgency.rs,view/{conversation,queue}.rs}`):** When a read-only cross-project query surfaces an actionable blocker in another project, Coordinator can now emit `Action::ProposeProjectAction` (`spawn_thread` or `open_thread_in_project`) alongside Card B. Action cards always pin a Mix 2 Waiting Amber confirmation card (single Contrast `Start thread` / `Open thread`, Outline `Cancel`, no `Always allow` checkbox, human thread titles per The Title, Not the Id Rule) and surface in the `Needs you` rail. Read-only queries keep their default and `depth = 1` boundary; Hub executes cross-project writes only after explicit user confirmation and respects both projects' Project Settings › Workflow `Off` opt-out at proposal and confirmation time.
- **Cross-project Coordinator messaging (read-only oneshot + Card B) (#460; `crates/loom-core/src/{model.rs,store.rs,coordinator/{envelope,prompt}.rs,hub/{mod,coord,maint}.rs}`, `crates/loom-app/src/{state.rs,urgency.rs,theme.rs,scenes.rs,view/{conversation,queue,settings,sidebar}.rs}`):** Coordinators can now discover eligible active/paused sibling projects via a bounded `<other_projects>` block (display name + 1-line goal; projects set to `Off` and Archived projects are omitted) and propose bounded read-only lookups (`Action::ProposeProjectQuery`). Untrusted pairs and `AskEveryTime` projects gate on Card B (Mix 2 28×28 pt Waiting Amber `state_tile`, target project mark + name, ≥ 12/18 pt quoted outbound message, single Contrast `Send message`, Outline `Cancel`, unchecked `Always allow <From> → <To>` checkbox hidden under `AskEveryTime`) surfaced in the right `Needs you` rail. Approved or trusted-pair lookups execute a bounded read-only `Oneshot` (`Read`/`Glob`/`Grep`, `max_tool_turns = 3`, `ALLOWED_READ_ROOTS_ENV` set to target repos, no `actions` schema so `depth = 1` structurally) that works even when the target Coordinator is busy or Paused, bills usage to the requester under `cross_project_query`, animates only the centre composer's Single Focal Strand with `Asking <Target>…` (zero spinners), folds to a quiet 24 pt expandable receipt (0 px CLS) with a quiet collapsed 24 pt incoming receipt on the target (no unread dot or Coordinator wake-up), and delivers `Event::ProjectQueryDone` for synthesis. Added Project Settings › Workflow policy segmented control (`Allowed` | `Ask every time` | `Off`) and Trusted project pairs list with 1-click `Revoke` + `Undo` toast.

- **The terminal pane opens when many terminals start at once (#451; `crates/loom-term/src/session.rs`):** macOS sometimes refused a new terminal with `Unknown error: -6` when other terminals opened at the same moment, for example while agents ran many shell commands. Loom now tries again.
- **Coordinator usage popover with per-thread token share (#452; `crates/loom-app/src/{view/model_deck.rs,theme.rs,scenes.rs,scenes/lane_b.rs}`):** Added a quiet `composer-usage` trigger to the Coordinator composer footer (mirroring `thread_context_chip`, with progressive Advisor → Usage → Auto-pilot compaction so the Coordinator model picker never truncates and composer height has 0 px CLS). Clicking opens a right-aligned Floating popover (`coord-usage-popover`) showing project totals (tokens, cache hit, turns, cost) and a ranked "Threads using the most" list with plain neutral bars and tabular Geist Mono figures (`theme::tech`), clicking any active thread opens it, and "Usage in Settings…" jumps to Project Settings › Manage.
- **The Advisor reads the repository's own rules (#453; `crates/loom-core/src/advisor.rs`):** It gets excerpts of `PR_REVIEW_GUIDELINES.md`, `AGENTS.md` and `CLAUDE.md` as they are at the base commit, so a branch cannot change the rules that review it. Review says which files were checked.
- **git asks before it leaves the Mac (#453; `crates/loom-core/src/scope.rs`):** A thread's `git push`, a hook-skipping flag, or forced signing now shows a permission card every time.
- **PR review comments in Review (#453; `crates/loom-core/src/pr.rs`):** Review lists the open comments of the pull request. Untick the ones to leave out, then **Ask thread to address**.
- **Stacked pull requests move to the new base (#453):** When the parent lands, Loom moves the child's pull request on GitHub. Host rebase then replays only the child's own commits.
- **Usage by time, model and activity (#453):** Loom Settings > Advanced splits usage for the last 24 hours, 7 days or all time.
- **A silent model offers a retry (#453):** After 2 minutes with no output and no running tool, the thread offers **Retry turn** and **Switch model**. It does not interrupt by itself.
- **Fold 4+ adjacent settled outcome lines into a compact `'N threads'` disclosure (#454; `crates/loom-app/src/view/conversation.rs`, `DESIGN.md`):** Runs of 4 or more adjacent settled (`Done`/Merged) outcome lines in the Coordinator transcript now fold into a single 24 pt `"Done · N threads"` disclosure row aligned on the shared 20 pt dot rail with a muted title preview and chevron. Pressing opens a Floating popover in the overlay layer for zero CLS on expand (Escape restores focus; clicking any thread opens it immediately), while `Failed`, `Waiting on you`, `Ready for review`, and runs of 3 or fewer `Done` outcomes remain always visible.
- **Local-only per-project scheduled jobs with IOKit sleep-safe park/resume (#459; `crates/loom-core/src/{schedule.rs,hub/{schedule.rs,power.rs}}`, `crates/loom-app/src/view/{overview.rs,scheduled.rs,queue.rs}`):** Added recurring per-project schedules with human-readable presets (Nightly, Daily, Weekdays, Weekly, Every 4h, Hourly), macOS IOKit `WillSleep`/`DidWake` hooks (`Command::SystemWillSleep`, `Command::SystemDidWake`) that gracefully interrupt and atomically persist `SleepCheckpoint`, shift stall-watchdog wall clocks across sleep (0 false stalls), coalesce missed fires on wake, and resume paused `pi` sessions via a single app-written nudge without re-sending the prompt. Enforces `$1.50`/run and `$15`/mo caps via `usage::cost_delta`, a 3-failure auto-pause circuit breaker, max 1 scheduled worker slot with interactive thread preemption, quiet notification hours (`10 PM – 8 AM`), and read-only Research (or isolated worktree) defaults. Added `Scheduled` as the 3rd Overview tab (`Plan | Files | Scheduled`, fixed `640×560`, 0 px CLS, Five Inks) and routes clean runs into Coordinator's "While you were away" digest with 0 `Needs you` cards and 0 OS alerts.
- **Transcript polish: auto-collapsed long user bubbles, collapsible project memory diffs, and live inline PR chips (#457; `crates/loom-core/src/{model.rs,pr.rs,hub/coord.rs}`, `crates/loom-app/src/{prose.rs,state.rs,view/{conversation.rs,thread.rs,palette.rs}}`):** User message bubbles longer than 10 lines now auto-collapse with an inline `Show more` / `Show less` toggle anchored via `Tx::keep_on_screen` while preserving full `⌘C` copy and `⌘K` Messages search (auto-expanding on jump). Project memory saves and legacy `Saved to memory: …` lines now render as quiet collapsed-by-default `Updated project memory` disclosures showing an inline `+`/`−` diff well. Inline `PR #N` mentions in Coordinator and Thread prose now render as live clickable chips backed by Loom's local `PullRequest` cache, strictly using Loom's Five Inks (no purple).
- **Artifact viewer with toggleable side-by-side chat drawer (#456; `crates/loom-app/src/view/viewer.rs`, `crates/loom-core/src/html_review.rs`):** Upgraded the in-app artifact viewer to support both images and HTML prototypes (version pills + 1-click `Open in Review Bar` handoff to `html_review`), with an opt-in 360 pt Coordinator/Thread chat drawer sharing live drafts (`+ Cite file`, thread title switcher) that auto-hides below 821 pt panel width (`STAGE_MIN_W = 460 pt`) to uphold The Centre First Rule.
- **Post-failure "What was missing?" diagnostic & Lasting Principles shelf (#458; `crates/loom-core/src/{diagnostics.rs,principles.rs,store.rs,hub/{diagnostics.rs,principles.rs,threads.rs,mod.rs}}`, `crates/loom-app/src/view/{thread.rs,queue.rs,overview.rs,settings.rs,context.rs,files.rs}`):** Added a deterministic `<5 ms` local matcher over `setup.log`, failed tool stderr, stall cause, and `harness_issues` plus optional 1-shot AI diagnosis (`Command::Diagnostic`), surfaced as an inline Mix 2 diagnostic card (28 pt `state_tile`, recessed patch well, 1 Contrast `Apply & Resume` button, atomic Undo toast) in `thread-notices`, a fixed 1-line hint (`needs-missing:<tid>`) in the Right Rail Failed card, and 1-click fix actions in Overview › Tooling notes. Added a per-project Lasting Principles shelf (`principles.json` + `principles/*.md`, `Command::Principles`) supporting live repo links with hash-based staleness detection, Settings › General UI between Instructions and Memory, a pinned group in Overview › Files, and a bounded `<= 2,400 B` static-prefix Digest injected before `# Loom thread` in `compose_brief()`.

- **Shared HTML review server in `loom-core` and removal of experimental `blood/` UI & `loomctl bridge` (#445, #447, #448, #449; `crates/loom-core/src/html_review.rs`, `scripts/{bundle,dev}.sh`):** Kept the extracted `loom_core::html_review` server (used by `loom-app`), restored Rune (`crates/loom-app`) as the sole macOS UI in `scripts/bundle.sh` and `scripts/dev.sh`, and removed the experimental `blood/` port and `loomctl bridge` plumbing after live Atlas testing exposed structural Blood `ui` 0.0.19 host gaps (no selectable prose/selection citing, no native menu bar, no file drop, no text underline, no vertical slim-sidebar traffic lights).

- **Native HTML prototype review bar & turn-versioned outbox snapshots (#446; `crates/loom-core/src/{library.rs,model.rs,hub/threads.rs}`, `crates/loom-app/src/{html_review.rs,html_review_bar.js,prose.rs,view/{context.rs,files.rs}}`):** Outbox ingestion now keeps `library/artifacts/<tid>/<rel>` as latest while writing immutable turn snapshots under `library/artifacts/<tid>/versions/v<N>/<rel>` with SHA-256 deduplication and a 20-version retention cap; multi-version artifacts show `· N versions` in the Files tab. Clicking any thread-owned `.html`/`.htm` file in Files or transcript prose opens it via an ephemeral pure-stdlib `127.0.0.1:0` review server (zero new Cargo deps) with an injected Shadow-DOM review bar (`Interact` default ↔ `Annotate` with `Esc`, click-to-pin with active theme capture, `v1`/`v2`/Compare switcher, `sessionStorage` draft persistence, `batch_id` idempotency, 128-bit token + strict `Host`/`Origin` checks, authoritative Rust Unicode bidi/zero-width/tag sanitization, and direct `SendMode::Queue` delivery to the owning thread).

- **Agents know when to draw, and that Mermaid renders (#440, #442, #443; `crates/loom-genui/src/catalog.rs`, `crates/loom-core/src/coordinator/prompt.rs`):** The shared `openui` prompt section now opens with a visual-or-prose trigger table, native Mermaid guidance, and two copyable recipes (a `Metrics` + `Table` rollup and a `$var` form), and groups components by family. The Coordinator also learns not to draw what the queue rail or its native cards already show. Added local GenUI render-health telemetry and `r26` JSON score evals.
- **OpenUI card polish & sidebar/queue clipping hardening (#441, #444; `crates/loom-app/src/view/openui/{mod,tables,forms}.rs`, `crates/loom-genui`):** `Choice` options are now decision-card rows: the label leads, the description sits under it, the whole row is the button, `Recommended` is Loom Indigo and a `danger` option says "Destructive". `Card` takes `badge_tone`. A table cell that is only a status word (or `[[Word]]`) draws as a status pill. A plain `Table` shows "Copy CSV" only from 5 rows (`DataTable` always). OpenUI buttons, suggestions, submit and stepper controls are 24 pt (Regular). Hardened sidebar and Needs-you card clipping, wrapping, and bounds tests.
- **Test-suite and gate hardening (#450, #451):** Added exhaustive `thread_fsm` matrix and MBT corpus reachability guards, hostile VT torture/chunk-split/tiny-resize tests in `loom-term`, enforced `flaky.json` expiry dates and root doc byte budgets, and eliminated all three `flaky.json` test races.

## 0.13.1 (2026-12-22)

A hotfix. Built from `main` after #438 (covers #436 through #438).

- **One-shot `/release` host publish via Rex pane (#436; `.claude/skills/release/SKILL.md`, `scripts/release_checks.py`, `docs/releasing.md`):** Added `scripts/release_checks.py publish-plan` (resolving the main host checkout, absolute worktree release-notes path, Homebrew tap clone, and exact zero-placeholder host commands) and updated `/release` and `docs/releasing.md` so post-merge host-only publish steps (sync `main`, dry-run, signed tag with `needs_human` → `pane_wait` Touch ID handling, DMG, GitHub Release, Homebrew cask bump/push, self-swap-safe `/Applications/Loom.app` update, and `postflight`) are driven automatically via a Rex pane instead of stopping at manual shell commands.
- **Fix text overflow in sidebar project cards, collapsed rail hover cards, and Needs-you queue cards (#437; `crates/loom-app/src/view/{sidebar,queue,thread}.rs`):** Added `min_w(0.0)` / `shrink()` / `trunc::cut_plain` and rounded clipping to the collapsed sidebar hover card (`sidebar-rail-hover-card`) and expanded sidebar project rows so long `Waiting on you · answer "..."` lines truncate cleanly with ellipsis inside card bounds instead of bleeding across adjacent panes. Switched Needs-you queue card text containers (`AskUserQuestion`, decision questions, permission headings/scopes, autopilot reasons, stalled notices, safeguards, and review/coord-ask previews) and thread `AskUserQuestion` headings from `.wrap()` to `.wrap_anywhere().w_full().min_w(0.0)` so long unbroken tokens such as 64-char SHA-256 hashes and URLs wrap strictly inside card borders.

## 0.13.0 (2026-12-22)

The Generative UI & Mermaid Diagrams, Anchored Idea Constellation, Coordinator Land Queue, Quiet Core Thread Strip, Direction G Icon & Cobalt-Indigo Pop, Coordinator Overhaul, Blaze Fast Loop, and `/release` Skill release. Built from `main` after #434 (covers #381 through #434).

- **`/release` project skill, project-repo slash-skill discovery, and end-to-end release preflight/postflight checks (#434; `.claude/skills/release/SKILL.md`, `scripts/release_checks.py`, `scripts/release.sh`, `crates/loom-core/src/{skills.rs,coordinator/prompt.rs}`, `crates/loom-app/src/view/slash.rs`):** Added the 7-step `/release` project skill and wired project repository skill folders (`.claude/skills`, `.agents/skills`, `.pi/skills`) into Loom's slash-skill picker and Coordinator `<skill>` resolution. Added `scripts/release_checks.py` (`preflight`, `notes`, `postflight`) and integrated it into `scripts/release.sh` to deterministically verify docs drift, stale screenshots in `docs/images/`, `CHANGELOG.md` vs commits since the last tag, GitHub Release notes completeness, local `/Applications/Loom.app` updates, GitHub Release DMG + SHA-256 assets, Homebrew cask parity, and the `loomctl update --check` / `scripts/install.sh` update path.

- **Prune stale sandbox rebase pseudo-refs on Host rebase and turn end (#433; `crates/loom-core/src/{git.rs,hub/threads.rs}`):** Automatically cleans up stale `REBASE_HEAD` / `rebase-merge` / `rebase-apply` pseudo-refs left by sandboxed worker runs before host rebases and on turn completion so threads never get stuck in a false rebase-in-progress state.

- **Launch polish, security/hygiene hardening, ASD-STE100 copy sweep, and offline HTML prototyping kit (#427, #428, #429):** Hardened worktree isolation, PR/link safety, remote op persistence, and repo hygiene; polished onboarding, sidebar status, Quick Jump commands, popovers, and motion; refreshed all 10 README screenshots (`docs/images/`); synced docs and `loomctl` help/doctor/update with ASD-STE100 clarity; and added the lightweight offline HTML prototyping kit.

- **Exclude resolved, missing-worktree, and 0-file threads from Land Queue (`crates/loom-core/src/{land_queue.rs,hub/autopilot.rs}`):** Tightened `land_queue::is_candidate` to rely on `readiness::on_board(t)` (removing the `|| live_pr` bypass that admitted historical `Resolved` threads with stale `Open` PR metadata) and require a non-empty `cwd`, filtered out deleted worktree directories in `refresh_land_queue`, and rejected 0-file candidates in `candidate_from_thread` so the Land Queue card stays hidden unless at least 2 genuinely landable threads with file changes exist.

- **Fast-forward local `<base>` when primary checkout is on another branch & fix double-period PR merge message (`crates/loom-core/src/{git.rs,pr.rs,remote.rs,hub/{pr.rs,remote.rs}}`):** Post-merge local base updates and `SyncBase` now safely fast-forward local `<base>` via ancestor check + compare-and-swap `git update-ref` even when the primary checkout is on a different branch (without touching the checked-out branch or working tree), while still refusing dirty `<base>` checkouts, diverged `<base>` branches, in-progress rebases, or `<base>` checked out in another worktree. Fixed the trailing `..` punctuation in `Merged PR #…; local <base> not updated: …` status messages.

- **Fix OpenUI `Metrics` / `Metric` tile value overflow & sibling OpenUI/Improve text containment (`crates/loom-app/src/view/{openui/{charts,forms,mod,tables},improve}.rs`):** Constrained `Metric` label and value text with `.wrap_anywhere().grow(1.0).shrink().min_w(0.0)` and rounded tile clipping, stepped long-value strips (`> 10` chars) to 15 pt tabular mono with adaptive tile `min_w` (wrapping 4-tile verdict strips cleanly to a 2×2 grid while preserving 20 pt mono for short numeric KPIs), switched OpenUI `selectable` text to `wrap_anywhere`, bounded `Ring`/`DonutChart`/`ShareBar`/`AreaChart` labels & legends, `Table` captions, `Form` labels/`Select`/`Stepper`/`Slider` controls, and Improve tool receipts, and added the `openui-metrics-long` scene + containment regression tests.

- **Phase 3 generative UI evals:** Expanded `loomctl smoke r26` to an 8-case generative UI eval battery (`trend`, `endpoints`, `deploy`, `prosaic` restraint, and `Submit`/`Form` confirm enforcement).

- **Phase 2 card-scoped `$var` forms:** Added `Form` and `Submit`, 10 native controls, interactive `Checklist`, bounded validation, and an `Expand` modal.
- **Native Mermaid diagram rendering in Markdown replies (`rune-mermaid`):** renders 17 diagram types natively inside Markdown replies, streaming-safe with hover Copy and a code fallback.

- **Blaze fast edit loop, semantic workspace queries, and 4× faster Cargo incremental builds (`scripts/blaze.sh`, `scripts/env.sh`, `bin/agent-cli`, `crates/loom-fakeagent/src/lib.rs`, `crates/loom-core/src/builds.rs`, `docs/blaze.md`):**
  - Switched `scripts/env.sh` from `CARGO_INCREMENTAL=0` to `SCCACHE_ALLOW_INCREMENTAL=1` with `sccache`. Dependency caching stays shared across worktrees, and 1-function edits run ~4.3× faster (`loom-core` test `13.20 s → 2.93 s`, `loom-app` build `10.13 s → 2.38 s`).
  - Integrated [Blaze](https://github.com/indexable-inc/blaze) via `scripts/blaze.sh`, `./bin/agent-cli blaze`, and `./bin/agent-cli query` (`sigs`, `fields`, `callers`, `deps`, `rdeps` in 30–90 ms across all 8 crates). Added `--blaze` to `build --check` and `test` (`loom-core` check in 90–330 ms, focused tests in 0.72–2.21 s, `loomctl` in 40 ms), with ISA/build-script self-probes, fail-closed error reporting, and `.blaze/` worktree cleanup.

- **Anchor Thread Steps popover locally & streamline Thread Details (`loom-app/src/{layers.rs,scenes.rs,view/{thread.rs,model_deck.rs}}`):**
  - Detached `Steps` from `Thread details` into a 320 pt floating popover (`thread-steps-popover`) anchored under `thread-steps` inside `main-pane`. Escape returns focus to `thread-steps`, and 1-click switching works between `Steps` and `Details` (`⌃⌘I`).
  - Omitted the duplicate `Steps` block from `thread-details-popover` while `thread-steps` sits on the strip (section renamed to `PR & safeguards`). A collapsed `Steps` fallback row shows only when `thread-steps` is displaced.
  - Updated `collect_urgents` so unsettled Safeguards do not displace `Steps` while a thread is `Working`. Also hid `· N% cache` from the resting composer chip below 60% fill (still shown in the Context popover).

- **Generative UI extraction & Path A Phase 1 (`crates/loom-genui`, `loom-app`):**
  - Extracted the generative UI parser, evaluator, and catalog into `crates/loom-genui`. Shipped Phase 1: native GPU charts and metrics, `Table` and `DataTable`, `Notice`, `Tabs`, `Disclosure`, `Steps`, `Choice`, `Suggestions`, pure expressions, `@Copy`, and reply-once locking with Change unlock.
- **Coordinator Land Queue & Overlap Map (`loom-core/src/{land_queue.rs,git.rs,model.rs,hub/{mod.rs,autopilot.rs,pr.rs,threads.rs}}`, `loom-app/src/{state.rs,view/{queue.rs,board.rs},scenes/board.rs}`):**
  - Added pairwise file-overlap telemetry (`git::modified_files_against_base`), connected-component PR clustering, and recommended land order (`land_queue::compute`) using thread titles.
  - Rendered the **Land Queue** card in the right rail's `Ready for review` section when `>= 2` open PRs or ready threads exist. Shared file paths disclose progressively, and each row opens its thread.
  - Added an opt-in `"Land in order"` toggle (`Project.land_in_order`). Auto-pilot (`RebasePolicy::AtLand`) waits to rebase a conflicting PR until the earlier overlapping PR merges. Every merge stays user-gated.

- **Overview Files nested-repo/newest-200 scan cap, Escape-to-clear search, and Terminal 1-line menus (`loom-core/src/files.rs`, `loom-app/src/view/{files.rs,context.rs,terminal.rs}`):**
  - **F04 (Files scan exclusions & newest-200 folder cap):** skipped git checkout roots and nested `.git` checkouts plus `.app`/`.xcresult` bundles and hidden `.tmp`/`.temp`/`.cache` dirs in `scan_folder` and `view::files::source`, bounded research work-folder walks via shallowest-then-newest-directory BFS (`FOLDER_MAX_ENTRIES = 10_000`, `FOLDER_MAX_DEPTH = 16`) with an `O(FILES_PER_THREAD)` top-200 heap so huge trees never stall rescans or drop recent folders, and left code-thread `scan_worktree` untracked + tracked diff files uncapped so no changed or new file is ever silently truncated.
  - **F27 & F11 polish:** added Escape-to-clear in `files-search` without dismissing Overview, converted Terminal's repository-switcher menu to crisp 1-line rows clamped inside `main-pane`, added `.help()` tooltips on Terminal split actions, and aligned `Option as Meta`'s mode label in the trailing shortcut slot.

- **Audit Delta B UI/UX polish (`loom-app/src/{terminal.rs,view/{palette.rs,constellation.rs,conversation.rs,slash.rs,mention.rs,model_deck.rs,plan.rs,context.rs,terminal.rs}}`, `loom-core/src/plan.rs`):**
  - **F18 & F22 (Quick Jump & Idea Constellation polish):** centered the steady-height (`452 pt`) Messages empty/searching state with slug-aware loading detection and refined the always-visible thin Project signals scrollbar (`4/6 pt`) alongside `SCROLL_FADE` margins on both Constellation columns.
  - **F19 (Picker AX roles & `@` recency tiebreak):** exposed `listbox`/`option` roles on model and effort picker tiles in `model_deck.rs` and added `created`/newest-index tiebreaking for equal-timestamp Done threads in `mention::rank`.
  - **F20 & F27 (Plan sheet & Files Clear search):** counted completed `Later:` steps in `PlanDocument::progress()`, reconciled `To do` section badges (`"5 · 1 later"`) with the progress header so counts never disagree, folded `Goal` and all-done `Done` sections by default unless changed (tracking Goal prose hash `g|<sha256>` in `seen_keys`) or editing/proposed, and added an inline Clear (`×`) button in `Search files` plus an Outline `"Clear search"` button in the `"No files match"` empty state.
  - **F23 (Bottom Terminal branch & chrome):** displayed the repository's current git branch (read directly from `.git/HEAD` with zero subprocesses) in Tech beside the folder path on Coordinator and thread terminals, preserving `18 pt` (`PANE_RADIUS`) corners and `8 pt` (`TERM_GAP`) gap with no border or top rule.

- **Fix Audit Delta A Thread Details, Checkpoints, Report & Sidebar overlay tooltips (`loom-app/src/{layers.rs,view/{board.rs,checks.rs,dialog.rs,queue.rs,sidebar.rs,thread.rs}}`):**
  - **F02 remainder (Thread Details anchor & Close `×`):** anchored `thread-details-popover` horizontally to the `Details` trigger (`Align::Center`, clamped in `main-pane`) and added a 32 pt top-right Close (`×`) button beside the `⌃⌘I` hint.
  - **F27 (Checkpoints height, Report safeguard alignment & PR links):** added `Dialog::max_height(560.0)` so Checkpoints sizes tightly to content without blank void while scrolling above 560 pt; top-aligned `[✓] Verified` pills with line 1 of multi-line safeguard titles on Report cards; and linkified bare PR URLs in thread `Item::System` rows via `mention::linked`.
  - **F26 & F19 polish:** added `layers::has_non_modal_sidebar_overlay` so non-modal popovers also dismiss stale native sidebar `.help()` tooltips, wired `Shift+F10` keyboard context-menu activation on sidebar project rows, and grouped the Land preview header with `justify_between()` for clean wrapping in narrow rails.

- **Audit Fix 1/6 — Sidebar & Right Rail urgency sync, Details wrapping, Show fewer, intrinsic rail scope, A11Y, tooltips & polish (`loom-app/src/{theme.rs,layers.rs,bridge.rs,view/{sidebar.rs,queue.rs,board.rs,mod.rs}}`):**
  - **F01 (Urgency sync & no crushed `+1 ready`):** excluded pending Coordinator Land target threads from the sidebar's secondary `+N ready` count so `"Waiting on you · land …"` never crushes to `"la… · +1 ready"`, wired live optimistic `needs_you_safeguards_live` ticks into sidebar status, and unified `Status::NeedsYou` safeguard counts and cards across `This project` Right Rail, hidden-rail toolbar badge (`needs-badge`), and Sidebar.
  - **F09 (Details Land preview wrapping & `'Hide details'`):** wrapped `Land preview` notes (`Coordinator`, `Push`, `Sign`, `Force push`, blocker) at full width with `caption` line-height and added `.flex_wrap()` on its header so narrow rails never clip text or `Refresh`; renamed the collapse toggle from bare `"Hide"` to `"Hide details"` with a fixed `124 pt` `min_w` for 0 px CLS.
  - **F14 (Intrinsic rail `SegmentedControl`):** switched `needs-scope` (`This project | All`) from 100% stretched `.width(None)` + `.grow(1.0)` to intrinsic `.fit()` sizing with 0 px shift across scopes and urgent counts.
  - **F16 (`'Show fewer'` in expanded Done header):** mounted an inline `"Show fewer"` Ghost button (`needs-done-fewer`) in the `Done` section header whenever Done is expanded so users can collapse without scrolling past 300+ rows.
  - **F19 & F24 (Sidebar A11Y, tooltips & distinct icons):** mounted `sidebar-toggle` first in `AXWindow` tree order with `.paint_order(1)`, preserved standardized macOS shortcut tooltips (`· ⌘N`, `· ⌘K`, `· ⌘,`, `· ⌥⌘F`, `· ⌘;`) across expanded and collapsed sidebar controls and Project Settings, differentiated Loom Settings (`theme::GEAR`) from Project Settings (`theme::SLIDERS`), and added VoiceOver/AX custom actions (`"Show menu"`, Pin/Unpin, Customize, Project Settings) alongside `ShowContextMenu` on project rows.
  - **F26 (Clear stale hover tooltips on overlays):** added `layers::has_overlay` and cleared `sidebar_ui.rail_hover` and suppressed sidebar hover tooltips whenever any modal, sheet, menu, or popover opens.
  - **F27 (Rail optical polish):** increased bottom clearance between `In progress` row subtitle descenders and the 3 pt progress bar inside the fixed 64 pt card (`pt(6.0).pb(18.0)`), and demoted duplicate Right Rail Contrast `Sign & Merge` / `Land` buttons (including during Review load and inside expanded Details) to `Outline` while that exact thread's Review view is open in the centre pane.
- **Settings AX labels, Right Rail naming, calibration & Settings polish (`loom-app/src/{lib.rs,icons.rs,theme.rs,view/{settings.rs,loom_settings.rs,palette.rs}}`):**
  - Added explicit human-readable `.label(...)` strings to every `Select` control in Project Settings and Loom Settings so VoiceOver/AX never exposes raw kebab-case keys.
  - Unified the Right Rail name across View menu (`Toggle Needs You`, `⌥⌘I`), Quick Jump (`Toggle Needs you`), and toolbar (`Show/Hide needs you`), replacing Quick Jump's conflicting `Toggle Overview` and View menu's `Show/Hide Queue`.
  - Flipped Workflow's `Pause calibration` switch to positive `Routing calibration` (ON = Active, OFF = Paused), added friendly model + provider names (`Claude Opus 5.5 · pi`) on routing calibration rows, replaced raw `acceptEdits` in Permissions helper copy with plain English, and gave Visible models friendly provider headers (`Anthropic`, `Google`) sorted by family and version.
  - Added `Checkpoints…` ellipsis, `Project › Idea Constellation` (`⇧⌘I`), `Help › Start Interactive Tour`, and native macOS `⌘` shortcut glyphs in Settings tooltips.
  - Moved floating status lines (macOS notification permission, `loomctl` PATH status) inside their parent cards, moved `gh` into a dedicated `Detected tools` card, added a `Usage` section heading in Advanced, aligned Manage › Usage effort columns with comma-grouped USD and `B` token suffixes (`$2,710.93+`, `5.57B tokens`), and replaced `10 OKLCH tints` with `10 color tints`.
- **Audit Fix 5/6 — Coordinator escaping, Land receipts, Composer popovers, Constellation & Quick Jump (`loom-app/src/{prose.rs,trunc.rs,view/{conversation.rs,model_deck.rs,constellation.rs,palette.rs,mention.rs,slash.rs}}`, `loom-core/src/{files.rs,search.rs,hub/maint.rs}`):**
  - Fixed backslash-escaped parentheses (`\(Option A\)`) leaking into `loom-thread:` prose links by leaving `(` and `)` unescaped in `prose::escaped` (avoiding Rune's inline LaTeX math parser) and unescaping explicit `\(` / `\)` in `loom-thread:` link labels (F06).
  - Updated settled merged Land/MergePr remote-op cards to replace stale `"PR #N open"` with `"PR #N merged"`, drop the `"Irreversible"` warning pill, and tint the card icon tile and `"Merged PR #N on GitHub."` receipt in Ready Green instead of Waiting Amber (F07).
  - Anchored Model, Effort, Advisor, Auto-pilot, and Context composer popovers clear of the active text input and eyebrow header row while preserving horizontal chip alignment (Auto-pilot and Context right-aligned to their trigger chips); sized Advisor and Auto-pilot `SegmentedControl`s intrinsically with `.fit()`; relabeled Auto-pilot's `"Pause all"` to `"Turn off"` when 0 threads are active; fixed the Advisor settings tooltip (`"Open Project Settings › Workflow · ⌘;"`) and Memory tidy notice path (`"Project Settings › General › Memory"`); and resolved bare usage-ledger model slugs like `"gemini-4-neon"` to friendly display names (`"Gemini 4 Neon"`) in the Context popover header (F08, F14, F15, F26).
  - Hardened Idea Constellation with an immediate standard Overlay scrim (`scrim-dark 45%` / `scrim-light 28%`), thread-title resolution for `Recent Arc t-NNNN` and `@t-NNNN`, plain-text Markdown stripping, an always-visible subtle scrollbar + edge fade on Project signals, an accurate signal-count key hint (`1–6 for first 6, scroll for more`), and explicit Outline button chrome on disabled `"Weave Crossover"` (F13, F22).
  - Held Quick Jump Messages modal height steady (0 px vertical jump) during async search, replaced `"0 results"` with `"Searching…"` while loading, dropped redundant `"Message"` pills in Messages scope, stripped Markdown and resolved `@t-NNNN` IDs with word-boundary snippet cuts, ranked active-project threads ahead of other projects' Done threads in empty-query `All`, sorted all `@` Done threads (`Idle` + `Resolved`) together by most-recent activity, bounded AX text and hover tooltips on thread cards and slash-skill rows, and unified picker footer hints to `"↑↓ move · ↩ pick · Esc close"` (F13, F18, F19, F26).
- **Thread Details (`⌃⌘I`), build-reuse titles, Checkpoints height, & Report/system row polish (`loom-app/src/view/{thread.rs,dialog.rs,checks.rs}`):**
  - Anchored `thread-details-popover` to the trailing edge of `thread-strip` (instead of floating centered over the transcript), added a top-right Close (`×`) button next to `⌃⌘I`, added a 12 pt trailing scroll gutter so the vertical scrollbar never overlaps `Copy`/`Open` controls, bounded `thread-safeguards-list` to 168 pt, and auto-scrolled expanded Safeguards/Steps blocks into view so all sections stay reachable.
  - Resolved `Reused the build of t-NNNN` system rows to display the source thread's clickable title (or `"a previous thread"` if removed) instead of a raw thread ID, and rendered bare URLs in thread system rows (such as PR links) as clickable links.
  - Sized the Checkpoints modal to its content up to 560 pt max (`Dialog::max_height`) so 2-checkpoint threads have no blank bottom void, and top-aligned Report card safeguard receipt pills (`[✓] Verified`) with line 1 of multi-line safeguard titles.

- **Inline 'All clear' header for empty Needs you queue (`loom-app/src/view/queue.rs`, `DESIGN.md`):**
  - Removed the redundant empty-state row (`QueueRow::Empty(EmptyKind::NothingNeedsYou)` and `AllRow::Empty`) when threads exist, eliminating the `"Needs you / Nothing needs you."` copy echo while preserving `"No threads yet…"` on 0-thread projects.
  - Updated `needs_you_head` (fixed 40 pt `RAIL_HEAD_HEIGHT`) to render a Muted Ink check icon (`theme::CHECK`) + `"All clear"` on the left and a truthful live Tech summary on the right (`1 ready · 2 working`, `3 done`, or `All quiet`) in both `This project` and `All` scopes, preserving `"N new"` hover-hold and floating close buttons with 0 px layout shift on `0 → 1` urgent item transitions.
- **Fix P0 live UI/UX audit bugs (`loom-app/src/{urgency.rs,state.rs,view/{sidebar.rs,queue.rs,thread.rs,advisor.rs,files.rs,context.rs,overview.rs}}`, `loom-core/src/files.rs`):**
  - **F01 (Sidebar vs Right Rail urgency sync):** unified pending Coordinator remote-op urgency (`urgency::pending_remote_ops` + `UrgentKind::PendingRemoteOp`) across Sidebar, Right Rail (`This project` and `All`), hidden-rail toolbar badge (`needs-badge`), and Dock badge so pending Coordinator Land/Merge/Push/Sync cards never diverge from `"Nothing needs you."` or hide the toolbar attention badge.
  - **F02 (Thread Details `⌃⌘I` clipping):** added a 16 pt right-hand scroll gutter inside `thread-details-popover` so the 14 pt vertical scrollbar never overlaps `Copy`, `Open`, `Hide`, `GitHub`, or `Turn on` controls, removed nested Steps scrolling in favor of a single smooth `thread-details-scroll` viewport, and scrolled newly expanded Safeguards/Steps blocks into view so Runtime & automation is always reachable.
  - **F03 (Review Advisor Walk through dead-end):** clicking `Walk through` now expands the Advisor findings card, displays out-of-diff and locationless findings inline with a clear outside-diff note and `Fix this`, and provides an `Exit` control in the receipt header alongside `Prev`/`Next`.
  - **F04 (Overview Files build/cache exclusion):** expanded unambiguous build/dependency/cache directory exclusions (`is_excluded_dir_name` / `is_excluded_rel_path`) for folder and untracked scans while preserving tracked `git diff` edits and real source dirs (`pkg`, `env`, `out`), added `.gitignore` pruning in `scan_folder`, skipped scanning registered repo roots for repo-less threads, kept explicitly added Library items unfiltered, and unified `context::total_count` across Overview tabs, Right Rail footer, and rows.
- **P1 Review, Menu & Accessibility polish (`loom-app/src/{lib.rs,view/{settings.rs,loom_settings.rs,review.rs,terminal.rs,palette.rs,mod.rs,queue.rs}}`):**
  - Replaced raw internal keys (`settings-*`, `loom-settings-*`) with human-readable accessible `.label(...)` names across all 27 `Select` controls in Project Settings and Loom Settings.
  - Removed the duplicate diff gutter comment trigger so each diff line exposes one keyboard-focusable, file/line-scoped Comment button alongside Edit, pinned wrapped-mode row action slots with a line-matched hover backdrop to reclaim full wrapped line width, and cleared `KNOWN_DUPLICATES` in `ui_a11y_bridge`.
  - Converted Review's and Terminal's `⋯` overflow menus to crisp 1-line rows (~232 pt) with `.help()` tooltips and section dividers, and right-aligned Terminal's `⋯` menu inside `main-pane`.
  - Unified right-rail naming around **Queue** across the native View menu (`Toggle Queue`, `⌥⌘I`), Quick Jump (`Toggle Queue`, replacing `Toggle Overview`), toolbar toggle (`Show Queue` / `Hide Queue`), and AX `region` landmarks.
  - Lifted the rigid 136 pt `.max_w` cap on Review's `review-branch` chip so branch names use available strip width before middle-truncating.

- **Constellation Toolbar Nexus Pill for background tasks (`loom-app/src/{state.rs,scope.rs,view/constellation.rs,view/mod.rs,view/conversation.rs,scenes.rs}`):**
  - Relocated the Idea Constellation trigger (`constellation-trigger`, `⌘⇧I`) out of the Coordinator composer eyebrow into the leftmost slot of `main_toolbar`'s trailing cluster (before Terminal, Settings, and Needs you) across both Coordinator and Thread views, so leftward pill expansion causes 0 px CLS on sibling toolbar controls at 1280×800 and 900×560.
  - Added all 4 background-task states using Loom's Five Inks: Idle/Cached (quiet 24 pt icon button + faint cached count), Weaving/Remixing/Steering/Refreshing (Loom Indigo 24 pt pill with verb-first label and static dot under Reduce Motion — no second Strand bar, no spinner), Arrived while away (Ready Green 24 pt pill backed by `ConstellationState::unseen_arrival` with zero generic completion toast; clicking opens Constellation focused on the new strand and clears `unseen_arrival`), and Error while away (Failed Red 24 pt pill opening directly to inline Retry with local signals intact).

- **Constellation Outcome Tracking, Signal-Weighted Ideas & Advisory Routing Hints (`loom-core/src/{ideas.rs,routing.rs,store.rs,hub/plan.rs}`, `loom-app/src/view/constellation.rs`):**
  - Persisted lightweight Idea lifecycle telemetry (`shown`, `launched`, `dismissed`, and one-time `landed` on merge via `ThreadMeta.idea_lineage`) in `projects/<slug>/ideas_outcomes.jsonl` keyed by `lens` and signal source kind (`pipeline`, `pitfall`, `decision`, `arc`, `hub`, `friction`), with Dismiss Undo rolling back the matching `dismissed` entry.
  - Injected a compact, deterministic rolling `## Signal engagement (rolling history)` summary into Constellation synthesis digests so future generations prioritize signal source kinds the user acts on while keeping all 4 Creative Lenses represented.
  - Surfaced an advisory, non-binding per-archetype `(provider, model)` routing hint strip (`constellation-routing-hint`, fixed 20 pt height) inside the Constellation Quiet Inspector Dock derived from `<routing_calibration>` EWMA metrics, preserving 0 px filament jump across strand switches without overriding model or effort.
- **Fix dropped frames during prompt improving (`loom-app/src/scope.rs`):** wired `scope::btw_bar` (used by the prompt-improving Depth Slip and `/btw` card) to `s.scope_live` (`rune::canvas_with_live`) so its Strand dot-scope bar repaints smoothly at 30 fps without full-view rebuilds, instead of dropping 29/30 frames and only jumping once per second on elapsed-time updates. Preserves exact visual appearance and Reduce Motion freeze.

- **Forward-Looking Ideas Engine & V2 Anchored Loom Constellation (`loom-core/src/ideas.rs`, `loom-core/src/hub/plan.rs`, `loom-app/src/view/constellation.rs`):**
  - Split local `ProjectSignal` extraction (<10 ms from `memory/hubs/*.md`, `pitfalls.md`, `decisions.md` + `rejected_alternatives`, `friction.jsonl`, `pipeline.jsonl`, and last 15 landed threads) from `Effort::Medium` synthesis across 4 Creative Lenses (`NextLeap`, `FrictionKiller`, `WildCard`, `Unfinished`) and 4 `SynthMode`s (`Default`, `Steered`, `WeaveCrossover`, `RemixIdea`), with ColdStart starter sparks on 0-thread projects.
  - Fixed `filter_duplicate_ideas` to preserve forward-looking ideas citing past `t-NNNN` threads in `why_now` or `prompt`, deduplicating active and dismissed titles only and validating structured `signal_ids` lineage.
  - Replaced the Ideas popover with the V2 Anchored Constellation modal sheet (`ConstellationPhase` single-owner enum): 3-column canvas with live measured scroll-synced Bezier filaments converging at Loom's `u = 0.56` Strand nexus, click-2-to-weave crossover with dashed hover ghost preview, fixed bottom Quiet Inspector & Action Dock (0 px filament jump, untruncated pitch, collapsible prompt preview, single Contrast Start thread CTA, Discuss, Park in Plan with Undo, Remix, Dismiss with Undo), `<520 pt` narrow linear lineage stack fallback, and 0 ms keyboard shortcuts (`⌘⇧I`, `↑/↓`, `1–6`, `W`, `R`, `D`, `P`, 2-stage `Esc` with focus return) with Reduce Motion parity.

- **Quiet Core 40 pt thread header strip, Floating Thread Details popover (`⌃⌘I`), listening-ports hygiene, and clean `⋯` actions menu (`loom-app/src/view/thread.rs`, `loom-core/src/procs.rs`):**
  - Replaced `StripPlan` with a fixed max-4-slot Quiet Core 40 pt thread strip: leading `[State pill]` + at most 1 live Escalator chip (unsettled Safeguards → Auto-pilot tripped/needs you → clickable PR CI failing/conflicts/behind local `↗` → blocking Stack hold → active Working Steps); trailing `[Details]` (`⌃⌘I`, semantic dot + `+N` only for additional urgent items) + `[Review]` Contrast CTA + `[⋯]`.
  - Added the 356 pt Floating `thread-details-popover` (Escape focus return to `thread-details`, clamped inside `main-pane`, zero nested popovers) housing Workspace & Provenance (copyable branch, Back to research with full parent title, inline Stack layers), PR/Safeguards/Steps (inline expandable), and Runtime & Automation (filtered listening ports, Auto-pilot controls, Quiet reports toggle).
  - Filtered Loom/agent PID trees (`pi`/`claude`/`node` agent runtime) and unlabeled macOS ephemeral ports (`>= 49152`) out of `ProcessTable::listening_ports_for` while preserving user dev servers in `⌘J` Terminal and external terminals; removed the standalone ports pill from the thread strip.
  - Trimmed the `⋯` Thread Actions menu to crisp ~224 pt single-line native Mac rows with tooltips instead of paragraph prose, shortened labels (`Fork worktree…`, `Reveal in Finder`, `Checkpoints…`, `Copy thread ID`), omitted duplicate `Review changes` when the strip Review CTA is visible, and moved Quiet reports and Auto-pilot toggles into Details.
- **Remove full-prompt hover tooltip on Coordinator thread cards (`loom-app/src/{trunc.rs,view/conversation.rs}`):** hovering the truncated prompt preview subtitle on Coordinator thread-start cards (`thread-card:<id>:asked`) or suggested-thread rows (`suggest:<n>:prompt:<i>`) no longer spawns an oversized full-prompt tooltip window. Single-line/three-line truncation, title `<title> · <id>` tooltips, and click-to-open-thread behavior are unchanged.

- **Build swap relaunch retries (`loomctl/src/cmd/update.rs`):** relaunching Loom after a Local ToT swap or `loomctl update` now retries `open -a` with backoff (0.25 s to 2 s). This stops a transient LaunchServices error -600, raised while the old Loom is still shutting down, from rolling back a healthy new build.

- **Rename Proactive Ideas to Ideas & fix stale/duplicate suggestions (Option B):**
  - Renamed all user-facing "Proactive ideas" / "Proactive Ideas" copy to **Ideas** across the Coordinator popover, tooltips, What's New, `README.md`, `docs/keys.md`, and `scripts/check_design_rules.py`, with an honest empty state when open work is already tracked or decided.
  - Upgraded the tool-free Ideas digest (`loom-core/src/hub/plan.rs`) to use `brief_index(&[], 4_000)`, include Plan `## Done` (last 25), `## Decisions`, and `## Loose threads`, split thread slots (up to 12 active + 25 newest Done) with pre-suppression of covered idle Research threads, and deterministically post-filter duplicates against all project threads, Plan `## Done`/`## Decisions`, and dismissed titles.
  - Persisted per-project dismissed Ideas titles in `ideas_dismissed.json` (capped at 50) via `Command::DismissIdea`, paired with a 1-click **Undo** toast that restores the card and removes the dismissal entry.
- **One-command release script (`scripts/release.sh`, `scripts/dist.sh`, `docs/releasing.md`):**
  - Added `scripts/release.sh` to wrap the v0.12.0 release flow without Developer ID notarization (`scripts/dist.sh --no-notarize`): verifies clean `main` matching `origin/main`, runs `./bin/agent-cli gate` (or `--skip-gate`), builds the release `Loom.app` and DMG, verifies SHA-256, prepares/validates GitHub Release notes (`scripts/release-notes.sh` or `--notes-file`), creates and pushes `vX.Y.Z`, publishes the GitHub Release with DMG + `.sha256`, and updates `Casks/loom-studio.rb` via `scripts/update-cask.sh` (with optional `--tap <path>`). Supports `--dry-run` to check every step safely without mutating tags, GitHub Releases, or the Homebrew cask.
- **Coordinator prompt-caching, hop/repair reliability, visibility, and Hub performance overhaul (`loom-core/src/coordinator/{prompt,envelope,digest}.rs`, `loom-core/src/hub/{coord,checks,away,remote,mod}.rs`, `loom-engine/src/pi.rs`):**
  - **KV-cache prefix stability & packet hygiene:** split static/slow project context (`<openui>`, instructions, `<settings>`, routing rules/calibration, `<repos>`, `<preferences>`, `<library>`) into `system.md`, reordered dynamic user-prompt sections by mutation frequency (`<plan>` → `<memory_index>` → chunk-aligned `<recent_conversation>` → `<threads>` → `<plan_updated>` → `<event>`), replaced per-minute thread ages with coarse buckets and stable `(rank, id)` sorting, removed duplicate PR summaries, and fixed `Workspace::InRepo` being labeled as `"research"`.
  - **Hop integrity, repairs & bounded events:** accumulated read digests across hops while preserving `CatchUp`/`ThreadReports` framing, added final-hop notices at `MAX_HOPS`, attached in-place repair guidance with clipped bad output without dropping fetched digests or losing report batches, recorded `raw_output` in failed turn journals, bounded event bodies at 24K chars, and re-queued preempted background read batches cleanly.
  - **Outcome truthfulness, Auto-pilot/Advisor visibility & schema hardening:** exposed `<threads next="t-NNNN">`, `freeze_new_threads`, `autopilot`, `advisor_review`, `safeguard_nudge`, thread route/git/Auto-pilot/Advisor metadata, and open `RemoteOp` cards; deferred `start_queued()` and ran `UpdatePlan` after `StartThread`s; routed Coordinator `send_to_thread` through `AskUserQuestion` resolution; paused Auto-pilot on Coordinator `stop_thread`; quieted routine `RemoteOpDone` wakeups; added in-turn `loom_respond` required-field validation, schema enums, and top-level `partial_say` parsing; scoped `safeguards_by_thread`/advisors to shown candidate threads, indexed `dispatch.jsonl` in memory, capped Coordinator tool turns (`6`) with `LOOM_ALLOWED_READ_ROOTS`, fixed `checkin.told` stamping and report-debounce ceiling, and stepped down effort for routine `thread_reports` turns.
- **Direction G (Multi-Filament Knot) app icon & launch mark (`scripts/make_icon.py`, `assets/Loom.icns`, `assets/LoomDev.icns`, `docs/images/app-icon.png`, `crates/loom-app/src/dither.rs`):**
  - Replaced the app icon with Direction G (Multi-Filament Knot): two symmetric bundles of three parallel silk filaments in Warm Linen (`#faf8f4`) and Cobalt-Soft (`#849eff`) interlacing at four over-under crossings on a Warm Charcoal / Cobalt-Indigo macOS squircle, plus a coalesced `--small` ribbon master for 16 and 32 px slots and matching Loom Dev (`--dev`) icon.
  - Aligned the in-app launch mark (`dither::mark_density`) to the same ±45° interlaced elliptical knot geometry with over-under crossing modulation.
- **Auto-pilot settings, faster pipeline, and rebase reliability:**
  - **Clean popover & beginner-first settings:** simplified the Coordinator Auto-pilot popover to `Enable`, `Advisor notes to act on`, and an `Advanced settings…` button that jumps straight to Loom Settings › Agents (or Project Settings › Workflow when the project has overrides) with the Auto-pilot section expanded. Loom Settings › Agents and Project Settings › Workflow now use instant segmented controls, live policy descriptions, a live Pipeline Preview strip ending at `Sign & Land`, and a collapsible `Advanced` disclosure (`Max retry loops`, `Rebase timing`, `Fix failed verification`) with a compact collapsed summary.
  - **Faster Advisor-first batched pipeline:** Auto-pilot now evaluates Advisor first and bundles open or stale safeguards into the Advisor or verification fix turn instead of spending extra pre-Advisor turns, skips redundant rebase checks before Advisor finishes and under `At Land`, and carries forward passing Advisor reviews across clean rebases.
  - **Warm sessions & reliable host rebases:** clean host rebases keep the worker session warm without burning a worker turn or retry loop (while preserving duplicate-failure breakers), suppress redundant conflict wakeups under `At Land` while surfacing deferred rebase status in tooltips and popovers, escalate failed host rebases cleanly to human attention instead of stalling, track verification failures accurately, and add retry context to repeated fix turns.
- **Option C Cobalt-Indigo Pop + Crisp Tints — Light & Dark parity (`loom-app/src/{theme,scope,icons}.rs`, `DESIGN.md`):**
  - Updated the Cobalt-Indigo ladder across both themes (`indigo::CORE` `#2c45dc`, `indigo::CONTRAST_LIGHT` `#1e2d8a`, `indigo::DEEP` `#181a4a`, `indigo::BRIGHT` `#3b50df`, `indigo::SOFT` `#849eff`, `indigo::PALE` `#bed0ff`), lifted Light mode cards (`linen_light::CARD`) to `#ffffff`, and kept dark Warm Charcoal planes untouched.
  - Replaced light-mode Strand dot-scope black-mixing with an OKLab chroma-preserving deep core (`L * 0.84, a * 1.12, b * 1.12`), tuned light (`0.52 / 0.08 / 0.14`) and dark (`0.78 / 0.15`) curve/unlit/halo, recessed composer `Inks::well` to `theme::rail(k)` (`#f1efea` light / `#161519` dark), and wove a 3-filament harmonic cord (`[1.0, 0.74, 0.56]`, base `0.56`) for 1-thread active Coordinator `BraidedScope` strands (base `0.52` for `n >= 2`).
  - Lifted the 9 chromatic project identity tints in `icons::tint_colors` to crisp in-gamut OKLCH chroma while maintaining >= 4.5:1 WCAG AA contrast in Dark and Light themes.

## 0.12.0 (2026-12-18)

The Cross-Project Triage, Warm Linen & Comfortable Density, 56 pt Icon Sidebar, Proactive Ideas, Native Prompt Improvement, Auto-pilot Rebase-Once & Verification Remediation, and Review Intelligence release. The right rail gains a pinned `This project | All` cross-project Needs-you scope switcher with an All-Projects Pulse card, in-place background-project actions, and unified Dock / `⌘]` / `⌘K` urgency; the workspace adopts the Warm Linen & Aizome Indigo Dark/Light palette, Comfortable default reading density, Adaptive 2-Line Status-First sidebar rows, a 56 pt icon-only collapsed sidebar with vertical macOS traffic lights, and a 32-symbol × 10-tint project icon/color picker; the Coordinator adds a 1-click manual Proactive Ideas light-bulb popover (`⌘⇧I`) and native read-only Prompt Improvement (`⇧⌘P` / `/better`) with a recessed Depth Slip and 1-click Undo; Auto-pilot adds fast host-side Rebase-Once (`AtLand`), per-phase pipeline telemetry, and optional Verification failure remediation; Review adds explain-first diff ordering, Advisor step-through walkthroughs with `Fix this`, narrow 1-line inline nit edits, comment re-anchoring, progressive key-value Safeguard evidence disclosure, a verification artifact gallery, viewport-bounded header scrolling, and two-step `Sign & push PR` landing; threads gain Fork into worktree, GitHub PR checkout & stack chips, per-thread Context X-Ray & opt-in prompt snapshots, listening TCP port chips, declared-write per-turn ledgers, decision-gated research options, and a recessed `/btw` Off-the-Record Slip; `⌘K` gains full-text `Messages` search with typo tolerance and frecency; safety circuit breakers fail closed on unknown tools, 5-repeat loops, 3-denial turns, and damaged `checks.json`; Settings › Advanced adds Local ToT build-and-swap + revert to latest release; and a 4-PR Clippy ratchet denies `unwrap_used`, `expect_used`, `panic`, `unreachable`, and `too_many_lines` workspace-wide. Built from `main` after #378. (`0.11.0` was intentionally skipped — no `v0.11.0` tag or release was cut; `0.12.0` follows `v0.10.0` directly and covers all changes from #334 through #378.)

### Cross-project triage, Warm Linen & Comfortable density, 56 pt sidebar, Proactive Ideas, & Prompt Improvement (#368, #369, #370, #371, #372, #373, #374, #375, #376, #377, #378)

- **Pinned Needs-you scope switcher, unified All spine, and Dark-mode segmented control elevation (`loom-app/src/{theme.rs,view/queue.rs}`, `loom-app/tests/{ui_keyboard_and_titles.rs,ui_phase3b.rs}`):**
  - Pinned a fixed 40 pt scope header (`needs-scope-head`, `y = 0`, above the anchor card) in both docked and floating Right Rail layouts whenever `projects.len() >= 2` (single-project hiding preserved), using a full-width fixed segmented control (`This project | All`) with an inline urgent count badge inside `All`'s half so `needs-scope` has zero Δx/Δy/Δw shift across `ThisProject <-> All`, docked/floating layouts, and urgent count changes.
  - Replaced the empty Coordinator slot in `All` mode with an **All-Projects Pulse** anchor card (project count, active/urgent/ready summary, and project mark dots), kept `Needs you` and `Ready to land` ranked first, appended cross-project `In progress` and `Recent done` (top 3 across projects with compact project tags), and retained the persistent bottom footer.
  - Fixed `theme::segmented_kit` in Dark mode so segmented controls use a recessed `bg_deep` (`#131216`) groove and a softly lifted `layer_02` (`#292732`) active thumb with `border_weak` seams instead of an inverted dark hole with a `border_strong` cage, verified with Dark + Light OKLab elevation and `>= 12:1` / `>= 5:1` contrast unit tests.
- **Isolate hover, cursor, tooltip, and click hit-testing on non-modal composer popovers (`loom-app/src/view/{mod,conversation,model_deck,mention,slash}.rs`, `loom-app/tests/ui_composer_polish.rs`):**
  - Added a pinned `.a11y_hidden()` full-bleed `popover_hit_shield()` behind the children of `proactive-ideas-popover`, the composer footer popovers (`model-deck`, `effort-deck`, `advisor`, `autopilot`, `thread-context`), and the `@mention` / `/slash` popups so hovering or clicking padding and gaps inside a popover never bleeds cursors, link preview tooltips, or clicks through to conversation elements behind it, while keeping popover controls interactive and AccessKit roles clean.
- **Comfortable default density, Warm Linen & Aizome Indigo palette, and Adaptive 2-Line Status-First sidebar rows (`loom-core/src/{model,hub/mod}.rs`, `loom-app/src/{theme,state,compose,view/{mod,loom_settings,conversation,thread,activity_rail,model_deck,improve,sidebar}}.rs`, `DESIGN.md`):**
  - Added **Comfortable** (default) and **Compact** reading density toggle (`Density`) in Loom Settings › General: Comfortable uses a 720 pt column, 32 pt gutters, 24 pt list padding, 14.5/23.5 pt body prose, asymmetric `turn_rule` row height for 28 pt turn separation without row margins, 18 pt input→output gap, 10 pt intra-turn gap, user bubbles `py 12 px 18` max 78%, cards `py 14 px 18 r 14`, tool runs `h 28 px 10`, and composer `pt 12` / 28 pt buttons / dock `pb 20`.
  - Replaced default cool-grey planes with the **Warm Linen & Aizome Indigo** Dark/Light palette (Dark: page `#1a191d`, card `#222126`, bubble `#292732`, ink `#eceae6`, indigo `#9599e8`/`#5559b8`; Light: page `#f7f5f0`, card `#fdfcfa`, bubble `#ebe8f2`, ink `#232220`, indigo `#464aa3`) and translucent ink seams, backed by WCAG contrast unit tests.
  - Replaced fixed 68 pt sidebar project rows with **Adaptive 2-Line Status-First** rows (`min-h 54`, `py 10`, vertically centered 28 pt icon preserving One-Spine `X = 28 pt`, line gap 3, `row_gap 5`, live status on line 2 falling back to goal when empty, static goal in tooltip).
- **Slim-sidebar vertical macOS traffic lights & drag-to-hide sidebar collapse (`loom-app/src/{macos_chrome,lib,state,bridge,view/{mod,sidebar},scenes/lane_b}.rs`, `loom-app/tests/ui_smoke.rs`):**
  - Added `macos_chrome.rs` (KVO-safe AppKit `-layout` hook) to stack macOS traffic-light buttons vertically centered on the 56 pt slim icon-only sidebar rail (`X = 28 pt` One-Spine axis, matching Search Browser) with top clearance above rail icons and zero spill across the rail/content border, returning to horizontal `(16, 25)` in Expanded, Hidden, and full-window Settings pages.
  - Synced `UiState::effective_sidebar_mode()` and `sync_sidebar_drag_collapse()` with `SplitView` grip drags so dragging the sidebar resize handle past the collapse threshold collapses cleanly to 0 pt Hidden mode with full traffic-light and toggle-button toolbar inset (zero overlap between traffic lights, sidebar toggle button, and project title across Expanded, Slim, Hidden, and Fullscreen states).
  - Updated `sidebar-toggle` positioning so Expanded ↔ Slim ↔ Expanded (and Hidden → Expanded) transitions have zero toolbar overlap or layout shift in Dark and Light modes.
- **Live Cross-Project Triage (Option B) (`loom-app/src/{urgency,bridge,strip,focus_recovery,state,scenes,view/{queue,board,checks,palette,sidebar}}.rs`):**
  - **Unified cross-project urgency selector (`urgency::select`):** single pure source of truth driving the macOS Dock badge (`bridge::dock_badge_count` / `strip::model`), Right Rail `All · N` scope badge (`queue::all_urgent_count`), cross-project `⌘]` / `⌥⌘]` (`palette::jump_needs_you`), and `⌘K`'s pinned `"Needs you across projects"` group. Counts `WaitingOnYou` (permissions, questions, decision-gated research threads, merge conflicts), `Failed` (non-retrying), `ParkedOnLimit { manual: true }`, `Stalled`, Auto-pilot paused/escalated, unrouted messages, and `NeedsYou` safeguards; excludes `Done`, `Stopped`, auto-retrying transient errors, and auto-parked threads; keeps `Ready to land` in its own Ready Green section.
  - **Right Rail `This project | All · N` scope toggle (`view/queue.rs`):** mounted in the Right Rail header (and inherited by the narrow-window floating panel) strictly when `projects.len() >= 2` (0 px overhead for single-project users). `All` mode shows only live actionable `Needs you` and `Ready to land` cards stamped with 16 pt project avatars and Muted Caption project names; in-place actions (`Allow once`, `Deny`, Decision options, `Resume`, `Resume now`, `Confirm`, `Land`) dispatch to the card's project without changing `UiState::current` or `open_thread`, self-clear immediately, auto-advance keyboard focus, preserve pointer-hover reorder freeze (`N new`), surface a quiet dismissible `While you were away · N projects` strip when 2+ projects have catch-up items, and show `"All quiet across N projects."` at zero.
  - **Cross-project `⌘]` / `⌥⌘]` & urgency-first `⌘K` (`view/palette.rs`):** `jump_needs_you` cycles remaining items in the open project first then steps cleanly around the project ring with a `"Switched to <Project>"` toast and `tx.instant()`; `⌘K` (`All` scope, empty query) pins up to 5 live urgent items with project avatars and state-ink pills above Commands while preserving nearest-edge keyboard scrolling.
  - **Honest sidebar secondary urgent counts (`view/sidebar.rs`):** appends compact quiet secondary urgent counts (`+1 failed`, `+2 ready`) beside the winning status lead so Waiting never hides Failed, Stalled, or Ready threads behind it.
- **Auto-remove acted-on Proactive Ideas & accessible Dismiss (`×`) control (`loom-app/src/{state.rs,view/conversation.rs}`, `loom-app/tests/ui_composer_polish.rs`):**
  - Clicking **Start thread** or **Discuss** on a Proactive Ideas item now immediately removes that idea from the cached list (and resets the cache + closes the popover when the last idea is cleared).
  - Added an accessible 32×32 pt **Dismiss (`×`)** icon button (`proactive-idea:{i}:dismiss`) on each idea card with unique per-idea `El::label`s (`Dismiss idea: <title>`, `Start thread: <title>`, `Discuss idea: <title>`), clean focus handoff to the next remaining dismiss button (or back to `composer-proactive-ideas` when the last idea closes the popover), and 0 px CLS.
- **Native prompt improvement (Option A: 24 pt trailing icon button + Depth Slip + Undo) (`loom-core/src/{improve.rs,coordinator/prompt.rs,hub/{mod,coord,maint}.rs}`, `loom-app/src/{compose,lib,scope,state,theme,view/{improve,conversation,thread,slash,model_deck,tour}}.rs`):**
  - Added a compact 24×24 pt trailing `theme::icon_button` (`composer-improve` / `thread-composer-improve`) beside Send in both Coordinator and Thread composers (+28 pt total cost, with progressive Advisor chip compression on Coordinator so Model labels never truncate), bound to `⇧⌘P` (`Project › Improve Prompt`) and `/better` in `view/slash.rs`.
  - Added `Command::ImprovePrompt` / `UiEvent::ImproveState` spawning a stateless Hub-enforced read-only one-shot (`--tools read,find,grep,ls,loom_respond`, zero write/bash tools) inheriting the active composer's model and effort and running Felix Rieseberg's 4-question Depth prompt without touching `conversation.jsonl`, `dispatch.jsonl`, `adopt_goal`, or thread transcripts.
  - Docked a non-blocking recessed Depth Slip (`theme::log_well` + 1 pt dashed `border_strong`, matching `btw_card`) above `composer-header` / `thread-composer-header` with `scope::btw_bar`, live phase words, tool receipts, and `Esc` cancel (respecting slash/mention popups first and keeping focus in the active composer without exiting an open thread).
  - Filled the composer in place on completion (never auto-sending) with collapsible 4 Depth findings, Before/After diff toggle, 1-click `Undo rewrite` to restore the original draft verbatim, and automatic no-clobber protection offering `Replace draft` / `Append` whenever the user kept typing while the helper ran.
- **Auto-pilot Phase 1: Rebase-Once (`AtLand` + host clean rebase fast-path) and per-phase pipeline telemetry (`loom-core/src/{autopilot,git,model,pr,store,usage,hub/{advisor,autopilot,checks,maint,mod,plan,pr,threads}}.rs`, `loom-core/tests/hub_autopilot.rs`):**
  - Added optional `phase: Option<TurnPhase>` to `UsageRow` and append-only `PipelineEvent` telemetry (`ts`, `tid`, `phase`, `trigger`, `duration_ms`, `cost_usd`, `outcome`, `findings_delta`, `preset`, `risk_tier`) in `<project>/pipeline.jsonl` across `worker`, `advisor`, `advisor_fix`, `safeguard_verify`, `rebase`, `verification_fix`, `pr_push`, and `gate` steps, tracking `resolved`, `churn`, `superseded`, and `skipped` outcomes.
  - Added `RebasePolicy` (`AtLand` default, `OnConflict`) to project/app settings and the Auto-pilot FSM (`EvalInputs.base_status`, `ThreadAutopilot.base_stale`): under `AtLand`, mid-flight rebases stay deferred when `main` moves and `ReadyToSign` threads surface `base_stale = true` with 0 worker turns.
  - Added a host-side clean `git rebase` fast-path (`git::try_clean_rebase`) before Land (`Command::Merge`, `Command::SignAndPushPr`) and on Auto-pilot `AskRebase`: clean rebases run in <5s with 0 worker turns and carry forward verified Safeguards and Advisor reviews via `carry_forward_on_clean_rebase`, while textual conflicts abort cleanly (`git rebase --abort`, zero stale `REBASE_HEAD`) and wake the worker to resolve.
- **56 pt icon-only collapsed left sidebar & Symbols-only project icon/color picker (`loom-core/src/{icons,model}.rs`, `loom-app/src/{icons,rail,state,lib,layers,view/{mod,sidebar,overview}}.rs`):**
  - Changed the default sidebar toggle (toolbar button and `⌘⇧B`) from Expanded ↔ Hidden to Expanded (`248 pt`, resizable `180–420 pt`) ↔ `56 pt` Icon-Only Rail, keeping optional full-hide under `View > Hide Sidebar Completely` (`⌥⇧⌘B`).
  - Locked every sidebar icon center (New project, Quick jump, project tiles, Loom Settings) to the `X = 28 pt` One-Spine Invariant across Expanded and Collapsed states; pointer toggle animates over `200 ms`, while `⌘⇧B` and Reduce Motion swap instantaneously.
  - Added `11 × 11 pt` collapsed corner status dot (`7 pt` dot + `2 pt` frame-colored cutout ring) and Search Browser-style `Floating` hover cards (`12 pt` radius, outside scroll clip, `140 ms` initial delay, `0 ms` instant glide via `HELP_SKIP`) showing project Name, Goal, and colored Status (or action Label + shortcut keycap).
  - Replaced Letter-mark and Dither tile options with a Symbols-only system (`32` pure-Rust `rune::Icon` 16 pt stroke symbols × `10` OKLCH identity tints stored as `"glyph-<name>:<color>"`, meeting `>= 4.5:1` WCAG AA contrast in Dark and Light), lossless migration for legacy `"letter-*"` / `"tile-*"` ids, and a Claude Duet-style Customize Project modal reachable from the sidebar context menu (`"Customize icon & color…"`) and Project Settings › General.
- **1-click manual Proactive Ideas light-bulb button on Coordinator (`loom-core/src/{model,hub/{mod,maint,plan}}.rs`, `loom-app/src/{theme,state,lib,view/{conversation,tour}}.rs`):**
  - Added `Command::ProactiveIdeas { slug }` and `UiEvent::ProactiveIdeas`: builds a compact project context digest (Memory index, Plan goal & open steps, active/recent thread summaries, recent chat) and runs a single strictly manual, tool-free `Oneshot` (`tools: Vec::new()`, `Effort::Low`, strict JSON schema with `maxItems: 3`). Rejects paused or concurrent calls and never runs automatically or auto-starts threads.
  - Added 16×16 duotone geometric `LIGHTBULB` (idle) and `LIGHTBULB_LIT` (active/cached/generating with rays) icons in `theme.rs`, mounted via `theme::icon_button(...).row()` at the trailing edge of Coordinator's `composer-header` (Coordinator-only, `⌘⇧I` shortcut, 0 px CLS at 460 pt and 760 pt widths across Dark and Light themes).
  - Surfaced up to 3 context-grounded ideas (title, source pill, 1-line `why_now`, 0-token `Start thread` via `Command::StartThread`, `Discuss` pre-filling the composer without auto-sending, and manual `Refresh`) in a locally cached Floating popover (0 tokens on reopen, zero spinners).
### Review scrolling & Safeguard KV disclosure, Auto-pilot Verification auto-fix, Decision-gated research, & `/btw` Slip (#362, #363, #364, #365, #366, #367)

- **Review & Thread header-card scrolling fix (`loom-app/src/view/{review,thread,checks,advisor,mod}.rs`, `loom-playground/src/stories/safeguards.rs`, `loom-app/tests/ui_phase3b.rs`):**
  - Wrapped Review header cards (`Safeguards`, `Advisor`, `Modified tests`, `Verification`, and banners) in a viewport-bounded `review-above-scroll` container (`review_above_cap`) with `scroll_edge_fade` and scrollbar, removed the nested wheel-trapping Safeguards inner scroll on Review, and preserved at least 220 pt of visible `review-diff` room on standard viewports (`body_h >= 400`, scaling to at least 50% of body height on shorter split panes) even when every Review card is expanded at once.
  - Wrapped Thread notices (`thread-notices-scroll`, including expandable Advisor receipts and banners) in a viewport-bounded scroll container so tall notices never starve the Thread transcript.
  - Added `tx.keep_on_screen(...)` scroll-anchor preservation to Review and Thread header-card disclosures (`review-artifacts-toggle`, `review-failure:{i}`, `review-modified-tests-toggle`, `{prefix}-advisor-toggle`, and Safeguard evidence rows) and added Dark + Light headless scroll/reachability and anchor-stability tests.
- **Progressive key-value disclosure for Safeguard evidence rows (`loom-app/src/view/{checks,thread}.rs`, `loom-app/tests/ui_phase3b.rs`):**
  - **2-line collapsed summary:** unified Safeguard rows across Review, Thread Strip popover, and the Ready-to-Land drawer to a strict `<=2`-line collapsed summary (Line 1: status glyph + single-line truncated title + fixed-width 54 pt trailing tabular relative age & chevron, omitting the chevron when non-expandable; Line 2: muted dot-separated human summary such as `Verified · Ran in turn 4 · Added by Coordinator` or `Failed · 44.2 MB (+2.3 MB over baseline)`), sanitizing raw bytes, raw seconds (`>60s`), and raw `t-NNNN` thread IDs out of collapsed lines.
  - **Grouped two-column KV disclosure:** clicking an expandable row anchors scroll with `Tx::keep_on_screen` (0 px horizontal CLS) and expands strictly on the 32 pt text rail (Shared Vertical Rail Rule) into sentence-case Medium groups (`Invalidation`, `Ratchet comparison`, `Verification`, `Evidence & provenance`) with 156 pt key rails in 760 pt Review cards and 136 pt key rails in 500 pt popovers/Ready-to-Land drawers, pairing human-readable values with copyable mono chips and `>=4.5:1` Dark/Light Faint Mono raw sub-labels (`Status::*`, `Seen::*`, `HEAD`, `base_oid`, `patch_id`, raw byte counts).
- **Nearest-edge keyboard scrolling in `⌘K` Quick Jump (`loom-app/src/{state,view/palette}.rs`, `loom-app/tests/ui_composer_polish.rs`):**
  - Wired `ListAction::Move` in `palette_head` to `tx.scroll_into_view_in("palette-scroll", format!("palette-item:{next}"))` and added `.scroll_margin(theme::SCROLL_FADE)` on `palette-scroll` so arrowing (`↑`/`↓`, wrap-around, `Home`/`End`) keeps the highlight moving freely inside the visible viewport and scrolls by the minimum needed at the top or bottom edge clear of the edge fade without clipping.
  - Reset `palette-scroll` to `0.0` on open, query edits, `All` ↔ `Messages` scope switches, and arriving `Messages` search hits so manual wheel scrolling never fights keyboard navigation and selection never stays off-screen.
- **Optional Auto-pilot remediation for Verification failures (`loom-core/src/{artifacts,autopilot,model,hub/{mod,autopilot}}.rs`, `loom-app/src/view/{review,model_deck,settings,loom_settings}.rs`, `loomctl/src/cmd/inspect.rs`):**
  - Updated `artifacts::collect_failures` / `collect_verification` to clear resolved `(suite, test_name)` transcript failures when a newer passing check or suite run resolves them (while preserving unresolved failures, re-surfacing regressions, and keeping `Status::Failed` safeguards from `checks.json`).
  - Added the strictly opt-in `autopilot_fix_verification: bool` setting (default `false`) across `Config` / `Project` / `Settings` / `Overridable`, exposed in the Coordinator `autopilot-popover`, Project Settings › Workflow, and Loom Settings › Agents.
  - Added pure FSM stage `AutopilotStage::FixingVerification` (`Decision::FixVerification` and `Command::FixVerificationWithAutopilot`): when opted in and unresolved Verification failures exist, bundles all unresolved failures into one `LoopBudget::Review` fix turn before `RunningAdvisor`, guarded by `DUPLICATE_SIGNATURE_LIMIT = 2`, `max_loops`, human-wins `paused_by_user` preemption, and immediate halts on `Status::Failed` / `Status::NeedsYou` safeguards.
  - Added a bundled `ButtonVariant::Neutral` action (`Ask thread to fix all (N)` when Auto-pilot is off / `Fix N with Auto-pilot` when on) to the Review Verification card while keeping `Sign & Merge` the sole Contrast button on Review, with calm Loom Indigo status during `FixingVerification` and 0 px CLS across Dark and Light themes.
- **Decision-gated research threads & option selection UX (`loom-core/src/{report,model,thread_fsm,coordinator/prompt,hub/{mod,threads}}.rs`, `loom-app/src/{state,scenes,view/{thread,queue,conversation,tour}}.rs`):**
  - Extended `report::Choice` with optional self-contained `follow_up: Option<Suggestion>` and `Report`/`TurnReport` with `multi_select` and `DecisionResolution` (`Chosen { picks, launch, spawned, dismissed }` | `ClosedNone`, plus `DecisionLaunchMode::{AutoStart, StageInline}`).
  - Kept option-bearing reports in `WaitingOnYou` via `Ev::TurnCompleted { has_decision: true, .. }` so research threads with no git diff never close prematurely to `Done`, and kept decision-gated options strictly inside the thread without mirroring into Coordinator `suggest_threads`.
  - Added `Command::Decision { slug, tid, n, op: DecisionOp }` and `UiEvent::DecisionResolved`: resolving a research decision moves `Waiting on you` → `Done` immediately with zero extra LLM turns, logs a 1-line `DecisionReceipt` to Coordinator, supports single- and multi-choice selection with either auto-start (pivoting smoothly on single spawn with a `Back to research` strip breadcrumb) or inline staging (`Stage first`, per-item `Start thread` / `Skip` back-out, and `Start all staged`), and includes a zero-token `None · Done` escape hatch.
  - Updated the `Needs you` right rail to route research/multi-choice/follow-up decisions into the thread via `Review options`, added a quiet Ghost `Dismiss` action on Coordinator `Suggested threads` cards (plus collapsed `CardStatus::Dismissed` rendering), and added `research-decision`, `research-decision-staged`, and `research-decision-closed` headless Dark & Light scenes with zero-CLS toggle tests.
- **Distinct `/btw` Off-the-Record Slip visual treatment (`loom-app/src/{compose,lib,scope,state,theme,scenes,view/{conversation,tour}}.rs`, `loom-app/tests/ui_phase4.rs`):**
  - **Composer mode swap:** typing `/btw` in the Coordinator composer swaps the 20 pt header pill to `Side question` with faint hint `Read-only · runs in parallel · not saved to conversation` (zero CLS), switches the composer border to 1 pt dashed `border_strong`, and switches the send button to Outline `Ask aside` (disabled with tooltip `Type a question after /btw` on bare `/btw`, and never showing `Queue` while the Coordinator is busy).
  - **Off-the-Record Slip (`btw_card`):** replaced `theme::lifted_card` with a flat recessed `theme::log_well` fill + 1 pt dashed `border_strong` border (no Raised shadow), separated Question (muted ink with leading `›` marker) and full-contrast Markdown Answer with a 1 pt card-edge hairline, added top-right `Esc` keycap hint, fold/expand (`–`/`▾`), and dismiss (`×`) icon buttons, added a calm Strand dot-scope bar with `Checking project context…` while busy (static under Reduce Motion), and added an Outline `Retry` button on error.
  - **Keyboard & a11y:** wired `Escape` (when no modal/slash/mention popup is open) to `dismiss_btw()` via `tx.instant()` while keeping focus on `composer-input`.
### Workspace Clippy ratchet, Strand visual craft, README overhaul, & virtualized UI lists (#351, #352, #353, #354, #355, #356, #357, #358, #359, #360, #361)

- **README overhaul & scene anchor fix (`README.md`, `loom-app/src/scenes.rs`) (#359, #360):** adopted the scannable agent-manager README layout and re-anchored the `review-comments` scene draft to line 11.
- **Clippy ratchet PR D (`Cargo.toml`, `crates/*`, `STATUS.md`):** enabled `expect_used = "deny"`, `unwrap_in_result = "deny"`, `panic = "deny"`, and `unreachable = "deny"` in `[workspace.lints.clippy]` across `--workspace --all-targets`; eliminated all production hits across `loom-core`, `loom-app`, `loom-engine`, and `loom-fakeagent` with zero `#[expect]` silencers anywhere (fallible thread spawns and regex compilation, `?` propagation, structural `if let`/`let Some` narrowing, and panic-free `short_path` / `waiting_words` / `srgb` / `menu_items` helpers with unit tests for built-in shortcuts and hex literals); marked non-`#[test]` integration test helpers in `crates/*/tests/` with `#[cfg(test)]` so `clippy.toml` test exemptions apply cleanly; and re-verified the Hub protocol TLA+ model under TLC.
- **Clippy ratchet PR C (`Cargo.toml`, `crates/*`, `scripts/check_surface_budget.py`, `STATUS.md`):** enabled `too_many_lines = "deny"` (`too-many-lines-threshold = 60` in `clippy.toml`) across `--workspace --all-targets`; decomposed all 363 functions over 60 lines across all 7 workspace crates (`loom-app`, `loom-core`, `loom-engine`, `loom-fakeagent`, `loom-term`, `loomctl`, `loom-playground`, `src/` and `tests/`) into cohesive helpers with zero `#[allow]` or `#[expect]` silencers, trimming ~4,100 net production LOC and ratcheting `max_crate_loc` ceilings down in `scripts/check_surface_budget.py`; and re-verified the Hub protocol TLA+ model under TLC.
- **Clippy ratchet PR B (`Cargo.toml`, `crates/*`, `STATUS.md`):** enabled `unwrap_used = "deny"` in `[workspace.lints.clippy]` across `--all-targets` (`allow-unwrap-in-tests = true` in `clippy.toml` keeps `#[test]` functions and `#[cfg(test)]` modules exempt); eliminated all `.unwrap()` calls across production crates (`Mutex::lock`/`Condvar::wait` poison-safe recovery via `.unwrap_or_else(|e| e.into_inner())`, structural `let Some(...)`/`if let`/`entry().or_default()` narrowing, `?` error propagation in `loomctl::cmd::smoke` and `images::stage_png`, and shared static fixture helpers in `scenes.rs` with zero `#[allow]` or `#[expect]` silencers); replaced `.unwrap()` in non-`#[test]` integration test helpers with descriptive `.expect(...)` messages; and re-verified the Hub protocol TLA+ model under TLC.
- **Clippy ratchet PR A (`Cargo.toml`, `crates/*`, `scripts/check_surface_budget.py`, `STATUS.md`):** enabled `struct_excessive_bools` (`max-struct-bools = 2`), `wildcard_enum_match_arm`, and `match_wildcard_for_single_variants` at `"deny"` across the workspace; refactored all non-persisted internal boolean clusters into enums, bitflags, and cohesive sub-structs (preserving persisted on-disk JSON schemas in `loom-core/src/model.rs` with `#[expect(..., reason = "persisted on-disk JSON schema")]` and exact `Config` 33/33 field budget); replaced wildcard enum match arms across `--all-targets` with explicit variant enumerations or `if let`/`matches!`; and re-verified the Hub protocol TLA+ model under TLC.
- **Strand Aspect project icon swatches, editorial Veridian tile, & plain-first microcopy whispers (`loom-core/src/icons.rs`, `loom-app/src/{icons,scope,view/{queue,loom_settings}}.rs`, `DESIGN.md`, `docs/keys.md`):**
  - Added three Mark Night dot-matrix project swatches beside `Weave`, `Twill`, `Dusk`, and `Halo` — `Knot` (`tile-knot`, orbital Tangle core with radiating filaments), `Spindle` (`tile-spindle`, three parallel diagonal chevron pods), and `Rift` (`tile-rift`, horizontal Sever break with luminous shoulders) — each verified quantitatively (`PIXEL_MARGIN >= 0.12`, `GLANCE_MARGIN >= 0.06`) at 16 pt sidebar size, plus the desaturated editorial `letter-veridian` (`oklch(0.40 0.085 164)`) project letter-mark tile with the lower-quarter filament horizon and stacked 7×2 picker rows.
  - Updated the all-clear empty queue secondary copy to keep the plain lead (`Nothing needs you.`) with a quiet sub-line (`The weave is quiet. Threads keep working out of sight.`), added a plain-first hover tooltip (`coordinator_braid_tooltip`, e.g. `3 strands in motion · 1 suspended on your reply`) on the Coordinator braided Strand track, and added a quiet `Woven locally on this Mac.` footer nod under Loom Settings › About.
- **Strand physics callbacks, Woven Mail safeguard tile, & opt-in Veridian active track (`loom-core/src/model.rs`, `loom-app/src/{scope,theme,state,bridge,view/{review,checks,queue,thread,board,loom_settings}}.rs`):**
  - **01 · Landing Convergence Pulse:** clean thread merges while mounted on `Screen::Main` trigger a one-shot 600 ms convergence pulse inside the 22 pt composer Strand track (`ConvergenceScope`), pulling the 4 filaments into the `u = 0.56` nexus with a Ready Green (`#6ad496` dark / `#126a3d` light) flare before settling smoothly into `Tone::Merged` (swaps instantly under Reduce Motion with zero animation).
  - **02 · Tangled Conflict vs. Severed Failure:** added a distinct still Failed Red `Tone::Tangled` cross-bound knot geometry (`u = 0.50`) for merge conflicts, keeping continuous right-hand filaments distinct from snapped-and-frayed `Tone::Failed` and amber `Tone::Waiting` (`u = 0.58`), with zero motion at rest and a gentle ease toward alignment on pointer hover of Rebase/Retry actions (frozen under Reduce Motion).
  - **03 · Woven Mail Micro-Mesh Tile:** when all Safeguards on a thread are verified, `theme::woven_mail_tile` paints a subtle static dot-matrix woven mesh at low alpha inside the concentric 28 × 28 pt Ready Green semantic shield tile (zero animation, no outer border, zero CLS) in Review/Thread Safeguards popovers and Ready queue cards.
  - **07 · Opt-In Veridian Filament Track:** added an opt-in **Veridian active track** switch (off by default, persisted in `UiPrefs::veridian_strand`) under Loom Settings › Advanced that shifts only the active 22 pt composer Working/Thinking Strand dot bed to calibrated editorial Veridian (`oklch(0.74 0.13 158)` dark / `oklch(0.46 0.11 158)` light, >= 4.5:1 WCAG AA contrast) while keeping all global chrome, Send buttons, links, and focus rings in Loom Indigo.
- **Virtualized Files tab, right rail, and Plan tab (`loom-app/src/view/{context,files,queue,plan}.rs`, `loom-core/src/plan.rs`, `tests/{ui_phase4,ui_flows}.rs`):** migrated the Overview Files tab (`context-list`), the right rail (`needs-list`), and the Overview Plan tab (`plan`) onto Rune's `.virtual_rows(...)` + `.virtual_rows_version(...)` so large projects (150+ files, 80+ threads, 140+ plan steps) mount only a bounded viewport slice while preserving all existing element keys, hover holds, single Contrast fill budgeting, `keep_on_screen` details drawers, drag-and-drop file import, search filtering, ARIA roles, and ↑/↓ rail keyboard navigation across off-screen rows.
### Review diff intelligence, Fork & PR stacks, Context X-Ray, Listening Ports, Terminal P4, & `⌘K` Messages search (#340, #341, #342, #343, #344, #345, #346, #347, #348, #349, #350)

- **Terminal P4 gaps closed: Left-only Option-as-Meta, styled underlines, & SIGHUP-ignoring child reap (`loom-core/src/model.rs`, `loom-term/src/session.rs`, `loom-app/src/{state,terminal,view/terminal}.rs`, `docs/keys.md`, `STATUS.md`):**
  - **Left-only Option-as-Meta (0 new `Config` fields):** added `TerminalOptionAsAlt` (`Both`, `Left`, `Off`) persisted in `UiPrefs::terminal_option_as_alt` (`state.json`), wired into `terminal-ime` (`ime_option_as_alt_mode`) and a Terminal `⋯` overflow menu toggle (`terminal-menu-option-meta`), and tracked physical Left/Right Option state plus `key_base` fallback in `terminal.rs` so Right Option composed characters (`@`, `é`, `€`) in `Left only` mode and all composed characters in `Off` mode reach the shell without prepending `ESC`.
  - **Styled vector underlines:** kept `Underline::Single` on `Span::underline` while painting crisp vector `Double`, `Curly`, `Dotted`, and `Dashed` underlines onto `GridRow`'s `over` `rune::Shape` in the resolved `underline_color` (falling back to `fg`).
  - **Bounded SIGHUP → SIGTERM → SIGKILL child reap:** updated `loom_term::Session::kill` and `Session::drop` to signal `-fg`, `-pid`, and `pid` and spawn a bounded `loom-term-reap` daemon thread (`~150 ms` grace to `SIGTERM`, `~150 ms` grace to `SIGKILL`, verifying process start time via `PROC_PIDTBSDINFO`) so SIGHUP-trapping children terminate promptly without blocking the UI thread or leaving `alacritty_terminal`'s `Pty` drop reaper wedged.
- **DiffView keyboard focus & file-/line-scoped accessible labels (`loom-app/src/view/review.rs`, `loom-app/tests/{ui_a11y_bridge,ui_phase3b}.rs`, `docs/keys.md`, `STATUS.md`):** overrode `DiffView::file_header` locally in `view/review.rs` so every file's collapse/expand disclosure (`review-file-toggle:<fi>`) takes keyboard focus (`focusable(true)`, `role("button")`, `expanded(!collapsed)`) with file-scoped `"Collapse <path>"` / `"Expand <path>"` labels while preserving status/mode badges, `+adds`/`−dels`, `Turn edit`/`Git only` badges, and tier tags; added hover/focus-revealed keyboard-focusable row-scoped comment buttons (`diff-comment:<fi>:<line>` and `:old:<line>` beside `diff-edit:<fi>:<line>`) while keeping `DiffView::on_comment` wired for gutter multi-line drag; removed `"collapse file"` and `"expand file"` from `KNOWN_DUPLICATES` and asserted zero disclosure failures in `ui_a11y_bridge.rs`.
- **Per-thread listening ports row (`LOOM_PORT_OFFSET`) & native Review verification artifact gallery (`loom-core/src/{procs,report,artifacts,hub/{maint,mod}}.rs`, `loom-app/src/{ports,images,state,bridge,scenes}.rs`, `loom-app/src/view/{ports,terminal,thread,review,viewer,mod}.rs`):**
  - **Listening ports chip & PID-safe Stop:** extended `procs.rs` with BSD `start_time` tracking (`pbi_start_tvsec`/`pbi_start_tvusec`), `ProcessTable::listening_ports_for` (worktree `exe`/`cwd` + live terminal shell descendants), optional `<worktree>/.loom/ports.json` flat and offset-aware (`"offset": true` adding `LOOM_PORT_OFFSET`) label loading capped at 64 KiB, and `stop_verified_pid` (re-verifying `PROC_PIDTBSDINFO` start time immediately before `SIGTERM`, refusing `pid <= 1` and self PID); added lazy off-thread `PortMonitor` (3 s cadence only while a thread, Review, or terminal is visible; never polls on fixtures) and a calm Geist Mono `:port` / `N ports` chip (hidden at 0) in `view/thread.rs` and `view/terminal.rs` opening Floating `ports-popover` (Open in browser + Stop confirmation dialog).
  - **Native Review verification artifact gallery:** extended `Report` with lenient `artifacts: Vec<String>`, built off-thread `artifacts::collect_verification` inside `ReviewWorker` discovering per-turn PNG/JPEG/GIF/WebP/BMP/SVG visuals inside canonical `library/artifacts/<tid>/` and `$LOOM_OUTBOX` roots (refusing symlinks/escapes, capped at 48 files / 20 MiB) and extracting bounded ANSI-stripped Cargo, Pytest, Jest/Vitest, and `agent-cli`/`rustc` test failures; enabled SVG support in `images.rs` (`Thumbs::get_for_viewer` at 1024 pt in `view/viewer.rs`); and added the collapsible `review-artifacts` card above the Review diff (hidden when empty, auto-expanded on failures, collapsed on visuals-only) with 96×64 thumbnails opening the native image viewer and expandable `theme::log_well` failure rows with `"Ask thread to fix"`.
- **Fork thread into new worktree, Check out GitHub PR into thread, & PR stack chip / verdict (`loom-core/src/{model,pr,readiness,hub/{mod,threads,pr,links,maint}}.rs`, `loom-app/src/{state,layers,scenes/board,view/{thread,review,queue,board,palette,dialog,tour,mod}}.rs`):** added `Command::ForkThread` (`ThreadMeta.{start_oid, forked_from}`, `ThreadOrigin::Fork`, `"Fork into new worktree…"` in thread `⋯` and `⌘K` with compact modal) to duplicate an active (`Working`) or settled worktree thread strictly from committed `HEAD` without disturbing the original worktree or transcript, building a deterministic zero-token seed packet (`handoff::mechanical_summary`) and carrying safeguards as `Status::Open` (never copying verified evidence); collapsed `OpenPr`/`RefreshPr`/`MarkPrReady` into `Command::Pr { slug, op: PrOp }` and added `PrOp::Checkout` (`parse_pr_ref`, strict `origin` host/repo validation, active-thread deduplication, off-actor `loom-pr-checkout` fetching `+refs/pull/<N>/head` + base ref onto `loom/<slug>/<tid>-pr-<N>`, `PullRequest.head_ref`, `ThreadOrigin::PullRequest`, automatic bidirectional stack linking via `head_ref == base_ref`, and a fork-PR push guard refusing silent duplicate PRs or foreign fork pushes); and added cycle-safe `readiness::{stack_info, stack_verdict}` powering the thread strip's `Stack 2/3` chip + Floating jump popover, Review's `2/3` strip chip + stack verdict in `after_banner`, and right-rail `Ready to land` `1/3`/`2/3` chips + Details verdict while strictly preserving per-PR human Sign-at-Land (zero multi-PR auto-merge).
- **Per-thread Context fill & cache readout, `loomctl inspect` prompt buckets, and opt-in prompt snapshots (`loom-engine/src/{event,pi}.rs`, `loom-core/src/{model,usage,coordinator/prompt,hub/{mod,coord,threads}}.rs`, `loomctl/src/{main,cmd/inspect}.rs`, `loom-app/src/{state,layers,scope,bridge,scenes,view/{model_deck,thread,settings,mod}}.rs`):** fixed `PiParser` to persist `context_window` across `begin()` resets and record `TurnUsage.last_context_tokens` on each assistant `message_end`; persisted optional `UsageRow.{context_tokens, context_window}` with `usage::thread_context_summary` (excluding `advisor` one-shots from fill while keeping them in total cost) and added a compact Five-Inks `thread-context` trigger + 300 pt Floating `thread-context-popover` in the thread composer footer (with `"Start fresh"` at `>= 75%` fill and `"View last prompt"` when snapshots are on); refactored `prompt::assemble` around `assemble_with_breakdown` (`PromptBucket` / `PromptBreakdown`) plus `worker_brief_breakdown` and extended read-only `loomctl inspect` with `--prompts`, `--thread <tid>`, and `--snapshot`; and added opt-in request-boundary prompt snapshots (`Project.prompt_snapshots` in Project Settings › Workflow or `LOOM_PROMPT_SNAPSHOTS=1`, bounded 10-file ring strictly excluded from `conversation.jsonl` / `transcript.jsonl`, emitted via `UiEvent::PromptSnapshot` into a read-only dialog sheet).
- **Narrow 1-line inline nit edit in Review diff (`loom-core/src/{checkpoint,comments,hub/{mod,checkpoints,maint,review_edit}}.rs`, `loom-app/src/{layers,state,theme,scenes,view/{review,board,thread,tour}}.rs`, `loomctl/src/cmd/smoke.rs`):** added a hover/focus-revealed `Edit` icon button (`diff-edit:<file>:<line>`) on eligible `Side::New` non-removed lines of unmerged idle worktree threads, opening a borderless `theme::lifted_card` single-line Geist Mono `TextInput` (`nit-edit-card`, `Enter` saves, `Esc` cancels via `Layer::NitEdit`) that writes off-actor with CAS (`checkpoint::patch_single_line` preserving LF/CRLF and trailing newline), canonical worktree containment (blocking `..`, absolute paths, and symlink escapes), atomic sibling temp + rename preserving file permissions, and a unique `CheckpointKind::ReviewEdit` ref (`refs/loom/checkpoints/{slug}/{tid}/{turn:04}-edit-{id}`, shown as `"Review edit"` in Checkpoints) so prior turn snapshots stay intact for clean `Revert(Files)`; folded `AddComment`/`SetCommentState`/`DeleteComment`/`SendComments` into `Command::Comment { slug, tid, op: CommentOp }` alongside `Command::EditDiffLine` (net `-2` `Command` variants), kept Tour sandbox read-only on `EditDiffLine`, and added the `review-nit-edit` headless fixture scene.
- **Review diff intelligence: explain-first ordering, Advisor walkthrough + `Fix this`, and diff comment re-anchoring (`loom-core/src/review.rs`, `loom-app/src/{state,scenes}.rs`, `loom-app/src/view/{review,advisor,tour}.rs`):** added deterministic 5-tier explain-first diff ordering (`Core` → `Config` → `Test` → `Fixture` → `Generated`, delegating `Test` to `advisor::is_test_path`), auto-collapsing muted files only when at least one `Core` or `Config` file exists, with quiet Faint `Test`/`Fixture`/`Lockfile`/`Generated` header tags and an `"Order: Explain first"` / `"Order: Alphabetical"` toggle in the Review `⋯` menu (`review-order`); added step-through Advisor finding navigation (`Walk through`, `Prev`, `Next`, clickable locations, `DiffView::marked_line` highlighting, and inline `lifted_card` annotations with per-finding Outline **`Fix this`** dispatch and `Sent` deduplication); and added pure trimmed-text diff comment re-anchoring (`Exact`, `Moved` with quiet Faint `moved from line N` chip and `< 4`-char boilerplate distance guard, and `Adrift` fallback) with zero `comments.json` migration.
- **Declared-write per-turn changes ledger & `/btw` read-only Coordinator side question (`loom-core/src/{checkpoint,store,coordinator/{envelope,prompt},hub/{mod,threads,checkpoints,maint,coord}}.rs`, `loom-app/src/{state,scenes,view/{slash,conversation,thread,review,settings,mod,tour}}.rs`):** added an append-only `threads/<tid>/turn_changes.jsonl` ledger (`TurnChangeRecord`, capped at `MAX_DECLARED_WRITES_PER_TURN = 200`, `#[serde(default)]`) capturing only succeeded `Write` and `Edit` tool paths normalized relative to `t.cwd` while keeping whole-worktree hidden-ref revert snapshots (`checkpoints.jsonl`) untouched, surfacing declared writes under each turn in the Checkpoints sheet and badging `Turn edit` vs. `Git only` files on Review Changes headers; added strictly isolated `/btw <question>` Coordinator side questions (`Command::Btw` / `BtwOp`, Coordinator-only `/btw` slash picker item, `Provider::oneshot` with read-only `["Read","Glob","Grep"]`, `max_tool_turns: Some(3)`, minimal `BTW_SCHEMA`, `scope: "btw"` usage accounting, zero writes to `conversation.jsonl`/`dispatch.jsonl`, never calling `adopt_goal`, executing actions, or preempting `p.coord`) rendered in a dismissible card docked above the Coordinator composer with **Copy**, **Move to composer**, and **Dismiss**; and collapsed `SaveMemoryFile`/`DeleteMemoryFile`/`UndoMemory` into `Command::Memory { slug, op: MemoryOp }`.
- **Memory provenance + derived `needs_review`, `start_thread` preflight gate, config-keyed resume check, & per-model provider-error backoff (`loom-core/src/{memory/{types,format,mod,index,curation},report,model,transient,store,routing,coordinator/envelope,hub/{mod,threads,coord,maint,transient,routing}}.rs`, `loom-app/src/{scenes,view/{settings,thread}}.rs`, `.claude/skills/verify-hub-protocol/`):**
  - Extended memory entries, candidates, `RememberItem`, and `Action::Remember` with optional backward-compatible provenance fields (`source`/`source_thread`, `source_turn`, `cue`, `evidence`, `confidence`), stamped `source_turn` automatically at turn end, and surfaced read-time derived `Needs review` badges (`MemoryLintKind::DeadPath`) with affected section titles and source thread title links in Project Settings › General › Memory without mutating or auto-retiring memory files.
  - Added non-blocking `Hub::preflight_thread_start` (matching `loomctl doctor` against cached `probes`) inside `create_thread` (failing closed with 0 threads allocated, 0 worktrees created, and 0 daily fuse burned) and `ensure_session` as defense in depth.
  - Added `ThreadMeta.resume_key` (`ResumeKey { model, effort, advisor_review, base_oid }`): legacy threads stamp cleanly without resetting; unexpected config/base drift rotates the native session with reseed and regenerated `brief.md`, while explicit user model switches (`SetThreadModel`, `ForceStopAndSwitchThreadModel`, `SwitchParkedModel`) update `resume_key` and preserve `--resume`.
  - Added persisted per-model provider-error exponential backoff (`ModelBackoffState` in `transient.rs`, stored atomically at `LOOM_HOME/model_backoff.json`, `10m → 20m → 40m → 80m → 120m` cap) that pauses automatic dispatch only for the failing model, wakes automatically on tick, resets on `Completed` or manual override (`Command::ResumeThread`, user thread send, `RoutingOp::ClearModelBackoff`), and renders a calm model-paused banner with `Resume now` in the thread view.
- **Full-text `⌘K` `Messages` search, typo tolerance, zero-result fallback note, & 14-day frecency tiebreak (`loom-core/src/{search,files,model,hub/{mod,maint}}.rs`, `loom-app/src/{listbox,state,bridge,scenes}.rs`, `loom-app/src/view/{palette,mention,overview,tour}.rs`):** added a 2-segment `All | Messages` scope control (`Tab` toggle) inside `⌘K` backed by a bounded off-actor `SearchWorker` (`0.15 s` debounce, `seq`-fenced, zero UI-thread I/O) searching the open project's `conversation.jsonl` and `threads/<tid>/transcript.jsonl` and jumping straight to Coordinator `entry:{n}` or Thread `item:{n}` / `rail:{n}` (including unloaded transcripts via `pending_reveal`); added `fsearch`-style bounded Damerau-Levenshtein typo tolerance (`listbox::fuzzy_typo`: 1 typo `>= 5` chars, 2 `>= 8`, first letter kept, Tier 6 `-10_000` second pass) across `⌘K`, `@` thread mentions, and message search; added a quiet `"palette-fallback-note"` (`role("status")`, outside `role("listbox")`) for single-word typo hits and multi-word drop-trailing-word fallbacks; added 14-day half-life frecency tiebreaks (`0..=40` inside tiers, 30 s debounce, prune `< 0.05` / cap 500) persisted atomically inside `UiPrefs::palette_frecency` (`state.json`, 2 s batch + shutdown flush); grouped `*Friction` commands into `Command::Friction { slug, op: FrictionOp }` alongside `Command::Palette(PaletteOp)`; and added `palette-messages` and `palette-fallback` Dark & Light headless scenes.

### Safety circuit breakers & verification guards (Wave 1, track 3A; #337)
- **Scope guard fails closed (`loom-core/src/scope.rs`):** a tool Loom does not recognize (an MCP tool, any new tool name) now counts as a write. It shows a card with a narrow per-tool grant and never passes silently as an inside call. A file tool with no readable path, a `bash` call with no readable command, and a shell command Loom cannot read to the end (an open quote, an open `$(` or backtick, a trailing backslash, a here-document that never closes, nesting past 16 levels, or over 64 KiB) always ask.
- **Loop guard and 3-denial breaker (`autopilot.rs`, `hub/threads.rs`, `hub/autopilot.rs`):** a worker that repeats the same tool call with the same input five times in a row is denied on the fifth, with a card that says why. Three denied tool calls in one turn (yours, a mode's, or the loop guard's) trip Auto-pilot's circuit breaker with a plain-English reason and stop the turn, so you take over.
- **Damaged safeguards file blocks the merge (`store.rs`, `hub/{checks,autopilot,remote}.rs`):** a `checks.json` that exists but cannot be read counts as one blocking safeguard for the merge guard, remote land and Auto-pilot. Before, it read as no safeguards.
- **Static checks fail closed:** `check_boundaries.py` forbids production code from naming `loom_fakeagent` or the test-support `testing` module, and every static check script now fails when its folder or glob matches 0 files (before, a moved folder reported ok).

### Right-rail scent, arrow navigation & terminal P4 polish (#336)
- **Right rail (`view/queue.rs`, `strip.rs`, `focus_recovery.rs`, `scope.rs`):** In progress rows of working threads without a task list now say their phase with the turn's time ("Exploring · 1m 12s", "Editing", "Testing"), held through a lone call of another kind so the word never flickers, and "Working" only when no call has a phase; a planned `loom-wait` shows as "Waiting for the eval run until 14:30" (the hub now sends the wait with the activity tick); a stalled thread ranks after every direct ask, and when it is open in the centre its row says why ("No progress · 25m") in Waiting Amber. With the keyboard on a rail card or row, ↑/↓ step through the visible rows from the Coordinator row, Return opens the focused head or row, and Esc returns to the centre composer (no letter keys, no hint bar); a screen reader politely hears which Needs you cards arrive or leave. The Coordinator composer's braid counts threads past the sixth as a quiet "+N more" instead of hiding them.
- **Terminal (`loom-term`, `terminal.rs`, `view/terminal.rs`):** a program that asks for the mouse (`vim`, `htop`, `lazygit`, `tmux`) now gets left and middle press, release, drag, motion and wheel reports (click, drag and all-motion modes; SGR and UTF-8 coordinates), with ⇧ keeping the pointer local for selection and scrolling and the right button keeping Loom's menu; Option is Meta in the focused grid (⌥F is ESC F, ⌥Return, ⌥⌫, ⌥-arrows; ⌥⌘ chords stay Loom's); OSC 4/10/11/12 colour queries are answered from the pane's palette for the theme on screen, so a TUI detects dark or light; each split pane's text surface is named, and the status words are a polite live region. Under Reduce Motion the pane never moves on open.

### Trust, setup polish, PR landing modes (`Sign & push PR`), & Local ToT build-and-swap (#334, #335, #338, #339)
- **Needs you is right at launch:** the project list now carries each project's unrouted messages and open suggestions, so a project you have not opened since launch ranks in "Needs you first" and shows "Waiting on you" or "N suggestions" at once.
- **Queue decision picks settle on the press:** like Allow and Deny, a pick in the Needs you queue shows "Sending your answer" on that frame, in the queue and the thread together, and comes back if the hub refuses or says nothing for 20 s.
- **Titles, not ids, in Loom's own lines:** toasts and thread notes name threads by title ("Sent to "Beta"", "Could not save thread "Alpha"", "That thread is no longer in this project."). A permission wait reads "Allow Bash?" instead of "Needs permission: Bash".
- **Setup and teardown never trap you:** a failed setup keeps its log (**Setup log**) and **Re-run setup** prepares the workspace again and re-sends your first request. Deleting a project with worktrees runs each teardown first; if one fails, nothing is deleted and the dialog shows the error with **Delete Anyway** or Cancel. **Open in editor** (thread ⋯ and Review ⋯) opens the working folder in Cursor, Zed or VS Code. pi now runs with `AI_AGENT=loom`.
- **Per-project PR landing mode: `Sign & merge` (default) vs. `Sign & push PR` two-step mode (`loom-core/src/{model,pr,remote,readiness,coordinator/prompt,hub/{mod,pr,remote,autopilot}}.rs`, `loom-app/src/{state,view/{settings,loom_settings,review,thread,queue,conversation,palette}}.rs`, `loomctl/src/cmd/inspect.rs`):** added overridable `PrLandingMode` (`sign_and_merge` default, `sign_and_push_pr` two-step) nested under Pull requests in Project Settings and Loom Settings (dimmed when Pull requests is off); extended `PullRequest` with `pending_checks` and `passed_checks` from `statusCheckRollup`; added `Command::SignAndPushPr` / `Hub::sign_and_push_pr` (hard Safeguards gate → host-side `sign_branch_commits` → `reanchor_signed_head` → pinned lease push → open Ready-for-review PR or `gh pr ready` on Draft PR, leaving the thread open so subsequent `Merge PR #N` skips re-signing and fast-forwards local base); kept Auto-pilot Stage 6 Draft-only under `SignAndPushPr`; exposed `pull_requests` and `pr_landing_mode` in Coordinator `<settings>` with `sign_and_ready` on `RemoteOpRecord` so approved `push` cards sign and open/ready PRs; and implemented zero-CLS 40 pt Review/Thread strips with live CI/review badges (`CI 3/5`, `CI failing`, `Changes req.`, `CI 5/5 · Approved`), Contrast upgrade on `Merge PR #N` once checks/review clear, and aligned Queue and Coordinator cards.
- **Advanced Settings Local ToT build-and-swap + revert to latest release (`scripts/{bundle,dist}.sh`, `loom-core/src/{build_identity,store,model,hub/mod}.rs`, `loomctl/src/{cmd/{swap,update}.rs}`, `loom-app/src/{totbuild,state,bridge,scenes}.rs`, `loom-app/src/view/{loom_settings,mod}.rs`):** stamped `LOOM_BUILD_CHANNEL` (`tot` by default in `bundle.sh`, `release` in `dist.sh`), `LOOM_BUILD_SHA`, `LOOM_BUILD_BRANCH`, and `LOOM_BUILD_DIRTY` into `Info.plist` with a shared `BuildIdentity` parser (absent channel defaults to Release); added detached `loomctl swap` reusing `dev.loom.app` bundle-ID guards, atomic APFS rename, 15 s `hub.lock` health checks (with live-process fallback for pre-`hub.lock` releases), single pre-swap backup retention in `$LOOM_HOME/backups/Loom.app.prev`, and automatic crash rollback with `$LOOM_HOME/tot-swap-result.json` receipts; extended `loomctl update` with `--stage-to` and same-version ToT → Release revert bypass; and added `tot_repo_path` auto-detection plus the Local ToT card and active-thread confirmation guard (listing thread titles and dirty working tree notes) under Settings → Advanced → Developer.

### Install & upgrade
- **Upgrade an existing install (`loomctl update`):**
  ```bash
  loomctl update
  ```

## 0.10.0 (2026-12-16)

The Onboarding, Interactive Plan, Terminal Split Panes, Effort-First Routing, Typography, and UI/UX Polish release. First-run setup becomes a 3-step progressive checklist paired with an opt-in zero-token interactive Feature Tour sandbox and a visual-first post-update What's New modal; `catch_up` turns render as a lifted Away Summary card; `Overview > Plan` becomes interactive with inline Goal editing/refresh, To-do checkboxes with Undo, and a deduplicated Loose threads harvester; `Overview` replaces static harness-issue counts with an actionable Tooling notes popover; the `⌘J` bottom terminal gains Ghostty-style binary split panes (`⌘D` / `⇧⌘D` / `⌥⌘arrows` / `⌘W`); working threads show static determinate `TodoWrite` progress on the Strand and fixed 64 pt queue cards; the Coordinator adds effort-first routing with per-turn usage provenance and local EWMA routing calibration (`<routing_calibration>`, `routing/rules.md`, and Settings inspector); typography pivots to bundled variable `Allo Variable`, `Geist Serif`, and `Geist Mono`; a four-track UI/UX audit (Tracks A–D) polishes Review diffs, Light-mode controls, native macOS menu bar commands, Terminal focus binding, popover clamping, and prose wrapping; worker git identity propagation hardens Sign-at-Land email handling; and a codebase simplification trims 21k LOC and adds hard surface budgets. Built from `main` after #330.

### First-run onboarding, interactive Feature Tour, & What's New sheet (#301, #302, #305)
- **Polished first-run onboarding (`view/conversation.rs`, `cli_install.rs`, `bridge.rs`, `state.rs`, `scenes.rs`) (#301):** replaced the fragmented zero-project setup view with a 560 pt inline 3-step progressive checklist (1. Connect `pi` CLI with a 0 px CLS cold-probe skeleton, Waiting-for-Terminal strip, and dedicated offline/permission-denied/broken-binary recovery; 2. Optional 1-click `loomctl` PATH install probed on cold launch with a non-destructive conflict escape hatch; 3. Inline first-project creation with git branch detection and non-git folder caution); fixed broken-`pi` recovery to open `LoomTab::Advanced` instead of `LoomTab::Agents`; added fallback starter prompts in `starter_prompts()` when goal and repo are blank; and added 5 fixture scenes (`empty-probing`, `empty-pi-broken`, `empty-offline`, `empty-perm-denied`, `empty-loomctl-conflict`).
- **Phase 2 interactive feature-discovery onboarding (`loom-core/src/tour.rs`, `model.rs`, `hub/mod.rs`, `loom-app/src/view/tour.rs`, `view/{mod,sidebar,palette,conversation}.rs`, `state.rs`, `terminal.rs`, `scope.rs`) (#305):** added an opt-in disposable Tour sandbox project (`is_tour: true`, 0 tokens, persistent neutral `Tour sandbox · 0 tokens` toolbar pill, in-memory `Replay` terminal, and exhaustive Hub-level side-effect isolation) paired with a fixed 46 pt non-blocking inline Guide Strip covering Loom's 8 core features (Coordinator routing, parallel worktree threads, Away Summary, Safeguards & Advisor, 3-pane Review & Land, Project Memory & Overview, `⌘J` Terminal & runnable prose, Skills & Cite), 1-click dismissal with 10 s Undo toast + persisted `UiPrefs` + sidebar chip + `⌘K → Resume feature guide`, and Reduce Motion / Single Focal Strand compliance.
- **Visual-first post-update What's New sheet (`model.rs`, `layers.rs`, `view/whats_new.rs`, `lib.rs`, `view/{palette,loom_settings}.rs`, `scenes.rs`) (#302):** added a fixed `680 × 544` modal sheet in the Overview/Checkpoints family with a fixed `300 pt` visual stage and 4 interactive Rune mini-scene highlights, instant keyboard stepping (`Left`/`Right`/`1`–`4`/`Enter`/`Esc`), `UiPrefs::last_seen_whats_new` persistence (triggers once per curated minor/major release for returning users; silent on fresh installs, patch bumps, and headless/scene runs), quiet re-open paths in `Help > What's New in Loom…`, `Cmd+K` palette, and `Loom Settings > General`, and `--scene whats-new` Dark & Light snapshot coverage.

### Away Summary card, interactive Plan sheet, & actionable Tooling notes (#300, #309, #311, #317, #318, #326)
- **Coordinator Away Summary card (`conversation.rs`, `queue.rs`, `focus_recovery.rs`, `lib.rs`, `model.rs`) (#300, #318):** rendered `ConvBody::Coordinator { event: "catch_up", .. }` as a borderless lifted Away Summary card in the 760 pt column with a concentric 28×28 pt Mix 2 semantic tile, urgency-ranked tabular counts (`Needs you` → `Failed` → `Ready` → `Done`), top-5 progressive disclosure (`+N more updates`), one-click `Triage in rail →` focus jump (preserving the Record and Queue Rule with zero duplicate live permission buttons in the transcript), calm empty/quiet returns, and a `Got it` fold into a quiet 32 pt divider persisted in `UiPrefs::away_folded`. Removed single-key Needs-you triage mode and its 32 pt footer hint bar from the right rail (#318) so the rail stays quiet and uncluttered.
- **Interactive Overview > Plan sheet & Loose threads harvester (`loom-core/src/plan.rs`, `hub/plan.rs`, `hub/threads.rs`, `hub/coord.rs`, `coordinator/prompt.rs`, `loom-app/src/view/plan.rs`, `scenes.rs`) (#311, #317):** upgraded `Overview > Plan` onto the Shared Vertical Rail (`SHEET_PAD` 16 pt / `CARD_PAD` 14 pt) with an inline editable + Coordinator-refreshable Goal (accept/discard preview before replacing), two-line To-do rows (real checkboxes with inline Undo, full linked thread titles + state dots on line 2, zero-CLS `hover_group` Discuss/Start/Open actions, and quick-add), a collapsible `## Loose threads` idea-recall section (`Scan chat`, `To do`, `Discuss`, `Won't do` → `## Decisions`, excluded from `progress()`), deterministic `plan.md` mutations (`Command::Plan` / `PlanOp`), and a `PlanMeta.revision` guard that rejects stale in-flight Coordinator `update_plan` writes; added deterministic topic-overlap and `@t-NNNN` deduplication plus automatic pruning against active, queued, and recent completed threads (#317).
- **Actionable Tooling notes popover in Overview (`store.rs`, `hub/{mod,away}.rs`, `compose.rs`, `state.rs`, `view/{overview,mod}.rs`) (#309, #326):** replaced the static `"N harness issues"` Overview header badge with a 24 pt interactive `"Tooling notes <N> ▾"` trigger (hidden at 0) opening a Floating popover (`HasPopup::Dialog`, 0 px layout shift, two-step `Esc`), with a 1-line explainer, resolved thread titles via `trunc::thread_title`, expandable mono evidence, `Ask Coordinator` (auto-dismisses the note via `Command::DismissFriction`, closes Overview, pre-fills the Coordinator composer without auto-sending, and offers a single combined Undo toast; #326), and `Dismiss` / `Dismiss all` backed by atomic `Store` helpers (`dismiss_friction`, `dismiss_all_friction`, `restore_friction`) and Undo toasts.

### Terminal split panes & static Strand progress bar (#320, #321, #327)
- **Terminal-only split panes (`loom-term/src/{layout,manager}.rs`, `loom-app/src/{terminal,lib,state}.rs`, `loom-app/src/view/{terminal,palette,mod}.rs`, `scenes/terminal.rs`, `tests/ui_terminal.rs`) (#321):** added per-view binary split trees inside the bottom terminal pane with Ghostty/Rex shortcuts (`⌘D` splits vertically to the right, `⇧⌘D` splits horizontally below while keeping `⇧⌘D` mapped to Review outside the terminal, `⌥⌘←/→/↑/↓` navigates splits spatially, `⌘W` closes the active split pane with busy-job confirmation), 1 pt Soft Hairline resizable dividers (double-click resets 50/50), 140 × 64 pt min-size and 8-pane guards, Ghostty-style 0.72 unfocused pane dim with Focus Indigo block vs. outline cursor, header `⋯` / right-click / `⌘K` palette split actions, and the `terminal-split` headless scene.
- **Static Strand progress bar for `TodoWrite` steps & queue card edge cleanup (`scope.rs`, `view/{thread,queue,sidebar,review,whats_new}.rs`, `DESIGN.md`, `docs/keys.md`, `tests/ui_steps.rs`) (#320, #327):** implemented Hybrid (A + B2) static determinate progress when a working thread reports `TodoWrite` steps (`step X of Y`): quantized the 40 pt Thread strip's 6 pt bottom Strand edge (`scope::focus_edge_progress`) at `done / total` with a subtle woven tip and quiet unlit dot bed beyond the frontier, and locked right-rail `In progress` queue cards to a fixed 64 pt height with a pinned 3 pt inset pill bar aligned on the 44 pt text rail (0.0 pt CLS, strictly static); removed `scope::focus_edge` from queue cards, sidebar active project rows, the Review strip, non-working thread strips, and What's New demo cards so it never stacks beneath the 3 pt progress pill bar, and hid stale completed `TodoWrite` counts from earlier turns once a new turn begins while keeping the thread strip's `Steps` popover accessible (#327).

### Effort-first Coordinator routing & local routing calibration (#306, #307, #308, #315, #316)
- **Usage provenance & effort-segmented Settings Usage (`loom-core/src/{usage,model}.rs`, `hub/threads.rs`, `loom-app/src/view/usage.rs`) (#307):** recorded per-turn `effort`, `duration_ms`, and `routed_by` (`Coordinator` vs. `User`) on `UsageRow` (including Advisor spend attributed to the reviewed thread's effort) and added effort-segmented spend breakdowns to Settings Usage.
- **Effort-first Coordinator routing & `suggest_threads` effort schema (`loom-core/src/coordinator/{envelope,prompt}.rs`, `hub/coord.rs`, `loom-app/src/view/conversation.rs`) (#306, #308):** added effort-first routing in Coordinator prompts and `suggest_threads` with catalog validation and a compact effort pill on `ThreadCard`s.
- **Phase 1 & 2 local routing calibration, `routing/rules.md`, Proposal cards, & Settings Routing Inspector (`loom-core/src/{routing,store,model,memory/mod}.rs`, `hub/{mod,maint,routing,threads,coord}.rs`, `coordinator/prompt.rs`, `loom-app/src/{state,scenes,view/{conversation,settings,sidebar}}.rs`) (#315, #316):** added immutable `ThreadMeta.initial_route` provenance, a pure-Rust 14-day EWMA signal harvester (`routing.rs`, `projects/<slug>/routing/{stats.json,catalog_seen.json,log.jsonl}`) with canonical model ID normalization, 4-bucket archetype classification, 14-day `CatalogDebut` grace window, and `<= 600`-char `<routing_calibration>` brief injected in the Coordinator's stable prompt prefix; added human-editable `projects/<slug>/routing/rules.md` (`<routing_rules>` with `HistoryBatch` Undo), calm `ConvBody::RoutingProposal` approval cards with 30-day dismiss cooldown and 1-click Undo, and a Settings › Workflow › Routing calibration inspector with per-model Reset and Pause controls.

### Typography pivot, UI/UX audit sweep (Tracks A–D), native prose pills, & layout polish (#298, #299, #303, #304, #310, #312, #314, #319, #322, #323, #324, #325, #330)
- **Typography stack pivot to Allo Variable, Geist Serif, and Geist Mono (`assets/fonts/`, `loom-app/src/theme.rs`, `view/{mod,queue,settings,openui,loom_settings}.rs`, `loom-playground/src/stories/{tokens,log_card}.rs`, `DESIGN.md`, `STATUS.md`) (#330):** replaced Loom's 18 bundled Figtree/Newsreader/JetBrains Mono faces with 4 SIL OFL 1.1 variable binaries: `Allo Variable` (`opsz 9–32`, Friendly `ROND 50` on 13–14 pt prose/UI, Sharp `ROND 0` on 11–12 pt badges/captions, `'ss02' 1` disambiguation, `'clig' 0` literal arrows, and `'tnum' 1` on UI/compact tiers), `Geist Serif` (`ELSH 0` Regular at weight 400 for 20 pt named places and the 28 pt Fresh Home hero), and `Geist Mono` variable upright + italic (600-unit cell parity for diffs and the `⌘J` terminal, default slashed zero, coding ligatures off, and clearing Allo feature strings on mono/serif styles).
- **UI Audit Track A — high-impact visual & trust fixes (`loom-engine/src/pi.rs`, `loom-app/src/{theme,state,prose,scenes}.rs`, `loom-app/src/view/{review,conversation,openui,checks,advisor,dialog,mod,overview,settings,loom_settings,model_deck,whats_new}.rs`, `loom-playground/src/{side,stories/controls}.rs`) (#324):**
  - **F-01 (Review diff trailing fade & wrap toggle):** live-opacity trailing `theme::SCROLL_FADE` (20 pt) right-edge gradients on overflowing unwrapped diff lines and `@@` hunk gap headers (with full hunk header on hover), plus a `Wrap long lines` / `Unwrap long lines` toggle in the Review `⋯` menu.
  - **F-02 (`pi --version` semver parsing & onboarding path cut):** `parse_pi_version` skips npm `>` postinstall/lifecycle stdout lines and picks the last semver line; Step 1's verified CLI receipt shrinks the binary path via `trunc::middle` while version and trailing `signed in` never clip.
  - **F-03 (Light-mode `SegmentedControl` elevation):** `theme::segmented_kit` renders every Light-mode `SegmentedControl` with a recessed grey track (`layer_02`) and a lifted white Card (`#ffffff`) active segment.
  - **F-04 (First-run onboarding above the fold at 1280×800):** combined settled Steps 1–2 into one divided receipt card, switched the optional Project goal textarea to `.auto_grow(2, 4)`, and tightened vertical rhythm so both `Create first project` and `Interactive feature tour` sit above the fold at 1280×800.
  - **F-07 (OpenUI thread-title resolution & modal scrim):** resolved known `t-NNNN` / `@t-NNNN` handles in OpenUI tables, nodes, and `Confirm::OpenUi` dialogs to human thread titles (preserving `<title> · t-NNNN` tooltips) and pinned `view/dialog.rs` scrims across the full viewport.
  - **F-13 (Safeguard prose end-truncation):** switched safeguard evidence and reason lines in `view/checks.rs` (and prose locations in `view/advisor.rs`) from `trunc::middle` to `trunc::end`.
- **UI Audit Track B — native macOS menu bar, Terminal focus, popover clamping & polish (`lib.rs`, `terminal.rs`, `prose.rs`, `theme.rs`, `view/{checks,review,thread,overview,terminal,queue,mod}.rs`, `DESIGN.md`, `tests/{audit_break_ui,ui_terminal,ui_phase4}.rs`) (#322):** clamped Thread and Review Safeguards popovers plus Review / Safeguard row `⋯` menus inside `main-pane` (`BottomEnd`) and raised Review Safeguards inline scroll threshold to >4 rows with bottom padding; added `.fit()` to the Overview `Plan | Files` `SegmentedControl` and moved the 24 pt project mark inline beside the heading; populated macOS menu bar commands across Project, View, and Thread; bound pointer-down anywhere inside `terminal-card` and the solid Focus Indigo block cursor strictly to `focus_within(PANE_KEY)` so `⌘D` / `⇧⌘D` never hijack into Review; added a 32 pt Close `×` and 12% Light-mode scrim to the narrow-window floating Needs-you drawer; and added a subtle 32×3 pt hover grab handle pill on the terminal top resize divider plus a +4 pt (8 pt total) vertical offset on the floating Cite chip.
- **UI Audit Track C — Mix 2 alignment, Permission card deduplication, & rail restraint (`view/{queue,conversation,thread,review}.rs`, `DESIGN.md`) (#323):** resolved Mix 2 `focus_edge` drift across surfaces, deduplicated Permission card copy, kept rail permission buttons subordinate to Review, and preserved failed/parked card bodies.
- **UI Audit Track D — Feature Tour, Onboarding, What's New, Settings, & Toasts polish (`view/{tour,conversation,whats_new,settings,loom_settings,mod}.rs`) (#325):** swept Tour, Onboarding, What's New, all 7 Settings tabs, and Toasts for visual consistency, pi install command accuracy, memory delete confirmation, and tour prompt clarity.
- **Native Rune inline pills & lead-label icons in prose (`prose.rs`, `emphasis.rs`, `DESIGN.md`, `STATUS.md`) (#314):** replaced `:pill_*:` / `:label_*:` emoji-hook rasterized icons and `Highlight` pill backgrounds with atomic Rune `Markdown::on_inline_text` + `on_inline_text_key` `InlineBox`es using vector `rune::icon` (`.a11y_hidden()`, `.a11y_exclude_replaced(true)`, `.copy_replaced(true)`), eliminating VoiceOver shortcode leaks, preventing icon/label line splits, removing SVG-to-RGBA rasterization, and keeping replies inside Markdown's render cache.
- **Project-scoped Coordinator composer status & sidebar Coordinator activity (`strip.rs`, `view/sidebar.rs`, `DESIGN.md`) (#312):** scoped the Coordinator composer-header status strictly to the active project and surfaced background Coordinator busy status (`Coordinator · Thinking…` / `Replying…` / live lookup status with resolved thread titles) on that project's own sidebar row on `line3` at fixed 68 pt `PROJECT_ROW_HEIGHT` with zero animation.
- **Shared vertical alignment rails, toolbar breadcrumb priority, prose/bubble wrapping, & copy deduplication (`theme.rs`, `listbox.rs`, `compose.rs`, `prose.rs`, `strip.rs`, `view/{conversation,thread,review,queue,plan,settings,loom_settings,mod}.rs`, `DESIGN.md`, `tests/{audit_break_ui,ui_composer_polish}.rs`) (#298, #299, #303, #304, #310, #319):** consolidated canonical horizontal inset tokens (`CARD_PAD` 14 pt, `SHEET_PAD` 16 pt, `RAIL_PAD` 12 pt, `TRIGGER_PAD_X` 5 pt) across composers, cards, and queue (#299); kept the project name in `<project> › <thread title>` breadcrumbs non-shrinking up to its cap and added width-aware priority compression to 40 pt Thread and Review strips (#304); switched chat prose, Plan prose, and user message bubbles to `Wrap::Anywhere` / `.wrap_anywhere()` with `min_w(0.0)` so long file-path links and URLs wrap cleanly without overflow (#310, #319); and deduplicated redundant adjacent copy across Coordinator/Thread composers, Queue headers, escalation cards, and Settings (#298, #303).

### Worker git identity propagation, MBT determinism, & codebase simplification (#297, #313, #328)
- **Deterministic `mbt-corpus` replay (`hub/{mod,maint,threads,coord}.rs`, `tests/hub_mbt.rs`) (#328):** settled background prep, checkpoint, and coordinator work during deterministic replay so `M0.mbt-corpus` passes reliably without load-induced timing drift.
- **Worker git identity propagation & Sign-at-Land email normalization (`git.rs`, `hub/threads.rs`, `pr.rs`, `loom-term/src/session.rs`) (#313):** propagated the host's configured `user.name` and `user.email` (alongside `commit.gpgsign=false`) via `GIT_CONFIG_*` into code worker sessions and worktree `setup_cmd` runs so commits/rebases never fall back to guessed or `*.local` emails even under `GIT_CONFIG_GLOBAL=/dev/null`; hardened `sign_branch_commits` to validate and normalize committer (and fallback/same-user mismatched author) identities against configured `user.name`/`user.email` before invoking `git commit-tree -S`, while preserving genuine teammate authors and original timestamps; and scrubbed `GIT_CONFIG_*` in `loom-term` and `scripts/verify.py`.
- **Master-prompt simplification, reliability fixes, & hard surface budgets (`crates/*`, `scripts/check_surface_budget.py`) (#297):**
  - **Coordinator & landing reliability:** auto-checked and moved merged `@t-NNNN` steps in `plan.md` on land and launch with quiet coordinator land notices; reordered worker briefs so static contracts sit at the front for cross-thread prompt prefix caching (17 B → ≥8 KB); extended `builds::sweep` to clean git-ignored build folders inside stale research thread clones; hardened Advisor verdict parsing; added a per-project **Release freeze** WIP toggle (`freeze_new_threads`); and fixed `scripts/ingest_rune.py` splitting on carriage returns in commit subjects.
  - **Removed unused subsystems (−21k crate Rust LOC, −40 `Cargo.lock` packages, −4 MiB `loom` / −1.2 MiB `loomctl`):** deleted an experimental second provider and `Caps`, `HostChecks` / `NightlyVerification` (preserving `carry_forward_on_clean_rebase` for Safeguards and Advisor), Schedules / Watchers / background `launchd` runner, `setup_scan`, passive `diagnostics.rs` (keeping `friction.jsonl`), `loomctl actions`, `doc_extract` (`calamine`/`pdf-extract`/`quick-xml`/`zip`), model-switch suggestion cards, `search_memory`, duplicate memory linter/triggers, Prompt library, Image markup editor (keeping preview), Pi Add-ons browser, Overview `Threads` tab, frozen history/design/research docs, and dead scripts.
  - **Simplified UI & hard surface budgets:** unified `Needs you` badge and rail header counts; renamed the Advisor chip from `"Auto"` to `"Advisor"` with a distinct eye icon and neutral same-model tone; aligned the `Thread` composer pill with `Coordinator`; reduced resting screens to 1 strand bar; collapsed Settings from 16 tabs to 7 (4 Project + 3 Loom) with aligned edges and 59% less helper copy; added `UiPrefs.surface_opens` local counters; and added `check_surface_budget.py` to enforce crate LOC, `Command`, `Config`, and tab ceilings in `./bin/agent-cli checks`.

### Install & upgrade
- **Upgrade an existing install (`loomctl update`):**
  ```bash
  loomctl update
  ```

## 0.9.0 (2026-12-14)

The Terminal Actions, Composer & Coordinator Polish, and Worktree Ergonomics release. Agent prose gains hover **Run / Stage / Copy** actions on shell code blocks, inline command menus, and a multi-repo terminal switcher; working threads default `Enter` to **Queue** and `Cmd+Shift+Enter` to **Steer**; the Coordinator batches read hops with live lookup status, relocates its target pill above the composer, and tracks head-pinned PR attention diffs with one-time merged/closed notices; `loomctl` adds `update` and `actions` plus passive turn diagnostics; worktrees gain `libproc` process attribution, `LOOM_PORT_OFFSET` port slots, `Repo.teardown_cmd`, and deterministic `setup_cmd` suggestions; `HostCheck` gains `stale_why` invalidation diffs and `--verify-reuse` drift audits; usage tracks partial-cost coverage and **Cost / landed thread**; Rune syncs 1,773 commits to `58a7e243`; and three lean-up waves plus five Clippy correctness lints trim dead code and duplicate dependencies. Built from `main` after #293.

### Prose Run/Stage/Copy actions, Terminal P3–P4 polish, & worktree process attribution (#283, #292)
- **Prose Run/Stage/Copy command actions & multi-repo terminal switcher (`prose.rs`, `view/openui.rs`, `terminal.rs`, `view/terminal.rs`, `view/review.rs`) (#292):** fenced shell code blocks (`sh`, `bash`, `zsh`, `shell`, `console`, `terminal`, or untagged command blocks) reveal 24 pt hover/focus `[▶ Run]` / `[▷| Stage]` + `[Copy]` corner actions with zero CLS; routine one-line commands run immediately in the active scope's bottom terminal while risky/multi-line commands and `⌥`-click stage into the prompt with a Waiting Amber `"Staged · review, then press Return"` header hint; busy shells copy instead of typing into the running program; inline runnable commands (`loom-run:`) open a 3-item `Run / Paste / Copy` menu (with existing file paths taking precedence); Review `⋯` gains `Run merge command` beside `Copy merge command`; and multi-repo Coordinator headers expose a clickable repository-switcher cwd menu.
- **Worktree process attribution & Terminal P4 active-command handling (`procs.rs`, `builds.rs`, `hub/maint.rs`, `terminal.rs`) (#283):** upgraded macOS `libproc` inspection to attribute worktree holders to their parent `.app` bundle, idle-shell status, relative cwd, and listening TCP ports (off the hub and UI threads); build cleanup and project-delete worktree removal refusals report plain-English holder sentences; and active-command detection (including background servers and ports) feeds into the Terminal P4 quit/close confirmation dialog, `"Folder removed"` state, and resolved-thread shell handling (ending idle shells while keeping busy ones open with a toast).

### Composer & Coordinator UX: `Cmd+Shift+Enter` steering, batched read hops, layout, & accessibility (#287, #288, #289, #290, #293)
- **Batched Coordinator read hops and live lookup status (`hub/coord.rs`, `coordinator/prompt.rs`, `hub/mod.rs`, `loom-app/src/{state,strip}.rs`) (#293):** allow the Coordinator to batch multiple `read_thread`, `read_github`, and `search_memory` actions in a single turn (up to the 4-action limit, deduplicated, with a 16 KB fair-share total digest budget and parallel off-thread `gh` execution) and deliver all digests together in one `read_batch` follow-up turn; keep user-initiated read hops ahead of held messages so queued follow-ups never strand or reorder an in-flight lookup; and surface specific live lookup status (e.g. `Checking <thread title>, PR #240…`) in the Coordinator status eyebrow during silent read hops.
- **Working-thread composer: `Enter` to queue, `Cmd+Shift+Enter` to steer (`compose.rs`, `view/thread.rs`) (#288):** while a thread is working, `Enter` safely queues a follow-up message (primary `Queue` button) instead of steering immediately, and `Cmd+Shift+Enter` (or the secondary Outline `Steer` button beside `Queue`) steers the active turn.
- **Coordinator composer target pill relocated above composer (`view/conversation.rs`) (#287):** moved the `Coordinator` target pill (`composer-target`) out of the crowded `composer-actions` footer row into a fixed 20 pt eyebrow row (`composer-header`) directly above the composer, hosting `coordinator-status` inline for 0 px vertical CLS while freeing ~100 pt in the footer so the model picker no longer truncates at standard window widths (keeping the compact 24 pt book-icon Prompts button).
- **Fix Land confirmation card header overflow (`view/conversation.rs`) (#290):** remote-write confirmation cards (`Land`, `Merge PR`, `Push`, `Sync`) truncate long titles on one line via `trunc::thread_title` / `trunc::end` (`.grow(1.0).shrink().min_w(0.0)`) so `Irreversible`, `Force push`, and `PR #… open` pills stay anchored inside the right card border with zero layout shift across narrow and standard column widths.
- **Design-rule and accessibility cleanup (`crates/loom-app`, `scripts/check_design_rules.py`, `tests/ui_a11y_bridge.rs`) (#289):** cleared all remaining pinned `DESIGN.md` rule debt (semantic tones on question-card headers, queue `Sent` pills, Review `Open` comment pills, prompt scope pills, and Value Path inline-code file links; single `Contrast`-filled `Answer` button on multi-select question cards with checked/selected styling on picked options; 32 × 32 pt accessible hit targets on row-level icon buttons via `IconBtn::row()`; and row-scoped accessible names across all 12 Loom-owned duplicate row actions).

### Head-pinned PR attention diffing & one-time merged/closed notices (#277)
- **Head-pinned PR attention diffing (`pr.rs`, `hub/pr.rs`, `hub/autopilot.rs`, `readiness.rs`) (#277):** tracks head-pinned PR attention snapshots so review-decision changes and CI regressions trigger deduplicated, exact-once notifications (and pause Auto-pilot via `PauseForPrAttention` when human review or external action is needed), emits one-time merged/closed notices on terminal PR transitions, and surfaces PR attention as a Warn-only readiness fact.

### CLI self-updater (`loomctl update`), cross-thread query (`loomctl actions`), & passive diagnostics (#281, #291)
- **CLI self-updater (`loomctl update`) (#291):** added `loomctl update [version] [--check] [--force] [--no-relaunch] [--app path] [--home dir] [--json]` to resolve the latest (or requested) release on `github.com/derektraini/loom`, compare against `/Applications/Loom.app`, download the DMG with a live progress bar, verify its SHA-256 checksum before touching disk, guard against a foreign bundle and active threads, atomically swap `/Applications/Loom.app` with rollback on failure, and relaunch Loom if it was running.
- **Cross-thread tool-action query CLI and passive turn diagnostics (`loomctl actions`, `loomctl status --diagnostics`, `diagnostics.rs`, `hub/threads.rs`, `hub/away.rs`) (#281):** added a read-only `loomctl actions` subcommand scanning `projects/<slug>/threads/*/transcript.jsonl` (with `--project`, `--tool`, `--status error|denied|ok`, `--search`, `--thread`, `--through-ts`, `--exclude-thread` defaulting to `$LOOM_THREAD_ID`, `--output`, `--limit`, and `--json`), optional backward-compatible `duration_ms` and `exit_code` fields on `ToolCall`, and passive per-turn diagnostic extraction (tool error clusters, permission denials, API retries, interruptions, stalls) persisted to `diagnostics.jsonl` and surfaced as recurring cross-thread patterns in `loomctl status --diagnostics` and Coordinator `catch_up`.

### Worktree port slots (`LOOM_PORT_OFFSET`), `Repo.teardown_cmd`, & deterministic `setup_cmd` suggestions (#280, #282)
- **Host-wide port slots & worktree teardown hooks (`hub/worktree.rs`, `hub/maint.rs`, `model.rs`) (#282):** allocates deterministic host-wide `LOOM_PORT_OFFSET` slots for parallel code threads and adds optional `Repo.teardown_cmd` hooks executed off-Hub in parallel with a timeout, process-group kill, and bounded stderr draining before worktree removal.
- **Deterministic transcript-driven `setup_cmd` / `HostCheck` suggestions (`setup_scan.rs`, `hub/setup_scan.rs`, `view/conversation.rs`) (#280):** added a local, incremental, zero-LLM scanner over completed thread transcripts that detects install, build, and codegen commands workers repeatedly ran before their first edit or shortly after a missing-artifact error across >=2 distinct threads in a repo, surfacing high-confidence findings as a calm Coordinator suggestion card with evidence and one-click actions to add to `Repo.setup_cmd`, save as a `HostCheck`, or dismiss.

### Scoped `HostCheck` `stale_why` diffs, `--verify-reuse` drift audit, & partial-cost coverage (#278, #284)
- **Scoped `HostCheck` `why` invalidation diff and `--verify-reuse` drift audit (`host_scope.rs`, `checks.rs`, `schedule.rs`, `hub/checks.rs`, `hub/maint.rs`, `loomctl host-check`) (#278):** records the exact first changed file (including sensitive auto-includes), command, `inputs` glob, ratchet config, or baseline on `Evidence::stale_why` whenever a cached `HostCheck` or Safeguard goes Stale (surfaced in Safeguard cards, agent `<safeguards>` updates, and PR descriptions), and adds an optional `--verify-reuse` drift audit mode in Nightly Verification and `loomctl host-check <project> <profile> --verify-reuse` that re-executes matching cached receipts fresh and flags any pass/fail divergence with the exact undeclared changed files.
- **Partial-cost coverage tracking & `Cost / landed thread` (`usage.rs`, `view/usage.rs`) (#284):** tracks partial-cost coverage when some turns lack provider pricing (rendered in muted ink per `DESIGN.md`) and adds a **Cost / landed thread** metric to project usage summaries.

### Rune updated to `58a7e243` (#279)
- **1,773 upstream commits (`aaaee0e8..58a7e243`):** synced `rune`, `rune-kit`, `rune-notify`, and `[patch.crates-io]` (added `wgpu`, removed the four `accesskit_*` patches now vendored as `rune-accesskit-*`) plus `scripts/rune-Cargo.toml` and `Cargo.lock`.
- **Workspace adaptations:** migrated `on_press_tx` call sites across `loom-app` and `loom-playground` to Rune's unified `on_press(impl IntoPressHandler<M>)`, adapted `rune::text(...)` wrapper helpers in `theme.rs` and `loom-playground/src/side.rs` for `IntoTextStr`, and restored the global `motion_budget` allocation counter.

### Codebase lean-up waves 1–3, zero-token memory pre-lint, & Clippy correctness lints (#271, #274, #275, #276, #285)
- **Deterministic zero-token memory pre-lint (`memory.rs`, `hub/maint.rs`, `hub/mod.rs`) (#271):** added a deterministic zero-token memory pre-lint pass ahead of offline patch dreaming to catch structural, budget, and path-scope issues without LLM calls.
- **Lean-up waves 1–3 (`crates/*`, `Cargo.lock`) (#274, #275, #276):** deleted verified dead `pub` items and orphan fixtures (#274), deduplicated `tiny-skia` and `quick-xml` while pruning retired memory APIs (#275), and consolidated duplicated helpers and split `memory.rs` into focused submodules (#276).
- **Five high-signal Clippy correctness lints (`Cargo.toml`) (#285):** enabled `await_holding_lock`, `path_buf_push_overwrite`, `unchecked_time_subtraction`, `assertions_on_result_states`, and `collection_is_never_read` as workspace `deny` lints.

## 0.8.0 (2026-12-12)

The Memory Overhaul, Gated Remote Writes, and Onboarding release. Project Memory gains reserved `brief_index` quotas with an archive tier, wiki-lite subsystem hubs, Coordinator `search_memory`, deferred routine consolidation, provenance tracking, automated git-diff path scoping, and tool-enabled patch dreaming with `DreamOp` global guards and unified undo; the Coordinator gains read-only GitHub PR/CI visibility (`read_github`), gated remote writes with in-place Land preview, Draft PRs until checks pass, and `Move main to origin…`; Auto-pilot separates rebase and review budgets, batches rebase + Advisor fixes, and skips Minor-only nits; and daily UX adds first-launch `pi` onboarding, one-click `loomctl` PATH install, a one-line installer and personal Homebrew cask, mid-turn force stop & resume, and a standalone UI playground. Built from `main` after #272.

### Project Memory overhaul: patch dreaming, quotas, hubs, provenance, and `DreamOp` guards (#258, #261, #264, #266, #268, #269, #270, #272)
- **Tool-enabled patch dreaming & `DreamOp` safety (`memory.rs`, `hub/maint.rs`) (#264, #272):** replaced monolithic `maybe_curate` full-file rewrites with incremental `DreamOp` patch dreaming, deterministic zero-token pre-linting, global guards (preventing destructive overwrites or ungrounded drops), unified dreaming undo, and strict legacy-response error handling.
- **Reserved `brief_index` quotas, archive tier, and exact UTF-8 8 KB budget (`memory.rs`) (#258, #269):** enforced the 8 KB `brief_index` budget in UTF-8 bytes, isolated pinned/core prefix quotas, reclaimed unused Phase B budget when non-pinned files are sparse, and preserved `tier=active` / `archived` sections across curation so path-scoped and core entries never starve each other.
- **Wiki-lite subsystem hubs & Coordinator `search_memory` (`memory.rs`, `hub/maint.rs`, `hub/coord.rs`, `view/settings.rs`) (#268):** added subsystem synthesis hub files (capped on read, seeded on medium projects, visible alongside archives in Project Settings › Memory) and a Coordinator `search_memory` action that searches active, hub, and archived entries while keeping forgotten entries out of archive/search.
- **Provenance, verification metadata, and automated path scoping (`memory.rs`, `hub/maint.rs`, `hub/threads.rs`) (#266, #270):** attached `source` and `verified` dates to sections and candidates for churn-targeted dreaming, added automated path-scope backfill, and auto-scoped new candidates from git diffs.
- **Deferred routine candidate consolidation (`memory.rs`, `hub/maint.rs`) (#261):** deferred routine memory candidates to offline dreaming with high-water inbox draining (60 s cooldown, failure backoff) while keeping urgent pitfalls on the fast path.

### Gated Coordinator remote writes, in-place Land preview, Draft PRs, and `Move main to origin…` (#263)
- **Gated remote operations (`hub/pr.rs`, `hub/coord.rs`, `view/conversation.rs`, `view/board.rs`):** Coordinator remote writes (push, open/mark-ready PR, merge PR, move base) render explicit in-place preview cards showing exact push/force-push details, monotonic op IDs, and automatic invalidation when a thread lands or a PR merges.
- **Draft PRs until checks pass & `Move main to origin…`:** threads open Draft PRs until done and safeguards pass, `SyncBase`/`RestoreBase` serialize off-thread with CAS flight guards and pinned Move-base Undo, and stacked Loom merges are supported safely.

### Auto-pilot separate rebase/review budgets, batched rebase + Advisor fixes, and Minor-only nit handling (#267)
- **Separate rebase and review loop budgets (`autopilot.rs`, `hub/autopilot.rs`, `view/queue.rs`, `view/thread.rs`):** Auto-pilot now tracks `rebase_loops` and `last_rebase_sig` independently from review/fix `loops` and `last_finding_sig`, so routine rebases onto `origin/main` do not exhaust Advisor retries (and vice versa). Circuit-breaker messages, status chips, and `Retry 1 loop` target the specific budget that tripped.
- **Batched rebase + Advisor fixes (`autopilot.rs`, `hub/autopilot.rs`, `hub/pr.rs`):** when both a base conflict and substantive Advisor findings are present, Auto-pilot batches both into a single worker turn instead of burning separate fix and rebase cycles.
- **Non-blocking Minor-only Advisor nits (`autopilot.rs`):** non-escalated `Minor` findings never burn a standalone Auto-pilot loop (even under `All notes`); they are folded into a substantive fix or rebase turn when one is already running, or left advisory in Review.

### Read-only GitHub PR and CI visibility for Coordinator (`read_github`) (#262)
- **Read-only GitHub status action (`crates/loom-core/src/coordinator/{envelope,prompt}.rs`, `hub/coord.rs`, `pr.rs`):** added `Action::ReadGithub` (`repo`, `pr`, `thread`) and `Event::GithubDigest` so the Coordinator can list open pull requests across project repositories and inspect live PR state, review decision, mergeability, and individual CI check runs/status contexts off the Hub thread without asking the user to run `gh`.
- **Bounded digests & graceful fallbacks (`crates/loom-core/src/pr.rs`):** caps `<github_digest>` payloads at 6,000 characters (sorting failing and pending CI checks first), enforces a 15-second `gh` query timeout, and degrades cleanly with plain-English diagnostics when `gh` is missing, unauthenticated, offline, timed out, or has no `origin` remote.
- **Cached PR visibility in `<threads>` and `read_thread` (`prompt.rs`, `digest.rs`):** surfaces cached PR summary lines on threads that already have PR metadata.

### Worker `harness_issues` report field and `friction.jsonl` log (#259)
- **Structured friction logging (`model.rs`, `store.rs`, `hub/threads.rs`, `hub/coord.rs`):** workers can report harness or workflow friction via `harness_issues` in `loom-report`; Hub persists entries to `projects/<slug>/friction.jsonl` and surfaces pending friction to the Coordinator during catch-up (draining only after the catch-up turn succeeds).

### Scoped content-hashed `HostCheck` receipt caching (#254)
- **Content-hashed HostCheck receipts (`host_scope.rs`, `hub/checks.rs`, `model.rs`):** `HostCheck` profiles accept optional `inputs` globs (up to `MAX_HOST_CHECK_INPUTS = 32`, rejecting `[]`/`{}` globs). Hub hashes the matched files so passing mechanical Safeguards carry forward across commits that do not touch a check's declared inputs, while carrying forward ratchet observation heads cleanly.

### Fix UTF-8 panic in `logstream::strip_ansi` and log window panics to disk (#251)
- **Safe UTF-8 handling in `logstream` (`crates/loom-core/src/logstream.rs`):** `strip_ansi` now skips the byte after a bare `ESC` (`0x1b`) only when it is ASCII, preventing a UI-thread panic when command output contains `0x1b` before a multi-byte UTF-8 character (such as `U+FFFD` from binary output). Also guarded ISO8601 timestamp detection (`extract_hms`) and quoted logfmt escaping (`split_logfmt_tokens`) against slicing inside multi-byte UTF-8 characters.
- **Panic log for bundled launches (`crates/loom-app/src/lib.rs`):** real window launches append uncaught panic info and backtraces to `<home>/logs/panic.log` before running the default hook.

### Trimmed thread overflow menu & mid-turn force stop and resume (#253)
- **Trimmed thread `⋯` menu (`view/thread.rs`):** removed the redundant model list, effort levels, and `Manage models…` row from the thread header overflow menu now that both pickers live in the composer footer (`Manage models…` remains in the composer Model picker footer).
- **Mid-turn force stop and resume (`hub/threads.rs`, `hub/coord.rs`, `view/model_deck.rs`, `view/thread.rs`, `view/conversation.rs`):** picking a new model or effort while a thread or Coordinator turn is running keeps the non-destructive queued default and offers **Cancel**, **Apply after turn**, and verb-first **Force stop & resume** (or **Force stop & re-run** on Coordinator) directly inside the open composer popover and in the top notice banner, preserving session history, worktree state, and turn context (and applying queued switches on immediate Resume before idle grace).

### Standalone UI playground (`crates/loom-playground`, `scripts/playground.sh`, `./bin/agent-cli playground`) (#252)
- **Standalone playground binary (`crates/loom-playground`):** runs directly into `rune::Playground<UiState>` (`Boot { hub: false }`, `.bar(false)`, `.shortcut(None)` avoiding `Shift+Cmd+D` Review conflicts) with `--playground <slug>` deep-linking and zero access to `~/Library/Application Support/Loom` or `hub.lock`.
- **Tier 1 component labs & Tier 2 scenes:** adds 8 isolated `Story<P>` labs (`Tokens/Palette & Typography`, `Controls`, `Status Pills & Emphasis`, `Log Card`, `Activity Rail`, `OpenUI Cards`, `Safeguards`, `Motion/Dither & Transitions`) using real `loom_app` views/tokens with custom `rune-kit` `Slider`/`Switch`/`SegmentedControl`/`Button` side panels, plus auto-grouped access to all existing `loom_app::scenes::SCENES` under `Scenes/<Category>/<name>` with scene keys preserved intact.
- **CLI & launcher (`scripts/playground.sh`, `./bin/agent-cli playground [story]`):** fast incremental build/launch, `--list` story manifest, and offscreen `--snap`/`--tree` captures for a single-`Loom.app` workflow.

### Streamlined installation: one-line installer script and personal Homebrew cask (#250)
- **One-line installer (`scripts/install.sh`):** checks Apple silicon, downloads `Loom-<version>.dmg` and its `.sha256` via `gh release download`, verifies SHA-256, guards `/Applications/Loom.app` against overwriting a foreign app, atomically installs `/Applications/Loom.app` with an interim quarantine clear, and symlinks `/opt/homebrew/bin/loomctl` (without clobbering foreign binaries).
- **Personal Homebrew cask (`Casks/loom.rb`, `scripts/update-cask.sh`):** adds the `derektraini/homebrew-tap` cask definition (`depends_on formula: "pi-coding-agent"`, `binary` `loomctl`, interim `postflight_steps` quarantine clear) and release sync helper `scripts/update-cask.sh`, plus updated `docs/install.md` and `docs/releasing.md`.

### First-launch pi onboarding and one-click `loomctl` PATH install (#249)
- **Actionable first-launch setup card (`view/conversation.rs`):** when `Pi::probe()` reports missing `pi` or no sign-in, the empty screen shows a lifted setup card with the exact command (`brew install pi-coding-agent` or `pi`), **Run in Terminal**, **Copy command**, and **Recheck**.
- **Auto-recheck on window focus return (`bridge.rs`, `lib.rs`):** when Loom regains macOS window focus while `cli_problem().is_some()`, Loom automatically triggers `Command::Recheck` (debounced by 2 s).
- **One-click `loomctl` PATH installer (`cli_install.rs`, `view/loom_settings.rs`):** Loom Settings › General adds a **Command-line tool** row to symlink the bundled `loomctl` into `/opt/homebrew/bin/loomctl` (falling back to `~/.local/bin/loomctl`). Checks `symlink_metadata` and `read_link` before any write or removal so a foreign binary is never overwritten.

### Engineering & verification infrastructure (#255, #256, #257, #260)
- **Deterministic Hub `Clock` and `StoreFs` (`FaultFs`) traits (`loom-core`, `tools/tear-hub-host`) (#255, #257):** routed Hub timers and store I/O through injected `Clock` and `StoreFs` traits for deterministic crash-boundary testing and pinned 3 shrunk `hub-timers-faults` regression tokens in `fixtures/mbt-corpus.json`.
- **2-slot budgeted gate semaphore & 1.2 s solo guard (`bin/agent-cli`, `scripts/verify.py`) (#256):** enabled two worktrees to run `./bin/agent-cli gate` concurrently under per-slot CPU/test budgets while protecting jitter-sensitive UI/motion phases with a solo guard.
- **Real-Pi smoke checks (`loomctl smoke`, `scripts/verify.py`) (#260):** split deterministic `r25b` TodoWrite plumbing from `r25` and added `r31` (live thread-to-thread `messages` delivery) and `r32` (opt-in 4-turn session soak).

## 0.7.0 (2026-12-10)

The Safeguards, Advisor, Auto-pilot, and Zero-Rex release. Agents verify their own Safeguards (plus required mechanical `HostCheck` gates with optional metric ratchets), an async Pre-land Advisor gives unanchored second opinions, opt-in Auto-pilot shepherds threads up to the human Sign & Merge boundary, PR Review unifies into the 3-pane workspace with explicit `Merge PR` / `Open PR` / `Merge locally` actions and native Sign-at-Land, the Coordinator board moves to a direct right rail paired with a braided multi-thread Strand bar and Tactile Model/Effort/Advisor/Auto-pilot deck, and launch/scrolling performance improves by 5×–120×. Built from `main` after #234.

### Smooth scrolling while threads work (#234)
- **Moving dot scopes, dither fields and the Advisor pulse repaint without rebuilding the window:** they paint from a published clock (`scope::LiveClock`, `dither::LiveFrame`, through Rune's `canvas_with_live`) at 30 fps. Before, every tick rebuilt the whole view, on every frame (120 Hz while scrolling), whenever any thread worked. In a 160-thread, 300-message project, a Loom Dev (debug) frame went from 4.3 ms to 0.7 ms at rest and from 4.8 ms to 0.9 ms while scrolling, and the view builds 0 times a second at rest instead of on every frame.
- **Message memo keys hash the project's threads once:** `prose::Links` hashes its roots and a hash of its thread map taken when it is made, so a view build no longer hashes every thread's title for every message.
- **Dispatch cards are memoized** like other messages, so a view build no longer flattens each card's full request text.

### Hub outbox & mid-send crash-recovery safety (`NoStrandedOutbox`, `NoUnreconciledSending`) (#240)
- **No stranded pending messages after workspace setup failure:** when worktree creation or `setup_cmd` fails (`hub/threads.rs::on_prepared`), Hub now drains `rt.outbox`, marks every unsent pending message `failed` on disk, and clears `pending_prompt` so failed messages are never stranded on a `Failed` thread or re-sent on a later retry (`begin` also keeps disk state `Queued` during setup retries, and `flush_outbox` drains remaining outbox messages on spawn/send failure).
- **Mid-send crash recovery across all thread states:** startup recovery (`hub/maint.rs::scan_transcript_into` and `apply_recovery`, plus `hub/mod.rs::load_project_inner`) now detects and reconciles durable `"sending"` user messages on `Stopped`, `ReadyForReview`, `Idle`, `Failed`, `WaitingOnYou`, and `Resolved` threads—marking them `uncertain`, halting the thread to `Stopped`, and never leaving `"sending"` unreconciled on disk. All 10 `LoomHubProtocol.tla` invariants now hold exhaustively (1,541 distinct TLC states), and both `fixtures/mbt-corpus.json` regression tokens flip from `known_fail` to `pass`.

### Built-in metric ratchets on HostChecks & rising-edge Nightly Verification (Phase 2B) (#241)
- **Optional numeric metric ratchets on `HostCheck` (`model.rs`, `store.rs`, `hub/threads.rs`, `view/settings.rs`, `view/review.rs`):** `HostCheck` profiles now accept an optional `MetricRatchet` (`max_growth_pct` and `unit`). Hub parses `metric=<num>` from stdout, compares it against the project's last landed `main` baseline stored under `LOOM_HOME` (`ratchet_baselines.json`), fails the check if growth exceeds tolerance (or if `metric=<num>` is missing), promotes passing observations to the baseline on merge, and renders a compact tabular-mono delta chip in the 40 pt Review strip.
- **Rising-edge Nightly Verification template in Scheduled (`schedule.rs`, `hub/maint.rs`, `coordinator/prompt.rs`, `view/scheduled.rs`):** added `ScheduleKind::NightlyVerification` with one-click presets (`MBT fuzz`, `Deep PBT`, `Binary-size audit`) in Overview › Scheduled. Each run fetches `origin/main` (falling back to local `main` when offline) into a temporary detached worktree, runs the declared `HostCheck` profile (including any configured ratchet), stays completely quiet when green, and wakes the Coordinator with a fix Start card only on a green → red rising edge.

### HostCheck-backed mechanical Safeguards & required project gates (Option D Phase 2A) (#243)
- **Mechanical HostCheck-backed Safeguards (`loom_core::checks`, `hub/checks.rs`, `hub/threads.rs`):** extended `Check` with `host_check: Option<String>` and `required: bool` (plus `Origin::Project`). When Hub runs a bound `Project.host_checks` profile outside the sandbox—either via worker `RunHostCheck`, direct UI **Re-run** (`Command::RunSafeguardHostCheck`), or Auto-pilot—output streams to a live `RunHostCheck` Log Card and Hub mechanically marks the Safeguard `Verified` or `Failed` pinned to `(head_oid, base_oid, patch_id)`, preserving clean-rebase carry-forward and refusing agent prose self-verification.
- **Required before land project gates (`HostCheck.required_before_land`):** added `required_before_land: bool` to `HostCheck` so every new code thread automatically inherits required profiles as non-removable Safeguards (`Hub::delete_check` refuses removal while the profile remains required in Project Settings › Workflow).
- **Auto-pilot required HostCheck loop (`autopilot.rs`, `hub/autopilot.rs`):** wired Auto-pilot Stage 5b (`RunningHostCheck`) to run unsettled bound HostChecks before Stage 6/7 (`PushPr`/`ReadyToSign`) and Stage 5c (`FixingHostCheck`) to feed red failure log tails back into the worker loop under the persisted circuit breaker while keeping the hard human Sign & Merge boundary untouched.
- **Project Settings & Safeguards popover UI (`view/settings.rs`, `view/checks.rs`):** added inline and form **Required before land** toggles on Project Settings › Workflow › Host checks, neutral mechanical profile badges (`⌘ <profile>`), live Loom Indigo `Running…` state, direct **Run / Re-run** buttons, and Poka-yoke omission/disabling of **Remove** on required checks, plus the `thread-safeguards-mechanical` headless scene.

### Fixed (#238)
- **Right Rail `Ready to land` action-row clipping (`view/queue.rs`):** replaced the non-wrapping `.wrap()` + `spacer()` row with a 2-slot `.flex_wrap().justify_between()` action bar and fixed-width (`min_w(86.0)`) `Details`/`Hide` toggle so **Review**, **Merge locally**, **Open PR**, and **Details** never clip off the right edge at default (440 pt) or minimum (384 pt) rail widths, on held cards, or under Auto-pilot **Sign & Merge locally**, with zero layout shift when toggling **Details**.

### Path-scoped Project Memory, `rejected_alternatives`, and 8 KB worker brief budget (#237)
- **Optional path-glob scoping & `rejected_alternatives` metadata (`loom_core::memory`):** memory entries (`Section`, `Candidate`, `RememberItem`, and coordinator `remember` actions) now accept optional `paths` globs (`*`, `?`, `**`, single `{a,b}`, trailing `/`) and `rejected_alternatives` notes stored cleanly in `<!-- loom: kind=...; hook=...[; paths=...][; rejected=...] -->` comments (unchanged format when omitted) and surfaced in `MEMORY.md` and worker briefs.
- **8 KB worker brief memory budget (`Memory::brief_index`):** `compose_brief` and `<memory_update>` now inject a budgeted, path-scoped memory index (`<= INDEX_MAX_CHARS = 8_000`) instead of raw `MEMORY.md`, prioritizing path-scoped entries matching paths extracted from the thread's title, prompt, and messages ahead of global entries, omitting unrelated path-scoped entries, and appending an omission notice pointing to `MEMORY.md`.

### Flag modified existing tests in Pre-Land Advisor and Review (#236)
- **Language-agnostic modified-test detector (`advisor::detect_modified_existing_tests_in_worktree`):** scans `git diff <base>..HEAD` for modified or deleted lines in existing test files (`tests/`, `spec/`, `__tests__/`, `*Tests/`, `test_*`, `*_test.*`, `*_spec.*`, `*.test.*`, `*.spec.*`, `*Test.*`, `conftest.py`) and existing inline test blocks (including deep Rust `#[cfg(test)]` modules via worktree brace-range inspection), while ignoring brand-new test files and pure-addition hunks.
- **Pre-Land Advisor packet & Review highlight:** includes a concise `## Modified existing tests` section in `PacketInputs` / `build_packet` (and instructs `SYSTEM_PROMPT` to scrutinize those edits for weakened assertions or dropped coverage) and surfaces a calm, collapsible **Modified existing tests** receipt above the Review diff (`view/review.rs`, `review-modified-tests` scene) without holding the merge.

### Opt-in YOLO / Auto-pilot thread-shepherding UI (Option A, 0 px CLS) (#231, #233)
- **Tactile Deck Auto-pilot chip & Floating popover (`view/model_deck.rs`):** added a fixed 24 pt `composer-autopilot` chip beside the Pre-land Advisor chip in the Coordinator composer footer (single-click switching across all 4 deck chips, zero layout shift) opening a Floating `autopilot-popover` with project enable toggle, Advisor finding threshold (`Blockers`, `Major+`, `All notes`), max retry loops (`1..=5`), one-click **Pause all**, and an explicit hard-boundary reminder.
- **Per-thread override, calm queue rail, and unambiguous Sign & Land boundary:** added the `thread-autopilot` strip chip + popover and `⋯` menu toggle in `view/thread.rs` (plus recovery and human-wins pause notices), fixed 2-line calm stage suffixes and hover/focus **Turn off** (with Undo toast) on `In progress` rows in `view/queue.rs`, Mix 2 Waiting Amber `Needs you` cards (`needs-autopilot:<tid>`) with **Open thread**, **Retry 1 loop**, and **Turn off for thread** for circuit-tripped or `PausedForHuman` escalations, and Ready Green **Ready to sign** cards with the region's single Contrast **Sign & Merge PR #N** / **Sign & Merge locally** button (matching Review).
- **Workflow settings, scenes, and driven UI tests:** added Auto-pilot defaults and per-project overrides to Loom Settings › Workflow and Project Settings › Workflow, added `autopilot-popover`, `autopilot-tripped`, and `autopilot-thread` headless dark/light scenes, and added driven CLS, a11y bridge, and live Hub round-trip UI tests.

### Hub merge & outbox protocol safety (`NoWorkDuringMerge`, `NoStrandedOutboxHealthy`, `NoConcurrentMerge`) (#232)
- **No worker turns or state clobbering during a merge:** sending a message (`send_to_thread`, `send_thread_with`, `send_queued_now`, peer messages), asking for a rebase, opening a PR, or marking a thread done is now refused with a toast while the thread is `Landing` or has a merge job in flight, and `Hub::merge` refuses threads that are `Working`, preparing, or holding a worker slot.
- **No stranded pending outbox messages:** `Hub::merge` now refuses `Queued` threads or any thread with pending messages in `rt.outbox`; `after_turn`, `force_stop`, and the 30 s `gap_since` timeout dispatch any remaining pending outbox messages once idle; and pausing/halting an in-flight turn demotes undelivered `rt.outbox` messages to `rt.held` (`Delivery::Queued`) so they are neither stranded nor auto-sent on resume.
- **Per-thread and same-repo merge serialization:** `Hub::merges_in_flight` tracks active merge jobs by `(slug, tid) -> canonical repo path` across local `merge`, `merge_pr`, and `check_and_merge`, refusing duplicate thread merges and concurrent merges against the same repository checkout. Merging a clean `ReadyForReview` thread with no pending outbox remains permitted while a project is `Paused`.

### Offload Review loading and turn-end file checkpoints off the Hub actor loop (#229)
- **Non-blocking Review loading (`Hub::load_review`):** moved `git::facts_and_base`, `git::diff`, `git::merge_blocker`, and `git::resolve_head_oid` off the Hub actor thread onto a dedicated bounded `loom-review` worker thread (`ReviewWorker`) with in-place per-thread request coalescing, early mid-run cancellation on supersede, and `review_seq` fencing, cutting Hub actor-loop blocking from ~123 ms to 0.017 ms (frozen `--release` median).
- **Non-blocking turn-end checkpoints (`Snapshots::snapshot`):** moved regular turn-end `Snapshots::snapshot`, `changed_between`, and `tree_of` calls onto a dedicated FIFO `loom-checkpoint` worker thread (`HubMsg::CheckpointReady`) with non-blocking `Queued` outbox deferral until a thread's in-flight snapshot finishes (`dispatch_outbox`/`start_queued`) and synchronous barrier drains before `Merge`, `Revert`, `Archive`, `Delete`, `collect_checkpoints`, and Hub shutdown, cutting Hub actor-loop blocking on turn end from ~136 ms to 0.090 ms (frozen `--release` median) with zero lost or out-of-order checkpoints.

### Explicit local-only Land vs. GitHub PR merge & local-ahead Push main cue (#224)
- **Unmistakable destination before clicking (Option B):** Review, Right Rail `Ready to land` cards, and the Command Palette (`⌘K`) now use verb-first labels naming the exact destination (`Merge PR #N`, `Open PR`, `Merge locally`). When Pull requests is enabled and no PR exists yet, **Open PR** takes the single Contrast fill while **Merge locally** sits beside it in Outline (with safeguards still gating local and PR merges while Open PR stays ungated).
- **No silent local-merge fallback in `Hub::merge`:** `Command::Merge` now carries an explicit `MergeTarget` (`GitHubPr` vs. `LocalOnly`). When a GitHub PR merge is requested and no open pull request exists on GitHub, Hub refuses cleanly with guidance to **Open PR** or **Merge locally** instead of silently running a local `git merge --no-ff`.
- **Local-ahead `Push main` cue:** when local `main` (or the repository's base branch) is ahead of `origin/<base>`—such as after an explicit local merge—Loom surfaces a calm, zero-CLS cue with a **Push `<base>`** action on Review, the Right Rail, and the Command Palette. Pushing is strictly fast-forward (never force-pushes `main`), and non-fast-forward rejections surface cleanly with `git pull --rebase` recovery guidance and a **Retry push** button.

### Virtualized conversation/thread rows, async startup CLI probes, and parallel Files tab scans (#225)
- **O(viewport) Coordinator and Thread lists (`virtual_rows`):** migrated `view/conversation.rs` and `view/thread.rs` from `.virtualize(...)` to Rune's `.virtual_rows(...)` with `virtual_rows_version`. Typing, streaming, and scrolling in long Coordinator conversations (1,250+ entries) and long Thread transcripts (500+ items) now build only mounted viewport rows instead of rebuilding every offscreen entry per keystroke (4.9× faster Coordinator keystrokes, 7.6× faster `view::view`, 4.4× lower scroll tail latency, 5.8× faster at 3,000 entries in `ui_perf`).
- **Instant launch to projects (`Hub::startup`):** moved real-CLI probing (`gh`, `pi`) off the synchronous `Hub::new()` / `Hub::startup()` / `Command::Recheck` path onto a background `loom-probe` thread with parallel provider probing, delivering projects, threads, and safeguards immediately (~12× faster time-to-projects, cutting ~5.5 s of blank-window wait at launch).
- **Faster Files tab scanning and search (`files.rs`, `view/files.rs`):** parallelized worktree scans across up to 8 workers with concurrent `git diff`/`ls-files` (6.1× faster across 10 worktrees), bounded `files::head` to an 8 KB read instead of reading whole files (17.5× faster on 10 MB files), and added an ASCII fast path in `files::fold` / `content_hits` (2.0× faster content search).

### Smooth Coordinator Strand animation (no mode flashes or phase jumps) (#221)
- **Eliminated intermittent mode flashes below the Coordinator:** `scope::coordinator_bar` now yields to single-tone Coordinator Indigo only while the current project's Coordinator is actively busy (ignoring 7-second post-turn outcome lines and other projects' busy coordinators), and `scope::coordinator_tone` keeps a steady tone while busy instead of flipping when background threads start or stop tool calls.
- **Continuous strand phase and stable filament slots:** added `scope::PhaseTracker` (`phase += dt * speed` in `f64`) so `Thinking ↔ Working` transitions never jump phase by `t * Δspeed` or wrap hourly, and assigned each braided thread a collision-free sticky `fiber_slot` so `t.updated` recency churn and sibling departures never swap wave frequencies or directions.

### Patch-ID carry-forward for Safeguards and Auto-Advisor on clean rebases (#223)
- **No false invalidation on clean rebases:** verified Safeguards (`Evidence`) and completed Pre-land Advisor reviews (`AdvisorRecord`) now persist the effective `base_oid` and stable `git patch-id --verbatim (whitespace-sensitive)` of the thread's diff. When a thread rebases cleanly onto an updated base branch with the same `patch_id`, a strictly advancing base, no overlapping files between `old_base..new_base` and the thread's diff, and no build/dependency/harness-sensitive base changes (`Cargo.toml`, `Cargo.lock`, `rust-toolchain*`, `scripts/verify.*`, `bin/agent-cli`, etc.), Hub automatically carries forward `Verified` Safeguards and `Done` Advisor reviews to the rebased head—suppressing unnecessary `safeguard_nudge` turns and redundant Auto-Advisor runs.
- **Fail-closed on content or sensitive changes:** any commit or rebase that changes the diff `patch_id`, touches an overlapping file, or moves across a sensitive build/harness file still invalidates Safeguards (`Stale`) and triggers fresh Auto-Advisor review as before. `Failed` and `Needs you` safeguards are never carried forward, and manual **Second opinion** runs always bypass dedupe.

### Instant, anchored expansion for large tool-call rows (#222)
- **No more multi-second blank-screen delay on large tool-run rows:** thread tool-run rows now use Rune's `El::fold_glide` spring (bypassing the 450 pt/s streaming growth cap) and anchor their clicked header with `Tx::keep_on_screen` (removing the scale-from-center `appear` transition on the expanded call list). Expanding a 73+ call run keeps the clicked row anchored in place and glides the first tool calls into view within ~180–250 ms instead of flinging the header off-screen and stalling behind a blank viewport for 5+ seconds.

### Native Sign-at-Land in Hub (Zero-Rex Phase 2) (#217, #220)
- **Code workers commit unsigned without hanging on a signing prompt:** Hub now injects `commit.gpgsign=false` via git's `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_N`/`GIT_CONFIG_VALUE_N` environment overrides into code worker sessions (preserving any existing `GIT_CONFIG_COUNT` entries and never modifying `.git/config`), so autonomous commits and rebases never stall on Touch ID or signing prompts.
- **Host-side Sign-at-Land on Merge PR:** when you press **Merge PR** on a repository with `commit.gpgsign=true`, Hub signs only the unsigned tail in `origin/<base>..HEAD` once on the host via `git commit-tree -S` (120 s timeout with process-group kill), verifies byte-for-byte identical trees, mapped parents, author/committer metadata, and commit messages, atomically CAS-updates `refs/heads/<branch>` via `git update-ref`, force-pushes with pinned `--force-with-lease` (rolling back the local ref on lease/push failure), polls `gh pr view --json mergeable` across backoff delays when GitHub reports `UNKNOWN`, and merges pinned with `--match-head-commit <signed_head>`. Verified safeguards pinned to the identical-tree unsigned head are re-anchored to the signed head if a later GitHub merge gate refuses, so retrying never triggers a second signing prompt.
- **Live Signing progress on the Review strip:** Hub emits `PrProgress::Signing { count }`, `Pushing`, `CheckingMergeable`, `Merging`, and `Idle` so the Review strip shows clear progress (`Signing N commits…` with a Touch ID / signing prompt tooltip, tucking disabled `Push to PR` into `⋯` for zero overflow at both 1280×800 and 900×560).

### Project-Declared Host Check Profiles (Zero-Rex Phase 3) (#218)
- **Project-Declared Host Check Profiles (`Settings › Workflow`):** projects can declare user-approved named host checks (such as `gate` or `xcode-test`, stored only in `project.json` under `LOOM_HOME`, never read from the repository) with inline validation and immediate Undo-over-confirm deletion. Sandboxed Pi workers invoke them by profile name via `RunHostCheck`, routed through Loom's permission gate (`Auto` runs automatically; `AcceptEdits` and `Manual` prompt with the exact command and offer a narrow revocable `cmd:host-check:<name>` project grant; `DontAsk` denies unless granted; `Plan` refuses). Once approved, Hub executes the configured command outside the sandbox in the thread's worktree with scrubbed build env + `$LOOM_OUTBOX`, streaming live stdout/stderr directly into a Log Card and terminating the process group cleanly on Stop or timeout.

### Single-click switching and scoped popovers for Model, Effort, and Advisor (#219)
- **One-click switching across composer footer popovers:** clicking Model, Effort, or Advisor while another of the three popovers is open now switches directly to the clicked popover in one click (no dismiss-first click) in both Coordinator and Thread composers. Clicking the active chip toggles it closed, and clicking elsewhere or pressing Escape dismisses it.
- **Scoped Model and Effort pickers:** the Model chip now opens only the 2-column family-clustered model picker (`420 pt`), the Effort chip opens only the compact 5-step Signal-Bar Effort strip (`320 pt`), and the Advisor (`Auto`) chip keeps the full Pre-land Advisor deck (policy, Advisor model, and Advisor effort).

### Retire Coordinator board & add braided multi-thread Strand bar (Option A) (#215)
- **Clean chat rhythm in the Coordinator (Jakob's Law):** stopped mounting the Coordinator board inside the conversation list so sent messages, replies, and chronological turn-outcome lines sit directly above the composer without a status box wedged in between.
- **Direct 1-click `In progress` and dedicated `Ready to land` rail section:** unfolded `In progress` unconditionally in the right rail (removing the folded `N in progress · in the conversation` redirect), including peer-waiting threads with chain icons and inline **Stop waiting**. Added a dedicated **Ready to land** section between **Needs you** and **In progress** with `After`-chain indentation, **Review** and **Land** buttons (strictly honoring hard Safeguards landing gates D1), a progressive-disclosure **Details** drawer reusing inline Safeguards (**Ask to verify** / **Confirm**), **Ask thread to rebase**, **Ask thread to fix**, **Send comments (N)**, and **Remove link**, plus hover-hold and scroll-anchor stability so cards never shift under the pointer.
- **Braided multi-thread Coordinator Strand (`scope.rs`):** extended the Coordinator composer's existing 22 pt bottom track to weave up to 6 active/waiting/ready/failed/queued project threads as distinct colored lifecycle filaments (Indigo Working/Thinking, Amber frozen knot Waiting/Stalled, Green converged cord Ready, Red snapped Failed, Muted Queued), yielding to Coordinator Indigo while the Coordinator is busy and strictly honoring Single Focal Strand, Reduce Motion, and zero offscreen ticking.

### Native base fetch, Sync base, lease force-push, and pinned PR merge (Zero-Rex Phase 1) (#216)
- **Fresh thread bases with graceful offline fallback (`git::fetch_base`):** generalized `devsync`'s bounded 20 s process-group-killed fetch into `loom_core::git::fetch_base`. New worktrees (`prepare()`) and conflict rebases (`AskRebase`) fetch `origin/<base>` first so threads fork and rebase onto the latest remote base without touching local checkouts, falling back cleanly to local `<base>` with a calm transcript note when offline. Worker briefs and rebase prompts now target `origin/<base>` and guard against stale `REBASE_HEAD`.
- **Standalone Sync base (`Command::SyncBase`):** fast-forwards clean local base branches to `origin/<base>` on demand (available in the Review overflow menu and the `⌘K` Command Palette) without ever touching dirty, diverged, or non-base checkouts.
- **Smart Push to PR with pinned `--force-with-lease` and `base_oid` re-pinning:** `pr::push_and_open` detects rewritten branch history after a rebase, pushes with `--force-with-lease=refs/heads/<branch>:<remote_oid>` (never forcing base branches or unknown remote commits), re-pins `workspace.base_oid` to `merge-base(HEAD, origin/<base>)` so Review diffs and Advisor stay accurate, and surfaces the real git rejection line (never `To https://...`) in the Review failure banner with inline **Retry push**.
- **Bounded `mergeable=UNKNOWN` polling and `--match-head-commit`:** `pr::merge_remote` polls GitHub with exponential backoff (2 s / 4 s / 8 s) while GitHub computes mergeability right after a push, fails immediately on `CONFLICTING` PRs, and passes `--match-head-commit <oid>` to `gh pr merge` so merges are pinned to the exact verified head.

### Pre-land Advisor and diff counts refresh base OID after thread rebase (#214)
- **No more false Advisor findings from already-merged `main` commits:** when a code thread rebases onto a newer base branch (local `base` or `origin/<base>`), Loom now computes the effective merge-base (`git::effective_base`) and refreshes `workspace.base_oid` in `thread.json` on turn end, Review load, and Advisor runs. Pre-land Advisor reviews, `git.ahead` counts, Review diffs, and Coordinator changed-file digests now diff only the thread's own commits while preserving landed-branch detection and stacked-branch fork points.

### Thread activity rail alignment, phase anchoring, and call-count reconciliation (#212)
- **Live `Thinking…` dot aligned to the activity rail:** the thread dock's live status dot now sits out of flow on the exact vertical rail axis (`col_left - 14 pt`) as the activity dots above it, with its text flush against the column edge instead of indented inward.
- **Tighter, rail-anchored phase labels:** group labels (`Exploring`, `Editing`, `Testing`, and task-list steps) tighten from 22 pt to 18 pt, align 6 pt in with their tool-run text, and connect to the incoming rail line via a subtle 6 pt hairline tick so they read as headings for their run instead of floating in the gap.
- **Reconciled folded tool-run call counts:** repeated `codemode` and other grouped tool calls (`ToolKind::Other`), single-program `Bash` runs, repeated single-file edits, and repeated task-list updates now show their call count (`×N` or `N times`) when called more than once so the summary line reconciles with the right-hand `N calls` total.

### Loom Dev Rebuild & Relaunch stops and explains when `git pull` cannot fast-forward (#206)
- **No more silent stale rebuilds:** when Loom Dev › **Rebuild & Relaunch** (`⇧⌘R`) cannot fast-forward the checkout to `origin/main` (for example, an uncommitted tracked file, a diverged branch, an untracked conflict, or a failed fetch), it now pauses before building and opens a dialog naming the exact blocker (including uncommitted file paths) with **Cancel** and an explicit **Build local** escape hatch instead of silently building the older local `main` and quitting over the toast.
- **Bundle `PATH` forwarded to `git fetch`:** `loom_core::devsync::sync_with_path` now receives `LOOM_DEV_PATH` so `git` and credential helpers (such as `gh auth git-credential`) resolve reliably even when `Loom Dev.app` was launched by Finder or `open` with macOS's minimal launchd `PATH`.

### 120x faster project launch and switching (#203)
- **Direct git `HEAD` resolution without spawning `git`:** syncing thread branch heads at launch and project open now reads `.git`, `HEAD`, loose refs, `packed-refs`, pack `.idx`/`.pack` headers (following `OBJ_OFS_DELTA`/`OBJ_REF_DELTA` chains), and loose commit headers directly in Rust—falling back to `git rev-parse` on non-standard layouts (tags, reftables, alternates). Opening a 121-thread / 91-worktree project dropped from ~848 ms to ~4 ms (~212x faster), and cold launch + project open dropped from ~1,867 ms to ~15 ms (~122x faster).
- **Single-pass crash recovery and flat work-stealing load:** launch now reads each thread's `transcript.jsonl` at most once via a single SIMD scan and zero-allocation probe, checks `coordinator/turns/*.json` tails via `openat` + 64-byte `SEEK_END` instead of reading 25+ MB of prompts, scans `dispatch.jsonl` in O(N) instead of O(N²), runs project reads in one flat worker pool, and uses POSIX `fsync` on macOS in `store::write_atomic` instead of `F_FULLFSYNC`.

### Unified PR Review inside the 3-pane workspace (#201)
- **One workspace, zero shell teardown:** Review now renders inside the centre pane of the 3-pane `SplitView` (keeping the sidebar, Needs-you rail, toolbar tools, and `Cmd+J` bottom terminal live in the reviewed thread's worktree) under a single-line Newsreader breadcrumb (`project › thread › Review`) instead of tearing down into a separate full-window page.
- **Unified 40 pt Review strip and smart-collapse Safeguards:** replaces the crowded multi-button summary bar and always-expanded Safeguards box with a 40 pt strip matching the thread strip (`focus_edge` along the bottom floor, state pill, copyable `branch → base` chip, tabular green/red diff counts, clickable PR chip opening GitHub, at most 2 inline actions, and a `⋯` overflow menu for Add safeguard…, View on GitHub, Second opinion, Ask thread to fix/rebase, Copy merge command, and Refresh diff). Safeguards collapse to a compact chip + popover when all verified or empty and auto-expand inline as a v2 `lifted_card` only when unsettled; the Comments bar hides when zero comments exist.
- **v2 tokens, uniform insets, accurate error recovery, and instant keyboard transitions:** inline Safeguards and diff comment cards use borderless `theme::lifted_card` surfaces (12 pt corners) aligned on a uniform 16 pt inset capped at `theme::WIDE` (1,040 pt). PR push failures on an already-open PR now report `"Push to PR #N failed"` with an inline **Retry push** button, keyboard transitions (`Shift+Cmd+D`, `Cmd+[`, `Esc`) switch instantaneously via `tx.instant()`, and the 40 pt strip stays mounted during diff loading for zero layout shift.

### Clickable URLs in user messages (#193)
- **Bare `http://` and `https://` links in user bubbles:** web addresses you send in the Coordinator or a Thread now render as styled, clickable links that open in your default browser, matching agent prose links while leaving trailing punctuation outside the link and keeping text selection and `@t-NNNN` thread mentions intact.

### Rows are no longer joined onto a torn line after a crash (#196)
- **Torn last line:** if Loom stopped while it wrote a row to a conversation, transcript or other `.jsonl` file, the next row was written onto the half-written line, so that row did not load. Loom now starts a new line first, so only the half-written row is affected.

### Async pre-land Advisor (#192, #202, #211)
- **Unanchored second opinion with zero worker drag:** after a code thread finishes with commits (or when you press **Second opinion** on Review), Loom runs an asynchronous, read-only Advisor review against only ground truth (`prompt.md`, `checks.json` safeguards stripped of worker self-grades, raw `git diff <base>..HEAD`, latest gate/verify and snapshot receipts, and repository invariants — never the worker's transcript or summary).
- **Bounded read-only worktree lookups:** the Advisor can call `Read` and `Grep` inside the thread worktree (capped at 5 turns, enforced by Loom's bundled `loom-coordinator.mjs` extension) to inspect unchanged callers and helpers before flagging a finding.
- **Safeguards escalation and calm collapsible receipt:** findings that touch a stated Safeguard, acceptance criterion, or irreversible risk escalate directly into `checks.json` (`Origin::Advisor`, hard-gating landing with no new state machine or Coordinator mediation). Both Review and the thread view render one calm collapsible receipt line (clean reviews collapse to a quiet green checkmark), and Advisor spend is booked in `usage.jsonl` under `scope: "advisor"`.
- **Configurable defaults and per-project overrides:** Loom Settings › Agents and Project Settings › Agents configure the Advisor model/effort (default `anthropic/claude-opus-5-5` at `high`) and **Pre-land review** policy (**Different model** by default, **Always** for unanchored fresh-eyes review even on the same model, or **On demand**).
- **In-place Model, Effort, and Advisor composer controls (Option A):** both Coordinator and Thread composer footers now pair a compact Prompts book icon with clickable Model and Signal-Bar Effort triggers (opening a shared 2-column family-clustered Model Card Grid + 5-step ascending Signal-Bar Effort strip) beside a hairline divider and a quiet Advisor chip (`Auto`, `Always`, `Off`, `Same model`, or `Reviewing…`). Clicking the Advisor chip opens a Project-wide popover with the 3-way policy strip, contextual guidance (including explicit same-model skip guidance in Thread), Project Advisor Model/Effort deck, and a Thread-only **Run second opinion** button.

### Unified Strand design language and Converging Strands icon (#194, #197)
- **Single Focal Strand & calmer optics (`scope::bar`):** at most one Strand moves on screen at a time—the active centre composer (22 pt), switching truthfully between calmer `Thinking` filaments (`speed 0.52, energy 0.68`) while starting/thinking/writing and `Working` filaments (`speed 1.05, energy 1.02`) during active tool calls or merges, with calibrated dark-mode indigo glow (`0.52` core, `0.11` halo). Queue `Needs you` cards keep their still 16 pt lifecycle Strands (amber knot when Waiting, converged green cord when Ready, frayed red strands when Failed, trailing wisps when Parked) so blockers win visual hierarchy, while `In progress` rows stay compact without a moving bar (taking the static 6 pt `focus_edge` when open in the centre). The 30 fps scope clock ticks only on `Screen::Main` when a moving composer bar is mounted, and moving frames bypass the still-bar `SEEN` cache so resting cards stay cached.
- **Zero-Bayer chrome & one signal per surface:** the composer's old dissolving grain, the 48 × 14 dot field on a thread's live line, and every Bayer 4×4 `top_mist` across the sidebar, Coordinator anchor, Overview rows, thread strip, and Review header are gone—replaced by a slim, static 6 pt bottom Strand edge (`scope::focus_edge`). Nothing moves when nothing is working, and Reduce Motion shows a still woven frame.
- **Converging Strands icon, project marks, empty states & reactive Fresh Home:** Loom's and Loom Dev's app icons (`assets/Loom.icns`, `assets/LoomDev.icns`) and the launch mark now show three asymmetric luminous filaments entering loose from the left, interlacing through a glowing nexus, and emerging unified on the right (with a bolder `--small` master for 16 and 32 px). Project letter-marks pair crisp Figtree initials with a subtle filament horizon (replacing the 5×7 pixel font), empty states show loose Strand ideation filaments, the Weave project tile draws the converging strand topology, and Fresh Home carries a reactive Strand ideation panel (`conv-welcome-strand`) whose loose filaments gather and pull taut as you type your first message.

### Slash picker and runnable command safety (#190)
- **Keep text after the caret when picking a `/skill`:** picking a skill now replaces only the active `/query` span up to the caret instead of deleting words or punctuation after it, and inserts a space before a newline instead of jumping the caret onto the next line.
- **Safer shell command staging and heredoc preservation:** `>` redirects with shell expansions (`$`, `*`, `?`, `{`, or `~` other than `~/`) now stage instead of auto-running, fenced shell blocks keep raw lines inside heredocs and multi-line quotes, and transcript mode matches column-0 prompts so indented output like curl's `  % Total ...` is not parsed as a command.

### A thread's state and workspace carry their facts (simplify P2.3) (#199)
- **Older builds will not read data this build writes.** In `thread.json` and in each checkpoint row, `state` is now an object that holds only what that state needs: why the thread waits (a permission with its ask, a question, a usage-limit park, a merge conflict), a failed thread's pending retry, and when a thread was closed. The flat `reason`, `ask`, `limit_park`, `limit_resets_at`, `retry_at`, `retry_cause`, `retry_stopped_at` and `resolved_at` fields are gone. A thread's `repo`, `branch`, `base` and `base_oid` now sit in one `workspace` object: a worktree, the repo itself, or none for a research thread. `cwd` stays. An older build cannot read these files.
- **This build reads every old file and row.** Each old reason comes back word for word, a pending retry and a park stay pending, a closed thread with no close time on file is never cleaned up for its age (as before), and a code thread an older build wrote without a repository name (a fan-out thread) still reads as having none, so its files, checkpoints and prompt stay as they were. A round trip of a copy of real data (6 projects, 45 threads, 157 checkpoint rows) through the store keeps every fact. A state word this build does not know still fails to load, as before.
- **The coordinator can still idle or close a thread parked on a usage limit**, as before this change; only its "waiting on you" keeps the park.
- **A chat revert to a parked or retrying point** puts the thread back as parked for a manual resume, or failed with no retry, so a revert never starts a turn by itself.

### Conversation and transcript rows are typed (simplify P2.2) (#195)
- **Older builds will not read data this build writes.** Conversation and thread transcript rows now hold only the fields their kind uses, and a note that a quit cut off your message is stored as `interrupted` (it was `status: "interrupted_user"` with the message in `asked`). An older build reads such rows wrongly or not at all. This build reads every row that older builds wrote: all 4,233 rows of a copy of real data load as their kind, and none loses a value.
- **No row is lost on a rewrite:** a conversation or transcript line this build cannot read (a kind from a newer build, a torn last line) is kept and written back byte for byte. Before, a rewrite of the file dropped it, and the next row could reuse its number.
- **Old rows with empty fields load again:** older builds left a text or list field out of a row when it was empty. Rows of that shape (a thread card from before Loom recorded what the thread was asked, the receipt of a question with no words, a pi tool call with no id, a card with no items, an outcome with no title) read as unknown and were hidden. They now load, with the field empty.
- **Safeguard receipts on report cards** store their kind (`added`, `verified`, `failed`, `needs_you`, `open`, `removed`) as a fixed word. A report with a word this build does not know is kept as it was.

### New on-disk format for typed fields (simplify P2.1) (#195)
- **Older builds will not read data this build writes.** Loom now stores a thread's `origin` and `kind`, a project's permission mode, a checkpoint's `kind`, a comment's `side` and `state`, and a memory entry's `kind` as fixed words. This build reads every old file and row. A word it does not know stays as it was read (a thread `origin` of `fanout`, a checkpoint `kind` of `archive`). An unknown permission mode reads as `manual`, the mode that asks the most.
- **Rewrites no longer drop rows:** when Loom rewrites a checkpoint or memory file, a line it cannot read is written back as it was. Before, that line was deleted.
- **Engine types:** effort levels, how a session starts (new, resume, or a session file), and a permission decision are now types, and a turn's token usage arrives with its end. No file changes for these.

### Thread command log cards (#187)
- **Aligned to the 760 pt column:** streaming and completed command log cards now stay aligned to the 760 pt thread column instead of widening out to 1,040 pt when a long compiler or path line overflows; long lines truncate with the full line on hover.
- **No false logfmt/middot splitting on plain output:** `agent-cli` `line=...` output and plain command lines containing `key=value` tokens followed by regular words now render verbatim instead of reordering words and joining them with ` · ` middots.

### Agents work their own safeguards (#181, #183, #184, #185, #186, #191)
- **Safeguards reliability fixes:** coordinator reports are no longer dropped when a safeguard nudge is skipped on a non-idle thread; **Undo** on a coordinator safeguards receipt matches coordinator origin and text so it never deletes an unrelated safeguard that reused a deleted id; turn-end safeguard updates preserve untouched stale and mid-turn user/coordinator safeguards for the next `<safeguards>` diff block; cached branch heads stay in sync on load, open, non-completed turn ends, and merge refusal so UI/readiness and `Hub::merge` agree.
- **Safeguards in the thread strip, report cards, board, and sidebar:** the thread strip shows a safeguard chip (`settled/total`, green when settled, amber when unsettled, hidden when none) whose popover lists read-only safeguard rows with evidence, Confirm/Remove (Undo), **Ask to verify**, and an Add field. Turn report cards carry a compact receipt block for safeguards added (with `why` and **Remove**), verified, failed, or flagged **Needs you**, alongside the existing `Verified:` line. Coordinator board details show read-only safeguard status rows with evidence, **Ask to verify**, and inline **Confirm** on `Needs you` rows. The sidebar turns amber ("Waiting on you") for `Needs you` safeguards on threads that reported done—never for `Open` or `Stale` safeguards.
- **Safeguards on the Review page:** each safeguard row shows a status glyph (verified, stale, needs you, failed, open, or confirmed), who added it, an expandable mono evidence line with `Ran this turn` / `Not seen in this turn` and commit hash, inline **Confirm** on rows holding Merge, and a `⋯` menu (Confirm, Ask to recheck, Remove with Undo). While any safeguard is unsettled, **Ask to verify** is the primary action beside a disabled Merge button (no "Merge anyway"), Open PR stays ungated, and diff comments offer **Add as safeguard**.
- **Agents prove their merge checks:** a thread now reads each merge check with its id and reports on it at the end of a turn: verified with the command it ran and its result line, failed with the reason, or needs you with what you must check. Loom keeps a check open when the agent gives no evidence, pins a verified one to the branch's current commit, and notes when the command the agent quotes did not run in that turn.
- **Agents add care where they see risk:** a thread can add up to 3 checks a turn (12 a thread) when it spots an edge case, a migration or a public interface, with a one-line reason. It cannot remove one you or the Coordinator added, and only you can tick one off.
- **A new commit asks for proof again:** when the branch moves, the thread's next message names each verified check as stale.
- **Safeguards gate landing hard everywhere:** Merge (local and GitHub PR) refuses while any safeguard is Open, Stale, Failed, or Needs you at the branch's current commit, with no bypass. Open PR is ungated (pushing lands nothing) and adds a `## Safeguards` section with each safeguard's state and evidence to the PR description.
- **Readiness and automatic nudge:** board readiness reports safeguards by state (`safeguards N of N verified`, `N safeguard(s) needs you`, `failed`, `stale`, `unverified`), with Needs you first. When a thread reports done with Open or Stale safeguards, Loom sends one follow-up per commit asking it to verify them (configurable via **Nudge on unverified safeguards** in Settings › Workflow, default on).

### Rebuild & Relaunch builds the newer of local and remote (#182)
- **Merged on GitHub, built in Loom Dev:** Loom Dev › Rebuild & Relaunch first fetches the checkout's branch. When the remote is ahead and nothing is uncommitted, it fast-forwards before the build, and the toast says "Pulled 2 commits from origin/main."
- **Local work is never lost:** unpushed local commits are built as they are. Uncommitted changes, a branch that has diverged from the remote, or a remote that does not answer in 20 s leave the checkout untouched, and the toast says why, for example "Kept local main: 3 files uncommitted. origin/main is 2 commits ahead." The build still runs offline.

### Skills anywhere in a message (#179)
- **Type `/` anywhere:** the skill list now opens for a `/` after a space or a new line, not only at the start of a message. Picking a skill puts `/skill-name ` in place of the word you typed and keeps the rest of the message. A path, a URL or a slash inside a word opens nothing, and Esc closes the list for that word only.
- **Mid-message skills reach the agent:** the coordinator gets a `<skill>` tag for each known skill a message names, wherever it is, and passes each one on. Threads are told that `/skill-name` anywhere in a message asks for that skill.

### Done is not Merged, typing is never lost, and every press answers at once (#171)
- **Done says how it ended:** Review of a thread marked done whose branch never reached its base reads "Marked done, not merged", and Merge stays live. Only a branch that is in its base, or a pull request merged on GitHub, reads "Merged". Review stays in the thread's ⋯ menu for every code thread, done ones too, and stays the strip's filled button while a done thread has commits that did not land.
- **A sent message shows at once:** it appears on the frame you press Enter, a step quieter, with "Sending…" under it, in the conversation and in a thread. If Loom refuses it (a paused project), or no answer comes within 30 seconds, your words, images, paste chips and citations go back into the composer.
- **Drafts follow their thread:** switching threads keeps what you typed in each thread's composer, and reopening a thread brings it back. Unsent coordinator and thread text is saved and comes back after Loom quits.
- **Send again:** when Loom quit while the coordinator worked on your message, that line now has Send again, which sends the message as new. It goes once a later message has the same words.
- **No blank frames:** Review shows its header, Back and "Loading the changes…" the moment you press it. Merge reads "Merging…" and takes no second press. A permission or question card swaps its buttons for "Sending your answer: …" on the press. A thread opened right after launch says "Loading the transcript…" until it arrives.

### Undo instead of a confirmation, bigger hit targets, clearer names for screen readers (#170)
- **Delete at once, undo from the toast:** deleting a saved prompt or a merge check no longer opens a dialog. It goes at once, and the toast offers Undo for 10 s. Undo puts a merge check back as it was: ticked or not, linked to its comment, in its place. Deleting a project and ending a terminal session still ask first.
- **24 pt hit targets:** the delete buttons on merge checks and Review comments, Edit and Delete in the prompt picker, the remove button on a citation and on a queued coordinator message, the image viewer's colours, and a toast's Undo now take a 24 pt press area.
- **Each button names its row:** in the queue and on the board, VoiceOver and automation hear "Review Fix flaky checkout total test", "Resume <title>", "Allow once: <title>" and "Deny: <title>" rather than the same word for each card. A citation chip's remove button is "Remove citation 2", an attached image's is "Remove image <file name>", and a suggested merge check's button is "Accept <check>".

### Developer tooling (#172, #173, #174, #180, #226, #227, #228, #230, #235, #239, #242)
- **Faster first builds in worktrees:** when no completed thread has a build seed yet, Loom now clones the repository checkout's `target/debug` folder with APFS `clonefile(2)` so the first thread reuses compiled dependencies instead of building from scratch.
- **`scripts/env.sh` seeds a new worktree's `target/debug`** with APFS `clonefile(2)` from the main checkout, the newest `.worktrees/*` sibling or the Loom Dev seed (same `rustc`, no build running; `LOOM_SEED_TARGET=0` opts out). With `sccache` on it also sets `CARGO_INCREMENTAL=0` (when unset), so worktrees share cached workspace crates. A fresh worktree's first `cargo build --workspace` drops from 79 s to 17 s.
- **Quicker static checks and tests:** `agent-cli checks` and the gate run the static checks up to 8 at once, `verify.py` runs the other `cmd` checks in parallel after the scene batch, and `--scene-batch` builds tree-only scenes in parallel. Hub tests use a 50 ms report debounce (`HubOptions::report_debounce`, 2 s in the app), process waits poll from 1 ms, and test repositories copy one template repo.
- **`gate --changed` skips the full gate for prose.** Every `*.md` file except `DESIGN.md`, `.claude/` and `evidence/` count as docs, so `CHANGELOG.md` and `STATUS.md` no longer send a change to the full gate. `scripts/check_*.py` runs only the static checks, `assets/` runs `loom-app` and the scenes, and `fixtures/` runs `loom-engine` and the crates that use it. A `scripts/verify.py` change that only adds or edits `CHECKS` or `SCENE_KEYS` rows runs those rows plus the crate scope. Over the last 60 merged pull requests, 12 now take the full gate, not 57.
- **`gate --rebase` after a rebase.** Each passing gate writes `evidence/gate/pass.json` (head, base, and the patch-id of the code diff). If the code patch is the same after a rebase, the base moved without touching the thread's files, and the move changed no harness file or `Cargo.lock`, the gate runs the build, `cargo test --workspace --no-run`, the static checks and the test binaries the thread edited (`scope=rebase-compile`). Otherwise it runs `gate --changed --base origin/main` and says why.

### Keyboard-first thread navigation, palette verbs, and title-first mentions (#167)
- **Thread verbs in the Command Palette (⌘K):** when a thread is open, `⌘K` now offers Back to Coordinator, Review changes, Merge thread, Open checkpoints, Stop thread, Resume thread, and Mark thread done / Reopen thread, alongside Next / Previous needs you. Thread rows in `⌘K` show their live state beside the project name and rank active threads ahead of done ones.
- **Global shortcuts for daily rituals:** `⌘[` (or `Escape` with no overlay open and terminal unfocused) returns from an open thread to the Coordinator; `⇧⌘D` opens Review; `⇧⌘H` opens Checkpoints; `⌘]` and `⌥⌘]` (or `⌥⌘↓`/`⌥⌘↑` outside text fields) cycle through threads waiting on you or ready to review.
- **See the real title before you hit Send:** typing a thread id like `@t-0088 ` in either composer immediately turns it into a title chip so you see which thread you named before sending, while still wiring `@t-0088` under the hood. Typing `@` ranks active threads ahead of resolved ones.

### Coordinator responsiveness, landing truth, and plain-English recovery (#166)
- **Your messages go ahead of background reports:** pressing Enter while the coordinator is processing a background report or schedule turn preempts and re-queues that background turn so your message starts right away. Held messages keep their original send timestamp.
- **Bounded coordinator prompts:** `<memory_index>` (head kept so priority decisions and prompt cache stay intact, pointing to `memory/MEMORY.md`), `<threads>`, and `<library>` now stay bounded in long projects so coordinator turn prompts do not grow without limit, while `<plan>` stays intact so `update_plan` never loses Done items or Decisions.
- **Truthful merged vs. marked-done state:** closing a thread by hand keeps `git.landed = false` unless its branch or PR actually merged; local merges, GitHub PR merges, and external merges detected on review record `git.landed = true` and a truthful reason.
- **No silent code-to-research demotion:** `create_thread` with explicit `kind: "code"` and no repository defaults to the single project repository, falls back to research when a project has no repositories, and refuses cleanly when multiple repositories make the target ambiguous.
- **Interrupted messages stay recoverable:** when Loom quits mid-coordinator turn, the recovery note preserves the interrupted user message text (`status = "interrupted_user"`, `asked`) without automatically re-sending it.
- **Plain-English coordinator errors:** system lines no longer show raw internal event names (`thread_reports`, `thread_digest`), raw socket addresses, provider JSON dumps, or raw schema field errors (`missing field content`).

### Fixes (#177)

- **A message sent just as a turn ends:** if the turn had already finished when your message reached the agent, the message now runs as a turn of its own and loses its "steering" label. Before, it kept the label, and the next message steered into a turn could get the wrong label.

### Removed (#188)
- **Loom Dev rebuild card:** in a Loom Dev bundle, Rebuild & Relaunch shows a toast with the elapsed time ("Building Loom Dev… 12s") instead of a progress card. A failed build shows "Build failed" and the error excerpt in the toast, and the Dismiss and Rebuild buttons of the card are gone (press ⇧⌘R again). Building and staging are one step: `scripts/dev.sh --build-only` is gone, and `scripts/dev.sh --stage` builds first. The installed Loom is unchanged.
- **No move to pi on first launch.** Loom no longer remaps saved claude choices or claude tool names in grants, no longer adds the "Loom now runs everything on pi" notice, and no longer writes `logs/pi-migration.log`. Do this by hand in Settings if a home still holds claude choices.
- **Threads that ran on claude are read-only like a read-only import.** They keep their transcript, diff, and checkpoints, and a banner says why. **Continue as new thread** replaces **Continue on pi**: it starts a fresh pi thread briefed with a handoff packet. Parked claude threads no longer offer Continue on pi.
- **The coordinator's `suggest_handoff` action is gone.** It already declined for every pi thread.
- **A pi model list that has not loaded yet shows no models**, not the opus, sonnet, haiku, fable placeholders.
- **Old data formats are no longer read.** A project-wide `todos.json` is not turned into merge checks, a turn that began before the outbox moved to the temp folder does not file its deliverables, `TaskCreate` and `TaskUpdate` calls no longer change a thread's steps (only `TodoWrite` does), a `pending_reports.json` saved as a list of strings is dropped, and `scripts/env.sh` no longer strips an old private `toolchain/cargo/bin` from `PATH`.
- **Import session is gone.** The Overview has no Import session button or dialog, and Loom no longer reads pi's session store. Threads you already imported load as before: they resume their own session in place, and a read-only one keeps its banner and Continue as new thread. `loomctl smoke r21` and the import scenes are gone.
- **GenUI cards are gone.** The progress, checklist and table cards an agent could attach to a reply or report no longer exist; OpenUI blocks replace them and are unchanged. A card stored by an earlier build shows its plain-text fallback under the message that carried it, and the stored row is not rewritten. An agent that still sends a `ui` list has it ignored.
- **`loomctl oneshot` and `loomctl session` are gone.** They were developer drivers for one engine turn and one stdin-driven session. `loomctl doctor`, `status`, `inspect`, `pre-tool`, `smoke` and `background` are unchanged.
- **Unused headless scenes and `--scene-batch --out`:** 39 fixture scenes that no test, script or doc named are gone, and the terminal scene pair `terminal-open-dark` and `terminal-open-light` is one scene, `terminal-open`, that follows the theme. `loom --scene-batch` now takes only `--manifest` (and `--report`); the `--out`, `--size`, `--scale`, `--themes`, `--snap` and scene-name flags are gone. This affects developers only.
- **Dead code is gone.** Unused functions, fields and parameters in core, engine, app, terminal and the tools are deleted, along with the non-macOS code paths and the fake agent's `FAKEAGENT_STATE` and `FAKEAGENT_NODE` settings and its `retry_after` rate-limit key. Nothing you use changes. A `config.json` that still has `claude_bin` loads.

## 0.6.0 (2026-12-08)

The Coordinator board release. Each turn ends in one outcome line, and the board shows what is in progress and what is ready to land, in land order. Also new: a terminal under the page (⌘J), an activity rail with tool calls as sentences, follow-up threads suggested straight from reports, and build folders that clean themselves up. Built from `main` after #156.

### The Coordinator and its board

#### One outcome line per turn, and what is in progress (#145)
- **One line per turn:** when a thread's turn ends, the conversation gets one line, such as "Ready for review · Fix flaky checkout total test · +2 commits · 14m", "Done · Map the loom repo · wrote repo-map.md", "Waiting on you · … · asks: …", "Failed · … · <the error>", "Stopped · …" or "Parked on limit · … · resumes 3:40 PM". Lines that arrive together sit together. They do not mark the Coordinator unread, and the coordinator does not read them, so they never push your messages out of its context.
- **In progress under the last message:** one row per thread with a turn in flight: its title, its task-list step ("Wiring the button · 1 of 4") or Queued, a question or permission it waits on, No progress, or a park, and the minutes in that step. Rows hold their order and change only on a new step, not on each tool call. When the turn ends, the row becomes its outcome line. In a short window the board folds to one line; press it to open.
- **No repeats in the queue:** on the Coordinator screen, the queue's In progress section is one line ("3 in progress · in the conversation"). Open a thread to see it in full.

#### Ready to land on the board (#147)
- **One row per thread with work to land:** its title, one line of facts ("PR #131 · Approved · +2 commits · merge checks 2 of 2") and Review. Facts that hold the land come first, in amber: "merge checks 1 of 3", "uncommitted changes", "merge conflict", "Changes requested". Merge checks, CI and Local checks are always named; a repo with no CI shows no CI fact.
- **Fix it from the row:** press a row to open its details in place. Tick merge checks there (the tick shows at once, and goes back with the reason if it cannot be saved), or use Ask thread to fix, Ask thread to rebase or Send comments.
- **Nothing jumps:** while the pointer is on the board, rows do not arrive, leave or reorder. The row you open stays where you pressed it, and only one is open at a time.
- **Same facts in the queue:** the Ready for review card shows the facts line in place of the commit count.

#### A quieter Coordinator (#158)
- **Only turns that did something:** a turn that ends like the thread's last one, with no new commits, files, uncommitted changes, skipped tests or thread messages, writes no outcome line.
- **"told <title>", not quotes:** an outcome line ends with the threads its turn messaged. The words sent are in the tooltip.
- **Calmer history:** older coordinator replies show every pill neutral. Only the newest reply keeps its colours. Pill tints are 14%.
- **Shorter replies:** the coordinator names threads as @t-NNNN (shown as title links), puts no state pills on threads (the board shows state), writes "PR #151" as plain text, and answers a report in one or two sentences.
- **Board polish:** a Ready to land row's dot sits on its title line, both row kinds use 8 pt spacing, In progress words are Muted so the title leads, and the commit fact reads "2 commits" (the branch total; "+2" stays the per-turn delta on outcome lines).
- **Less repetition:** a queue row or card with no reason or step has no second line. A replaced suggestions card folds to one Faint line; press it to open. A dispatch card no longer shrinks when pressed.

#### Land order: threads that land after another (#164)
- **Held, not ready:** a thread whose branch starts from another thread's branch, or that is linked after it, sits indented under that thread in Ready to land with a chain icon and "After Login form" in amber. The prerequisite says "unblocks Search bar". The count counts only rows that Merge would land now ("Ready to land 1 +2 held"), and a dot is green only when nothing blocks it.
- **Merge waits, Open PR does not:** Review says "Land Login form first. Merge opens when it lands." with Open Login form and Remove link (Undo restores it). Merge refuses from every path: "Not merged: land Login form first." A held thread gets no queue card and does not mark the project Ready for review.
- **It clears itself:** when the prerequisite lands (locally or as a merged pull request), the link goes, both threads get a line ("Login form landed; Search bar can land now"), and a stacked branch merges into the prerequisite's base. The coordinator can say "after" when it starts or suggests a thread, and so can a thread's report.
- **Honest conflicts:** a pull request that GitHub reports as conflicting shows "conflicts on GitHub · PR #151" as a blocking fact. A thread whose merge hit conflicts keeps its row and its Ask thread to rebase.

#### Threads wait for answers they asked for (#156)
- **A thread can say it waits:** a report can mark a message to another thread with `"wait": true` ("Which column name did you pick?"). Only a delivered message counts.
- **In progress, not ready:** the waiting thread sits in In progress with a link icon: "Waiting on Search bar · 7m", or "Waiting on Search bar and 1 more". If that thread stopped or failed, the row says "Waiting on Search bar · it stopped" in amber and gets a queue card, because only you can move it on.
- **Merge waits for the answer:** Review says "Waiting on Search bar to answer. Merging now may miss the reply." with Open Search bar and Stop waiting. Merge refuses from every path: "Not merged: waiting on Search bar to answer." Open PR still works.
- **It clears itself:** the answer clears the wait. So does the other thread ending a turn without one (the row then warns "no reply from Search bar" until the next turn ends), or being deleted. Stop waiting clears it at once, with Undo in the toast.

#### Threads suggest follow-up threads (#144)
- **A Start card straight from the report:** when a thread's report names follow-up work, the Coordinator shows a Suggested threads card at once, with no coordinator turn between. It says "Suggested by <thread title>"; hover the name for the id.
- **You still start it:** nothing runs until you press Start or Start all. The coordinator's rules apply: each item needs a title and a prompt, an unknown repo becomes none, and a report offers at most 8. A suggestion can also set the base branch and effort.
- **No repeats:** the coordinator knows the card is shown, so it does not suggest the same work again. The thread's transcript notes what it suggested.

#### Suggested code threads start as code threads (#162)
- **The right place:** a code thread suggested by a report now starts in its own worktree and branch, with Review and Merge, not as a research thread with no repository. A suggestion with no repository, or one named by path or in another case, gets the project's repository when there is only one. Each thread's brief names the repositories it can suggest work in.
- **See where it runs:** each row of a Suggested threads card shows the repository's name, or Research.
- **Research stays research:** a suggestion marked `"kind":"research"` starts as research even if it names a repository. Coordinator suggestions with no repository stay research. With several repositories, Loom never guesses.

#### Briefs that say when the work is done (#153)
- **Goal first:** the coordinator writes each new thread's prompt as the goal and why, what you already decided (in your words), the files worth reading, and a closing "Done when:" line. It lists steps only when their order matters.
- **Done when becomes suggested merge checks:** the criteria show on the new thread as a suggested merge checks card, for coordinator-started threads and for suggestions you start. They become merge checks only when you accept them.

#### The coordinator and a thread share one page (#139)
- **Nothing jumps when you open a thread:** a thread uses the coordinator's page: the same column of at most 760 pt, the same 24 pt gutters, and the same composer in the same place. Before, on a wide window, thread lines ran about 290 characters and the composer moved up to 570 pt sideways.
- **The path is in the toolbar:** an open thread's title follows the project's name ("Checkout redesign › Fix flaky checkout total test"). The project's name is the way back and carries the dot when the coordinator writes. The Coordinator button and the queue's Back are gone.
- **A 40 pt strip for the header:** one row holds the state, Steps, Quiet and the branch, then the PR, Review and ⋯. A long branch is cut in the middle (full name on hover); a press copies it. Steps open in a popover, so the strip never grows. Notices (stalled, failed, parked, legacy, imported) sit under it, as the coordinator's banners do.
- **Model and effort in the composer:** the thread composer reads "Claude Opus 5.5 · high effort", like the coordinator's. If the thread switched models, the tooltip lists them. Stop sits beside Steer, and the thread's current activity sits just above the composer, in view while you scroll.
- **Wide logs and tables:** on a wide window, log cards and table cards widen to 1,040 pt on the same centre line. Prose and other cards stay at 760 pt.
- **Branch names end on a whole word:** new branch and folder names no longer stop mid-word ("…-implement-unified", not "…-implement-unified-coordinato"). Existing branches keep their names.
- **Checkpoints in a sheet:** the Conversation and Checkpoints tabs are gone. Choose Checkpoints in the ⋯ menu (it shows the count) to open the list and its Revert menus in a sheet. The sheet stays open after a revert, so its row is the undo. Copy thread id is in ⋯ too.

#### Threads go by their titles (#142)
- **Mentions read as titles:** an `@t-0025` in a reply, or in your own sent message, shows the thread's title in its live state colour and opens the thread. Hover for "Open · <title> · <state> · t-0025". A mention of an unknown thread stays as written.
- **The `@` list matches titles first:** ids match only as a fallback (`t-0025`, `0025`, `25`). Rows show the title and state, plus the id when the id matched.
- **A picked thread is a chip:** it shows the title in its state colour. The caret steps over it, Delete removes it whole, and Ctrl+S keeps it. It still sends as `@t-0025`, so agents read the same id.
- **No ids beside titles:** queue rows, thread cards, routing rows, plan steps, merge-check suggestions, "Started" on a suggestion, the Usage table and the library's "from …" line all use titles. The thread composer's pill reads "Thread". Hover a title (also in the toolbar path) for the id; Quick jump (⌘K) finds threads by id, and ⋯ › Copy thread id remains.
- **Plain text too:** queued messages, reasons, reports, plan steps and desktop notifications show the mentioned thread's title.

### Threads and the terminal

#### A terminal under the page (⌘J) (#149, #154)
- **Your shell, in the right folder:** ⌘J opens a terminal under the centre page. The Coordinator's shell runs in the project's repository; each thread gets its own shell in its worktree. It is your real shell, outside every thread sandbox, so `git commit -S`, `git fetch` and `gh` work.
- **⌘J there and back:** ⌘J opens and focuses the terminal, focuses it if it is open but you type elsewhere, and hides it when it has focus, returning the keyboard to where you were. View › Terminal, the toolbar's Terminal button and "Toggle terminal" in Quick jump do the same.
- **It keeps running:** hiding the terminal or switching threads never stops a shell, and each thread's scrollback is as you left it. A dot on the toolbar button means a hidden shell is still running a command.
- **Keys go where you expect:** Escape and Ctrl chords (Ctrl+C, Ctrl+R) go to the shell, so vi, less and fzf work. ⌘K, ⌘P, ⌘J, ⌘C (copy selection) and ⌘V (paste) stay with Loom.
- **The header says what runs:** the view's name, folder and branch, and "Running cargo" or "Exited 1 · Return restarts". Stop sends Ctrl+C and Clear empties the screen. ⋯ has Restart shell, End session (it asks only while a command runs), Copy all output and Open in Rex or Terminal; × hides the pane.
- **Select and resize:** drag to select; double-click selects a word, triple-click a line. Right-click has Copy, Paste, Select all and Clear; ⌘-click opens a link or file. Drag the divider to resize, or below 80 pt to close. The height is remembered, and in a small window the terminal shrinks before the composer does.

#### An activity rail through each turn (#163, #165)
- **One rail, one dot per entry:** a thin line runs down the left of the transcript with a dot for each tool run, reply, report and card. A failed run's dot is red, beside its worded tag; a card waiting on you is amber.
- **See where the work is:** while the thread works, its newest entry has an indigo dot with a soft pulse, and a light sweep passes over it once. Nothing else moves.
- **Phase labels:** muted labels mark where the work moves on. With a task list, each group is named after the step running when it began ("Reading the rail code"), and a new step starts a new group. Without one, the label is Exploring, Editing or Testing, from the tools used.
- **New entries arrive, old ones stay still:** a new entry blurs in as its line draws down and its dot pops in. With Reduce Motion on, entries just appear.

#### Tool calls read as sentences (#157)
- **Verb, object, result:** each tool call reads as one sentence: "Edited `view/thread.rs` +12 −3", "Ran `cargo test` 4 of 12 failed", "Read 3 files". The file or command sits on a chip, followed by line counts or test results.
- **Folded runs lead with the work:** a run of calls still folds into one row, now led by what changed and ran ("Edited `src/dither.rs` +6 −2 · Ran cargo · Read 1 file"). Test results sit at the right, where a long line never covers them. A run of one call is that call's sentence; press it to see a command's output.
- **Failures in words:** "1 call failed", "failed (exit 2)", "timed out", "4 of 12 failed", on a tinted pill. Colour is never the only sign.
- **Where the numbers come from:** changed lines are counted when an edit or write starts (for older transcripts, from stored arguments where present). Test counts come from cargo, pytest, jest and vitest summary lines.

#### Quieter log cards and permission receipts (#159)
- **Log cards fit their lines:** output stays in the 760 pt column and widens to the 1,040 pt lane only when a line is too long.
- **A failed command says so:** "Command exited with code 1" is no longer an `info` row; the header reads "Bash · failed · exit 1" in the Failed ink. Plain lines no longer claim the `info` level.
- **The command leads:** it sits on the header after "Output", cut in the middle with the full command on hover. The All/Info/Warn/Error filter shows only from 6 lines, and only with more than one level.
- **Answered permission cards fold:** to one line, such as "✓ Allowed once · find ~/Library/Caches/…"; press it for the full request. The reason a call outside the worktree asks is amber while the card waits and muted once answered, never red. A call Loom always asks about says "Loom asks every time for this. It can't be saved as a rule."

#### Threads see their time, stall and budget limits (#152)
- **Live facts on every message:** each message to a thread starts with a `<loom_status/>` line: the local time, the minutes before Loom calls the thread stalled, the session budget used of its limit (pi, when Loom Settings sets one), and when a usage limit resets (when the provider says). Unknown facts are left out.
- **No premature hand-offs:** the brief names the stall limit and the optional `loom-wait` fence in one sentence, and tells threads not to stop and write hand-off notes because the budget looks low.
- **A warning before the budget stop:** a pi thread gets one message at 80% of its session budget, before Loom blocks its tool calls at 100%.

#### Shorter prompts, fewer task-list calls (#151)
- **One way to draw a card:** threads and the coordinator draw cards only with `openui` blocks. The JSON "ui" card instructions are gone from the report contract, the coordinator prompt and its reply schema. Cards in older replies still show.
- **One call per step change:** pi threads keep their task list with one `TodoWrite` tool that sends the whole list, in place of `TaskCreate` and `TaskUpdate`. Moving to the next step is one call, not two. Older task lists still show.

#### Shell commands in their own blocks (#150)
- **One command, one block:** agents put a command for you to run in its own ` ```sh ` block, one task per block, and name the folder when it is not the project repo or the thread's worktree. This prepares a Run button for commands in the bottom terminal (⌘J), which is not built yet.

### Merge and review

#### Merge never merges a pull request twice (#143)
- **No local merge after a GitHub merge:** with Pull requests on, Merge first asks GitHub about the thread's branch. If its pull request is already merged, Loom makes no merge commit. It marks the thread merged and fast-forwards local main when the checkout is clean and on main; otherwise the thread says why not. Before, Merge made an unsigned "Merge … (Loom)" commit, and local main split from origin/main.
- **Mark merged:** when the pull request is merged on GitHub, Review's button reads "Mark merged". The main checkout's state does not block it; uncommitted changes in the thread do. Copy merge command is off, because a local merge would merge twice.
- **Pull requests Loom did not open:** Merge finds a pull request that you or the thread opened. An open one is recorded, not merged locally, so the next press is Merge PR #N. If GitHub cannot be reached, or the merged pull request lacks the branch's newest commits, nothing merges and the thread says why.
- **One merge at a time:** a second press while a merge runs does nothing.

#### Skipped tests on Review and policy script controls (#133)
- **Skipped tests on Review:** when a thread skips existing tests or marks them expected to fail, Review lists them (`file: line`) in an "N existing tests skipped" card above the diff. It informs only; Merge stays available.
- **Policy script controls:** Project Settings › Workflow has a Policy script field for the `pre_tool` script: type a path or press Choose; Clear turns it off. A path that is not absolute or not executable is refused. `loomctl pre-tool <project> [get | set <path> | clear] [--json]` does the same while Loom is closed.

### Projects, settings and agents

#### Pin, sort and filter projects (#140)
- **Pin to the top:** hover a project row for a Pin button, or pin from its right-click menu (Shift+F10) or ⌘K. Pinned projects sit under "Pinned" and stay pinned across relaunches.
- **Sort:** by Name (the new default), Recent activity, Needs you first, or Date created (the old order). Pinned projects follow the same sort, and the choice is saved. Sorts that depend on activity reorder only after the pointer leaves the sidebar, so nothing moves under a click.
- **Filter:** from 8 projects, a "Filter projects" field sits above the list (⌥⌘F shows it for shorter lists). It matches names and status words ("waiting", "ready", "paused"). Return opens the top match; Escape clears.
- **Right status from launch:** a project not yet opened since launch shows its live status at once, not "No threads yet".

#### Settings: app-wide layers, running count, worktree folder, usage, appearance (#132)
- **Instructions for every project:** Loom Settings › Workflow has one instructions field for all projects. The coordinator and every new thread read it before the project's own. Project Settings › General says "Also applies", with a link, when it is set.
- **Environment for every project:** Loom Settings › Workflow has one KEY=VALUE list for all projects' coordinators, threads and setup commands. A project's own variable of the same name wins. Project Settings › Environment lists inherited variables read-only and marks overrides.
- **Running count:** under "Threads running at once", Loom Settings › Workflow shows "App-wide ceiling: 8 · N running now across M projects".
- **Per-project worktree folder:** Project Settings › Environment › Worktree location shows the inherited folder or the project's own (Choose Folder…), with Reset to default. It applies to threads started afterwards.
- **Usage across projects:** a new Loom Settings › Usage tab lists each active project's tokens and cost, and the total.
- **Appearance:** Loom Settings › General sets Light, Dark or System (the default). It applies at once.

#### Choose which models the pickers show (#146)
- **A shorter model list:** Loom Settings › Agents › Models has a switch for each model pi lists, grouped by backend. A model you turn off leaves the thread's ⋯ menu, "Switch model" and the model pickers in both settings pages. Show all models, and Show all or Hide all per backend, change many at once.
- **Nothing breaks:** every model shows until you hide it, including models pi adds later. A thread or default on a hidden model keeps it, and its picker still shows it. The last visible model cannot be hidden.
- **One step from the menu:** the ⋯ menu's model list ends with Manage models…, which opens Loom Settings at Models. Each model takes one line; the group label says what a choice does.

#### See what pi loads: Add-ons (#134)
- **A new Add-ons tab** in Loom Settings and Project Settings lists the MCP servers, packages, extensions and skills pi loads for threads, and where each comes from. Loom Settings shows your pi folder; Project Settings shows what the project's repositories add in their `.pi` folders.
- **Light management:** Open and Show in Finder for each item and config file, Refresh to reread, and switches for MCP servers, packages and extension files. A switch edits only its own entry in `mcp.json` or `settings.json`, keeps the rest as is, and refuses a file that is not valid JSON.
- **Package skills stay off:** a package entry with `"skills": []` (or a `-path` filter) no longer adds those skills to the slash picker.

#### Reads under Homebrew and other package folders can be allowed (#161)
- **Allow once or always:** a thread's read-only look under `/opt/homebrew`, `/usr/local` or `/opt/local` (such as `ls /opt/homebrew/lib/node_modules`) now asks with a card you can save as a rule. Before, Loom asked every time, as for every system path.
- **Never wider than the package folder:** a saved rule covers that folder and below, never `/opt` or `/usr`. Writes still ask every time, and so do reads of the package folders' `etc` and `var`.

#### HTTP error codes read only from status text (#137)
- **Fewer false "rate limit" and "overloaded" lines:** the Needs you card, the stall card and the automatic retry read an HTTP status only in a status shape: `HTTP 429`, `status code 503`, `529 {…}`, `Mistral (429):`, `503 Service Unavailable`. Line numbers, ports, byte counts, request ids and UUIDs no longer count.
- **Paths are not errors:** a file or folder with an error-like name (`src/rate_limit.rs`, a worktree with "timeout" in its name) no longer triggers a retry.
- **Errors with no body:** pi's `529 status code (no body)`, and the same shape for 429, 500 to 504 and 408, now get the one automatic retry.

### Chat

#### Cite replaces "Note on this" (#135)
- **Select, then Cite:** selecting words in a reply shows only a small floating **Cite** chip. The "Note on this" card, its five quick actions and the Annotate button under each reply are gone.
- **Copy works again:** a selection no longer moves focus into a note field, so ⌘C and right-click Copy work with the chip on screen. Escape, or clearing the selection, hides the chip.
- **Optional comment:** Cite opens a compact field under the message. Add a comment or leave it empty, then press Add citation (or Return). The quote waits as a numbered chip above the composer and goes before your message on send ("Cited from your earlier message: …"). Pills in a quote read as plain words (`Ready`, not `[[Ready]]`).

#### The Cite chip sits on your selection (#136)
- **Right above the selection:** the chip sits centred above the selection's first line. Before, it sat below the selection's end and drifted 12 pt further for each turn above it. With no room above, it goes below; it follows scrolling and hides when the selection is out of view.
- **Easy to see:** a filled button with a quote mark (“ Cite), pale indigo in dark mode and deep indigo in light mode, with a 24 pt target. Selecting still moves no focus, so ⌘C copies as before.
- **No blank band at the end:** a conversation scrolled to its end no longer leaves empty space under the last message (12 pt per turn, up to about 170 pt).

#### Copy button on code blocks (#131)
- **One press copies a block:** fenced code and diff blocks in replies show a Copy button at top right on hover. It copies the block exactly. `openui` views and blocks still streaming have none.

### Builds and Loom Dev

#### Build folders of done threads clean themselves up (#141)
- **Gone after a day:** one day after a thread is merged or marked done, Loom removes its build output (`target`, `node_modules`, `.build`, `.next`, Gradle's `build` and `.gradle`, Zig's `zig-out` and `.zig-cache`). The worktree, branch and tracked files stay; a rebuild recreates the folder. A toast says what it freed ("Freed 41 GB: removed build output from 9 done threads."), and `run/builds.jsonl` keeps the details.
- **Safe for your work:** Loom removes a folder only inside a linked worktree it made, only when git ignores it and nothing in it is tracked, and never while a build holds Cargo's locks or a program runs from it.
- **New threads start warm:** Loom keeps the newest done Rust build of each repository. A new worktree's `target` starts as an APFS clone of it when both use the same Rust compiler, so it uses no extra disk until files change and the first build compiles only what changed. The thread says so ("Reused the build of t-0057 …").
- **Your choice:** Loom Settings › Workflow › Build folders sets cleanup to After 1 day, After 7 days or Never, and can turn off Reuse recent builds.

#### One Rust toolchain for every build (#141)
- **No two compilers in one build folder:** `scripts/env.sh` always uses the `cargo` on your `PATH`. It no longer enables or installs a private rustup toolchain (from `target/toolchain` or an inherited `LOOM_BUILD_ROOT`), and drops one from an inherited `PATH`. Builds go to `<checkout>/target` unless `LOOM_TARGET_DIR` or `.loom-target` says otherwise. `./bin/agent-cli state` shows the compiler (`rustc=`).

#### Loom Dev has its own icon (#138)
- **Tell the apps apart:** Loom Dev shows the Loom L on an orange tile with a DEV badge in the Dock, the app switcher and Finder. The orange shows even at 16 pt, and DEV is readable at Dock sizes. The installed Loom keeps its indigo icon.
- **Every dev build gets it:** `scripts/dev.sh` and Loom Dev › Rebuild & Relaunch put `assets/LoomDev.icns` into `Loom Dev.app`, and redraw it (`scripts/make_icon.py --dev`) when the script changes.

#### Rune updated to `aaaee0e8` (#160)
- **927 upstream commits:** Loom builds on Rune `aaaee0e8` (from `75cb4df2`). Most changes are opt-in APIs, platform fixes and performance work Loom does not use yet. No Rune API Loom uses changed.
- **More readable code colours:** syntax and secondary text meet a 4.5:1 contrast floor, so variable names in the Review diff are darker.
- **Menus fit their contents:** the ⋯ menu with a long model list opens 32 pt wider. The shortcut in the sidebar sort menu sits closer to its label.
- **Settings tabs unchanged:** rune-kit now scrolls `as_tabs().fit()` segmented controls by default, which hid the tab strip's border. Both settings pages turn scrolling off, so their tabs look as before.

## 0.5.1 (2026-12-04)

A bug-fix release: stray numbers in errors no longer cause automatic retries. Built from `main` after #129.

### Fewer false retries (#129)
- **Fewer false automatic retries:** a bare `429` or `529` in an error (an issue number, a line number, a process id) no longer counts as a rate limit or overload. Only status wording such as `HTTP 429`, `status code 529` or `API Error: 429` does.

## 0.5.0 (2026-12-04)

Indigo design language, permissions & composer polish, reliability hardening, and PDF/Office search. Built from `main` after #120–#126.

### Indigo accents on Rune's neutral planes & Mix 2 colour signals (#126)
- **Neutral planes, indigo accents:** Loom's dark and light planes are now Rune's default neutral greys (`rune::tok::theme`: graphite `#121314` page in dark, `#f0f1f4` page with white cards in light). Indigo is used only as accent marks, from a five-stop ladder (`#12133d` deep, `#3a3db8` core, `#4d51cf` bright, `#8b8ff0` soft, `#c9cbf2` pale): links, focus rings, the selection tint and Bayer mist, icon tiles, badges, the Send fill, and Contrast buttons (pale indigo in dark, deep indigo in light).
- **Closer to the approved layout:** the project's name sits at the toolbar's leading edge; the sidebar shows "Quick jump", a "Projects N" label, and 28 pt project marks; the queue anchors the Coordinator above "Needs you", right-aligns its counts, shows In progress and Done rows as lifted cards with the thread id in mono, and ends with three equal outlined buttons; the composers have more room, a "Prompts ⌘P" button and the model in mono.
- **Editorial typography:** Bundled SIL OFL 1.1 `Newsreader` (20 pt named places, 28 pt Fresh Home hero), `Figtree` (13–14 pt UI and prose), and `JetBrains Mono` with tabular numerals (`tnum`) for code, IDs, counts, and timestamps.
- **Softer geometry & Mix 2 colour signals:** Upgraded corners to `8 / 12 / 18 pt`, replaced harsh card cages and thin vertical/horizontal accent bars with tonal lifts, borderless tinted chips, static top-edge Bayer 4×4 halftone mist (`dither::top_mist`) on pane headers and active focus rows, and concentric `28×28` semantic icon tiles (`theme::state_tile`) on status cards.
- **Queue cards open from anywhere:** a press anywhere on a queue card opens its thread, so cards no longer carry an Open button; Review, answers, Allow and Resume keep their own actions.
- **Replies you can scan (after pi-emphasis):** agent replies draw `[[Word]]` pills with icons in seven groups (new: Unsafe, Partial, Skipped, Pending, At risk, Review, Shipped, Brainstorm, Investigate, Shared, Inferred and more), with details like `[[Passed 212/212]]`; bold lead labels (`**Finding:**`, `**Next:**`) and `##` headings take an icon; bold reads in the link colour and headings in amber; ✓, ✗ and → are coloured and tree lines dimmed; inline code is coloured by what it holds (paths violet, numbers amber, strings green). The coordinator prompt and the worker brief teach the style. The thread header's id, model and branch badges and the queue's "Needs you" and "In progress" labels take colour too.

### Permissions, composer, and Files tab (#120, #124, #125)
- **Deny with feedback and clearer permission cards (#120).** Thread permission cards now include an optional note field so you can tell the thread what to do instead when denying a request (pressing Enter denies with the note; pressing Deny with the field empty still denies in one click). Permission cards also lead with verb-specific headings (`Run command?`, `Write notes/spec.md?`, `Edit src/theme.rs?`, `Allow <tool>?`) and show compact line/diff summaries for file writes and edits.
- **Composer paste chips, draft stash, and fuzzy pickers (#124).** Pasting long text (>15 lines or >1,200 characters) into either composer now collapses into a removable chip (`Pasted · N lines`) that expands verbatim on send. Press `Ctrl+S` in a composer to stash an unfinished draft and restore it later (or click **Restore draft**). Command palette (`Cmd+K`) and `@` thread mentions now support subsequence fuzzy matching (e.g. `lset` → `Loom Settings`).
- **PDF and Office document excerpts and search in the Files tab (#125).** The Files tab and project Library now extract titles, excerpts, and searchable text from `.pdf`, `.docx`, `.pptx`, and spreadsheet files (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`) off the UI thread behind `HeadCache`.

### Reliability, safety, and CLI tooling (#119, #121, #122, #123)
- **Threads stopped by one outage try again apart (#119).** Each automatic retry that already waits adds 10 s to the next one, up to 120 s more. Threads parked on the same usage limit resume one at a time, at least 10 s apart. Before, they all started again in the same second and could hit the limit again together, which fails a thread on its second stop. Loom now also retries HTTP 408, 409, and 425 errors once.
- **Loom flags tests that a thread skipped (#123).** When a turn adds a skip or expected-failure marker (`#[ignore]`, `pytest.mark.skip`, `xfail`, `.skip(`, `@Disabled`, and similar) to a test that already existed, the thread shows a note that names each line. The coordinator gets the same note in the thread's report. Each line is reported once. New test files are not flagged.
- **A policy script before each tool call (opt-in, per project) (#122).** Set `pre_tool` in a project's `project.json` to an absolute path to an executable file. Each thread runs it before every gated tool call, before Loom's own permission check. A non-zero exit blocks the call, and the script's output goes to the model as the reason. A timeout (15 s) or a script that cannot start also blocks the call. Loom never takes a script from a repository. Settings has no control for it yet. See [docs/configuration.md](docs/configuration.md#policy-script-before-each-tool-call).
- **`loomctl inspect <project>` and prompt hygiene (#121).** `loomctl inspect <project>` prints a project's effective settings (showing project overrides vs. Loom defaults), grants, extra folders, watchers, schedules, and skills (`--json` for scripts, plus "Did you mean" on typos). Coordinator prompts keep dynamic clock/memory out of the cached prefix, and long threads carry the user's first request word for word in handoff packets and chat-revert reseeds.

### Documentation & cleanup (#114–#118)
- **Short landing README and dedicated reference pages (#116, #117).** Install, configuration, architecture, Loom Dev, and signing each have their own page under `docs/`; `STATUS.md` holds only current decisions and open gaps while pi protocol facts live in [docs/pi-protocol.md](docs/pi-protocol.md).
- **A troubleshooting page (#118).** [docs/troubleshooting.md](docs/troubleshooting.md) lists what Loom shows when pi is missing, a thread looks stuck, a merge or Open PR is refused, or notifications and schedules do not arrive, and what to do for each.
- **Claude CLI resolution cleanup & docs accuracy fixes (#114, #115).** Dropped remaining claude CLI resolution code and corrected doc facts found by the docs audit.

## 0.3.0 (2026-12-04)

Loom runs only pi. Built from `main` after #112.

### Loom runs only pi (#110)
- **Every coordinator and thread runs on `pi`.** The `claude` CLI is no longer used: there is no
  provider choice in Settings, and a new thread always starts on pi. New projects start with
  Gemini 4 Neon (low) for the conversation and Claude Opus 5.5 (medium) for threads.
- **Your settings move to pi on the first launch.** Saved claude choices become pi ones (a model
  you picked keeps its name), saved tool permissions take pi's tool names, and each project's
  conversation says what changed once. The changes are listed in `logs/pi-migration.log`.
- **Threads that ran on claude stay readable.** Their transcript, diff, checkpoints, Review, and
  Merge all work. They cannot be sent messages; **Continue on pi** carries one on in place, with a
  handoff packet built from its transcript.
- **Start fresh** (thread menu) replaces "Continue on the other provider": a new pi session in the
  same thread and worktree, briefed with a handoff packet, when the long context gets in the way.
- **How to install pi** is in the README (Install pi). The empty screen gives the install command when pi is
  missing (#112).
- **Gone with claude:** the 5-hour and 7-day plan meters (pi does not report them; tokens and cost
  stay), importing claude sessions, and skills from `~/.claude`. Messages you send while a thread
  works now show as steered into its turn.

### Live command output in a structured log card (#109)
- **Command output streams into a log card inside the thread.** Running shell commands (`Bash`, `bash`, `shell`, `exec`, `run`) open an inline Output card with a recessed well, severity filter tabs (`All`, `Info`, `Warn`, `Error` with counts), `Pause` / `Resume · N new` controls (and automatic pause when you scroll up), a 3 pt amber/red rule on warning and error rows, and coloured values for strings, numbers/durations, and paths.
- **Pi streams partial command output live.** `tool_execution_update` events update the running command's log card in real time without rewriting the transcript on disk; finished command tools keep up to 16 KiB of tail output on line boundaries.
- **Completed commands stay quiet until you open them.** Passed commands stay folded behind their tool row (clicking opens or hides their Output card); running and failed commands open automatically until hidden.

### pi thread deliverables (#108)
- **pi threads can hand back deliverables again.** A thread's outbox is now a private folder in
  your temp folder.

### A pi thread switches models in place (#105)
- **Pick another model for a pi thread and it keeps going.** The thread's menu lists pi's models,
  grouped by backend. The switch happens in the same pi session, with the whole history: nothing is
  restarted or summarised. While a turn runs, the choice waits and the header says "Switches to …
  after this turn". A choice made before a failure or a stop is kept for the next start.
- **Effort shows only the levels the model has.** The thread menu and both Settings pages offer the
  exact thinking levels pi reports for each model (Gemini 4 Neon has `low` to `xhigh`; a model that
  does not think has only `off`, and says so). Changing the model keeps the nearest effort it has.
  If pi lowers the effort itself, the header says so.
- **The header lists the models a pi thread ran on**, for example "Ran on Claude Haiku 5.5, then
  Gemini 4 Neon".
- **Switch model on a parked pi thread.** A pi thread parked on its usage limit offers Switch model
  beside Resume now: another model carries on the interrupted turn, in the same session. Parked
  claude threads still offer Continue on pi.
- **A pi limit can say when it resets.** When the model's service sends a retry time, the parked
  thread shows it and, with Continue when limits reset on, resumes by itself.
- **The coordinator can suggest a model switch** for a pi thread as a card in the conversation:
  Switch to … or Dismiss. Nothing changes until you choose.

### Removed (#101)
- **Fan-out is gone.** You can no longer run several attempts at one prompt and compare them, and
  the coordinator no longer suggests it. Your threads and conversations from earlier fan-outs still
  open: each attempt is now an ordinary thread, and old fan-out cards are not shown. (#101)

### Fewer surprises around pausing and failed launches (#102)
- **Pausing and resuming a project while a thread's worktree is being set up no longer runs the
  setup command twice.** The resumed thread waits for the setup already under way.
- **A worker that exits before it reads its first message now shows why.** What it printed (for
  example a sign-in error) appears in the thread, not only "message
  delivery uncertain".

### Developer tooling (#107)
- **Real-pi checks for the Pi-only gate.** `scripts/smoke_real.sh` rows `r27`, `r28` and `r30` drive a real pi
  thread through the hub: the tool gate (r27), a question card (r28), and an outbox deliverable (r30). (#107)

## 0.2.0 (2026-12-04)

Built from `main` after #99.

### A pi coordinator answers like a claude one (#98)
- **The conversation streams live on pi.** A pi coordinator now answers through Loom's bundled
  `loom_respond` tool, so its reply appears word by word as it is written, the same as on claude.
  It used to arrive all at once.
- **A pi coordinator can search the project.** It gets `read`, `find`, `grep`, and `ls`, not only
  `read`.
- **Memory is tidied on pi.** When a pi coordinator's memory grows past its budget, Loom now tidies
  it once an hour, as it does on claude. Before, pi projects were never tidied. Memory > Undo
  restores the previous files.
- **Handoff summaries written on pi use the same schema** as on claude. A model that answers in a
  fenced block still works.

### pi threads ask before tools run (#97)
- **pi threads now follow the permission mode.** Loom's bundled pi extension stops each tool call
  until Loom decides. In `acceptEdits`, edits inside the worktree go ahead and commands ask; in
  `manual`, both ask. The permission card is the same one claude threads use, on the queue card or
  in the thread. A tool waiting on you never shows as running.
- **The scope guard covers pi.** Reads in the project library, memory, and attachments go ahead.
  Writes outside the worktree ask, and root, piped downloads, and writes outside your home folder
  always ask, even in `auto`.
- **The "pi · no tool prompts" pill is gone** from the thread header.
- **pi threads keep a step list.** The bundled extension gives pi `TaskCreate` and `TaskUpdate`,
  so a pi thread's steps show like a claude thread's.

### Loom defaults and project overrides (#95)
- **Loom Settings now holds live defaults for every project.** Agents (coordinator and thread
  models) and a new Workflow tab (permission mode, threads at once, ask before starting threads,
  continue when limits reset, pull requests, project memory) set what each project uses unless it
  overrides the setting. A change reaches every project that uses the default at once.
- **Project Settings says where each value comes from.** Each of these rows shows the value in
  use and either "Uses Loom default" (with Change default) or "Overridden" (with Reset to
  default). Changing a control makes the project's own value. Reset all to defaults puts every
  overridden setting back on the Loom defaults, after a confirmation.
- **Projects you already have keep their current behaviour:** their stored values load as
  overrides. New projects override nothing.
- **More in Loom Settings:** a default notification policy and "Hold results while I'm away"
  (General); claude and pi program paths, and gh status (Agents); the worktree
  location (Workflow); and a new Advanced tab with the timing settings behind Show advanced
  timing, the developer max budget per call, and the data folder with Show in Finder.

### Loom Settings, app-wide (#89, #94)
- **Loom Settings opens with Cmd+, from anywhere, even with no project.** It is also in the
  app menu (Loom > Settings…), in the sidebar footer, and in the Cmd+K palette. Its tabs are
  General, Agents, Prompts, and Usage & limits.
- **The project page is now Project Settings, on Cmd+;** (the toolbar gear, Project > Project
  Settings…, and the palette). Each page links to the other.
- **Moved to Loom Settings:** Send test notification and the notification permission, the
  command-line tools with Recheck, the global prompt library, and the "Run schedules while Loom
  is closed" switch (the Scheduled tab now says whether it is on and links to it).
- **New in Loom Settings:** a Keep the Mac awake switch, the plan limits (5 h and 7 d) of every
  signed-in CLI, and the coordinator and thread models that a new project starts with. Projects
  you already have keep their own choices.
- **Project Settings has focused tabs:** General (name, goal, icon, instructions), Agents
  (coordinator and threads), Workflow (permissions and grants, threads at once, the
  switches, pull requests, and notifications), Environment, Memory, Prompts, Usage, and Manage.
  Manage replaces Advanced and holds Pause, Restart coordinator, Archive, and Delete.
- **Restart Claude is now Restart coordinator,** on the Manage tab and on the stuck-coordinator
  banner, because the coordinator can run on pi.

### Loom Dev: Rebuild & Relaunch (#93)
- **Loom Dev can rebuild and relaunch itself.** Loom Dev › Rebuild & Relaunch (⇧⌘R) or the
  toolbar's circular-arrows button builds the checkout `scripts/dev.sh` came from while Loom Dev
  keeps running, shows progress and any compile error in a card, then stages the new app, quits,
  and opens it again. It asks first when worker threads are mid-turn. The installed Loom does not
  have it.

### Merge merges an open pull request on GitHub (#92)
- **Merge says "Merge PR #N" when the thread has an open pull request.** Pressing it runs
  `gh pr merge` instead of a local merge, then marks the PR and the thread merged. Without a PR,
  Merge still merges into your local base branch.
- **Your local base branch follows.** After the merge, Loom fetches the base from `origin` and
  fast-forwards it, but only when the checkout is clean and on that branch. It never forces; when
  it cannot fast-forward, the thread says why and leaves the branch as it was.
- **Merge waits for a draft or for unpushed commits.** A draft PR, or commits the PR does not
  have yet ("Press Push to PR first"), hold it with a plain sentence. Open merge checks and
  uncommitted changes hold it as before.

### Quieter project rows (#90)
- **"Waiting on you" and the amber dot now mean that work is blocked on you.** They show for a
  thread question, a permission, a blocked thread, a usage limit you must resume, or a message the
  coordinator could not route. Optional coordinator cards (suggested threads, instruction
  proposals, merge-check, handoff and fan-out suggestions) no longer turn a project amber.
- **Unseen suggestions show as a quiet line** ("2 suggestions", no dot) when nothing more urgent
  is happening. They count as read once the project's conversation is on screen, and Loom
  remembers this across restarts. The cards stay startable.
- **New suggestions replace older ones.** A suggestions card from an earlier exchange reads
  "Replaced by newer suggestions." and stops counting, but you can still start its items.
- **A blocked thread reads "blocked in <title>"**, not `answer "Blocked" in <title>`.
- **A message the coordinator could not route now shows on the project row** as
  "Waiting on you · route your message".

### Developer tooling (#96, #99)
- **`./bin/agent-cli gate --only REGEX` and `gate --failed`** run a subset of the gate, or only
  the checks that failed last time. `verify --run T2.4` gives a clear error. (#96)
- **Builds share one cache across worktrees** through `sccache`, and the old external-drive build
  default is gone. (#96)
- **The Pi-only plan** is in [docs/design/PLAN-pi-only.md](docs/design/PLAN-pi-only.md), with
  its settled decisions. (#99)

## 0.1.0 (2026-12-03): first release

The first release. It has everything below this line.

### WIP share docs (#91)
- **The README says Loom is an early work in progress**, and it has an "Install from the DMG"
  section: the checksum check, right-click > Open once (the image is not notarized), the
  first-launch prompts, and what you need (Apple silicon and a signed-in `claude` or `pi`).
- **Shared builds and their release notes are on
  [GitHub Releases](https://github.com/derektraini/loom/releases)**, starting with the 0.1.0
  work-in-progress share and its Known issues list.

### 12-hour clock times (Loom thread t-0036)
- **Clock times use 12-hour time.** Report headers, retry and planned-wait times, usage-limit
  resets, and Scheduled next and last runs now read `3:50 PM` instead of `15:50`. Midnight is
  `12:00 AM` and noon is `12:00 PM`. Elapsed times and countdowns are unchanged.

### Light-mode switch knob (#85)
- **Switches in light mode have a solid white knob.** The knob no longer shows a white-to-grey
  gradient and rim; it is plain white with a soft shadow, on and off. Dark mode is unchanged.

### Toasts keep long paths inside the card (#86)
- **A path or link in a toast wraps inside the card.** Text with no spaces used to run out past
  the right edge. It now breaks inside itself, and past four lines it ends with "…" and shows
  the whole text on hover.
- **"Schedules now run while Loom is closed" is easier to read.** The agent path shows the home
  folder as `~` and has no parentheses, which looked like a double slash (`(/Users` read as `//Users`).

### Harness fixes from the Opus 5.5 audit (#84)
- **Claude worker threads cannot run `git push`.** Every thread session gets a
  `Bash(git push:*)` deny rule, so the brief's "never push" holds in every permission mode. Loom
  still pushes branches itself when you open a PR. pi threads keep the brief's rule only.
- **The coordinator knows when older conversation is cut.** When the history window drops
  entries, its packet says how many are not shown.
- **Quiet thread notes no longer change the start of the coordinator's packet**, so the packet's
  stable part stays the same from turn to turn.

### Generated-UI action confirmation (#79)
- **Generated views (`openui`) can ask before acting.** A `Button` with `confirm:` opens a
  confirmation dialog with both the agent's sentence and Loom's own summary of what the press will
  do. Cancel and Escape send nothing; accepting re-checks live state before sending.

### Keyboard, VoiceOver, and focus behaviors (#78)
- **Full combobox keyboard and VoiceOver support** across the slash skill picker, `@` thread
  mention picker, command palette (`Cmd+K`), and prompt library (`Cmd+P`): `Home` and `End` jump to
  the first and last match, and VoiceOver announces the highlighted option while focus stays in the
  text field.
- **Radio-group keyboard navigation** on the project icon picker and the image viewer's markup
  color picker: arrow keys move between choices, and Tab treats each group as one stop.
- **Modal dialogs pause page shortcuts underneath them**, and Escape always dismisses only the
  front-most overlay or sheet.
- **Focus recovery in dynamic lists.** When a focused item in the Needs You queue, Overview
  threads, Settings permission grants, or Settings prompts disappears, focus moves to the next
  surviving item (or the group's fallback control) instead of dropping.

### Layout A: "Needs you" (#27)
- **The centre is the work surface.** It shows the coordinator conversation, or the open thread
  under a "Coordinator ›" path. One composer shows at a time, and the thread's composer says
  which thread it sends to ("To: <title>").
- **One queue, "Needs you", in the right rail.** Questions, permission requests, failures, and
  usage-limit parks come first, and you answer them on the card. Then come work ready for
  review, fan-outs, threads in progress, and the last three done. While the pointer is in the
  queue, new cards wait behind "N new", so nothing moves under it.
- **Narrow windows.** When the centre would be narrower than 460 pt, the queue floats from the
  "Needs you N" badge in the toolbar.
- **The Overview sheet** replaces the Overview pane. It is a dialog with four tabs: Threads,
  Plan, Files, and Scheduled. The queue footer opens it. Plan limits moved to Settings > Usage.

### The living plan (#62)
- **The coordinator keeps a plan, and the Overview has a Plan tab.** The plan is plain words in
  four parts (Goal, To do, Done, and Decisions), one line for each piece of work, with the
  thread that has it. The tab shows how much is done ("3 of 5 done") and when the plan last
  changed. It marks what changed since you last looked with "New" and "Done since you looked".
  A step that names a thread shows that thread's dot and id, and a press opens the thread. The
  queue footer shows the count: "Plan 3/5".
- **A finished thread says what it got done** in the queue's Done rows and in the Overview. The
  words come from the plan when the plan names the thread. If not, they come from the first
  sentence of its last report, without commit hashes or Markdown.

### See the step a thread is on (#66)
- **claude threads keep a task list, and Loom shows the current step.** The queue's row reads
  "Checking supported devices · 1m 12s", with "2 of 5" under the age, and the Overview's rows
  say the same. The thread's header has a Steps row that opens the whole list. After six steps,
  the list scrolls. The thread's live line starts with the step. A step left over from an
  earlier turn never shows as the current one.
- **Done, failed, and checked marks show again** in the coordinator's progress and checklist
  cards. The check and the cross were white on a filled shape, so they did not show. Now they
  are cut out of the shape, and a checked box still looks filled.

### Stalled threads and automatic retries (#69, #65)
- **A Working thread that makes no progress for 20 minutes gets a card in Needs you**, with the
  questions and failures. API retries do not count as progress. The card says "No progress ·
  25m" in amber, then the cause in one sentence, such as "Claude cannot reach the API (error
  529) and tries again." It offers one fix, Stop turn or Restart agent. In the open thread, the
  same words show as a banner. The coordinator hears about each stall once. (#69)
- **Planned waits do not raise a stall.** Loom stays quiet until 5 minutes past the expected end
  of a shell wait (`sleep`, `timeout`, `gh run watch`, `tail -f`, or a counted loop), a running
  subagent, an untimed pi shell call, or a ```` ```loom-wait ```` fence. A `loom-wait` fence that
  runs over shows "Wait ran over", with Open thread. (#69)
- **A turn stopped by a temporary service error tries again once, after 60 s.** This covers a
  busy or overloaded service, a rate limit that is not a usage limit, a timeout, and a temporary
  server error. The thread header says why and when ("Claude was busy. Loom tries again at
  16:54."), with Resume now. The thread shows as Queued, not Stopped, and its queue row says
  "Retries at 16:54". A message or Stop cancels the retry. A second temporary stop in a row fails
  the thread and tells the coordinator. (#65)

### Project status in the sidebar (#64)
- **Each project row keeps its goal and adds one line with the most urgent thing that is true.**
  The order is "Waiting on you" with the ask ("allow Bash to run make test in <thread>"),
  "Failed", "No progress" in amber, "Ready for review", "N working", "Parked on limit" with the
  time to the reset, "N queued", and "Done". Stopped threads count as Done. A project with no
  threads shows only its goal. The rows keep a fixed grid, so the goals line up.

### Thread mentions and live thread links (#47, #63)
- **Type @ in either composer to mention a thread.** A list of the project's threads opens. Filter
  it by id or by a word in the title. The pick inserts `@t-0025`. (#47)
- **Thread links show the thread's state.** In prose, a link is drawn in its state's ink, with an
  underline. In your own messages, an 8 pt state dot shows beside the label. On hover, a link
  says "Open · <title> · <state>", and a press opens the thread. An id that names no thread stays
  plain text. (#63)

### Question cards for pi threads (#61)
- **pi threads can ask you a question in the middle of a turn**, as claude threads do. The card
  has option buttons and multi-select. You can also type your own answer in the composer, or
  press Skip. The pi thread header says "pi · no tool prompts". pi runs tools without asking,
  but it can still ask you a question.

### Quieter check-ins (#67, #50)
- **The coordinator gets fewer reports, and each one is still true.** Before a batch goes out,
  Loom drops events that are no longer true, such as a question you already answered. The same
  failure in several threads becomes one line, and a repeat of it stays quiet for 30 minutes. A
  turn that you drove in the thread itself does not wake the coordinator. (#67)
- **Quiet reports**, in a thread's Thread actions menu, makes the coordinator read that thread's
  reports on its next turn, not at once. Failures still wake it. A "Quiet" badge shows in the
  thread header while it is on. (#67)
- **Replies to reports read as separate updates.** A coordinator reply that you did not ask for
  gets a quiet header with its time: "Thread report", "While you were away", "Scheduled", or
  "Watcher". An answered question card leaves one muted line ("Answered", the thread, and the
  pick) that opens the thread. Warning pills on older replies turn neutral, so only the newest
  reply stands out. (#50)

### See when the coordinator wrote (#74)
- **While you are in a thread, its "Coordinator" button shows an unread dot** when the
  coordinator writes something new. It is the same dot as an unread project in the sidebar. The
  queue's Coordinator row shows it too and says "New". The dot clears when you see the
  conversation.

### The Files tab (#71)
- **The Overview's Context tab is now Files.** It shows the library and what the threads made.
  Each thread has its own section with its state and an Open button. A research thread lists
  its documents, and a code thread lists its changed, new, and deleted files.
- **Documents show their title** ("Checkout incidents, Q3", not `incidents-q3.md`), and their
  first lines show on hover. Search finds files by name, title, or folder, and by the words
  inside them, with the matching line under the file. Long lists fold at five.
- **Every file row has the same shape.** A drawn page with the extension on it (a picture shows
  itself), the title or name, then one line: how the file changed or its size, then its folder
  or the thread that kept it. Press a row to open the file. Reveal in Finder, and Remove for
  library files, show when the pointer is on the row.
- **The New project dialog says "Repositories and files"** and points to the Files tab.

### A first screen for a new project (#68)
- **A new project's conversation says how Loom works**, in three steps. Once threads run, it
  says where they stand ("6 threads · 1 waiting on you · 2 in progress").
- **Ways to start.** A few suggestions show under it, chosen from what the project has, such as
  its goal and its repository. A press puts the words in the message box. Nothing goes out
  until you press Send.
- **A project made without a goal takes your first message as its goal**, and the message box
  says so.

### Merge checks replace todos (#48, #52)
- **Merge checks on the Review page.** Each thread has its own list of checks, above the diff.
  Merge waits until every check is done ("Merge waits for 2 checks: …"). The attempts of a
  fan-out share one list, so "Pick as winner" waits for it too. (#48)
- **Open PR waits as well**, with an "Open PR anyway" button. (#48)
- **"Add as merge check"** on a diff comment adds a check that links to the comment. The comment
  stays on its thread. Before, "Make todo" moved the comment. (#48)
- **No more Todos list and no "blocks merge" toggle.** Every check holds the merge. An old
  project todo made from a comment moves to that comment's thread once. Loom drops a todo with
  no thread. (#48)
- **The coordinator sees each thread's open checks** and suggests checks for one thread at a
  time ("Suggested merge checks for t-0003"). (#48)
- **A thread sees its own merge checks** in its brief, and again before a follow-up turn when
  they changed. (#52)
- **A worker's own task list reads "Updated its task list"** in tool summaries. (#48)

### Dialogs (#60, #59)
- **Dialog and toast close buttons have tooltips** ("Close" and "Dismiss"), as every other
  icon-only button does. (#60)
- **Dialogs look like the Overview sheet**: a Paper Pane panel with a strong edge in light
  theme, so they stand apart from the page. (#60)
- **Dialogs read as one form.** The title sits right over the first field. Chosen repositories
  and files are full-width rows with a visible fill, paths in Mono, and a 24 pt remove button.
  Import session has no filled buttons. Its cautions ("Different folder", "Its folder no longer
  exists") are muted, with a warning icon, not amber. (#60)
- **Loom asks before it deletes a saved prompt or a merge check.** A dialog asks first in the
  prompt picker, in Settings > Prompts, and for a merge check. (#59)

### Notifications (#51, #53)
- **Settings > General says whether macOS lets Loom notify you**: allowed, quiet (Notification
  Center only), not asked yet, off, or not possible in this build. Loom reads this without
  asking, and reads it again every 5 seconds while the pane is open. When notifications are off
  or quiet, **Open System Settings** goes to the Notifications pane. (#51)
- **A schedule that ran while Loom was closed notifies as Loom**, not Script Editor. A click
  opens Loom on the project. If notifications from Loom are off, the run posts nothing and
  writes why in `logs/background.log`. A build run from outside `Loom.app` still uses
  `osascript`. (#53)

### Checkpoints and archives (#56, #55)
- **Old checkpoints give back their space.** When a thread has been Done for 30 days, it keeps
  only its newest file snapshot. Its older checkpoints stay in the list for chat reverts, but
  they no longer hold files. (#56)
- **Archiving a fan-out attempt keeps its small gitignored files**, such as a `.env` or local
  settings, and **Reopen** puts them back. Big ones, such as build output, are not kept, and the
  archive note names them. (#56)
- **Each thread keeps its raw CLI output** in `projects/<slug>/threads/<tid>/raw.jsonl` under `LOOM_HOME`. The file rotates to
  `raw.jsonl.1` at 2 MiB, so a thread keeps at most 4 MiB. The hourly cleanup deletes it when the
  thread is archived, or 30 days after the thread is Done. (#55)

### Smaller changes
- **Settings > Environment has a setup command in each repository's card.** Before, you could
  set only the first repository's command. A repository without a worktree runs no setup, so
  its card has no field. (#57)
- **Long conversations stay fast.** The conversation and the thread transcript lay out only the
  rows near the view. A frame with 3,000 entries takes about a quarter of the time it did. (#58)
- **An imported session keeps its model.** Loom reads the model from the session's record and
  resumes on it. If the record names no model, Loom uses the project's default thread model.
  (#54)
- **The coordinator reads the facts of a thread first.** `read_thread` starts with the thread's
  state, what it waits on you for, its branch, and its open merge checks. Then come the files it
  changed (or a research thread's newest files), its last reports, and its recent work. Before,
  a long thread's state and first report could fall off the start. (#70)
- **A decision card no longer goes missing when a model fences its report loosely.** A real
  model sometimes writes its report under a `loom-report` line, in a `json` fence. Loom showed
  the raw JSON and no card. Now it reads that form, shows the decision card, and the thread
  waits on you. (#72)
- **`scripts/dist.sh` packages Loom as a signed disk image** (`Loom-<version>.dmg` with a link to
  Applications, and its SHA-256). With a Developer ID certificate and a notarytool profile, it
  also notarizes, staples, and checks the image. Without them, it says what is missing. (#73)

### Features
- **OpenUI generative UI** cards in the conversation. (#25)
- **Images.** Paste or drop images into a composer. Sent images open in a viewer with markup
  tools. (#20)
- **More workers.** Each project sets its own worker cap (1 to 8, default 2). (#21) A thread
  waiting on your answer keeps its worker slot. (#24)
- **Tier 2:** shell watchers, GenUI cards, the `Cmd+K` palette, `[[Word]]` status pills,
  inline write errors, and prose annotations. (#18)
- **Tier 1:** worktree recovery (`ensure_worktree`), a scope guard for paths outside the worktree, and
  destructive decision options. (#17)
- Clickable file paths in chat (#15), also when the path has spaces (#31). Consecutive tool
  calls collapse into one summary row (#14). "Push to PR" gives feedback immediately (#13).
- **Slash-skill picker** in the composer. (#2)
- **macOS 26 polish.** (#5, #30)
- **Loom Dev** runs beside the installed Loom with its own data folder (`scripts/dev.sh`). (#8)

### Look and feel
- The Overview sheet highlights the row of the open thread. (#39)
- The Coordinator view and a thread view look different at a glance. A thread has a one-row
  header with its state pill, id, model, and branch. (#36, #37)
- Three-plane panes and semantic colour anchors. (#35)
- Geist Sans and Geist Mono replace the earlier type choices. (#22, #26, #28, #32)
- pi model names show cleanly in the pickers. (#33, #16)

### Fixes
- **Stop ends a hung worker.** Before, Stop (the button or the coordinator's `stop_thread`) only
  asked the worker to abort. A pi worker hung in a tool call never answered, so the thread
  stayed in Working. Now, if the turn has not ended 5 s after Stop, Loom kills the worker's
  process group and the thread moves to Stopped. A second Stop kills it at once. (#49)
- pi threads' tool calls read like claude's in the transcript: `Ran git, rg · Read 1 file`. Each
  call shows its command or path, not raw JSON, also in older transcripts. The folded tool-run
  row stays one clipped line, however long the details are. (#46)
- pi threads' activity line names the work too: "reading src/main.rs", "running cargo test",
  "listing crates/loom-core", not "using read". (#77)
- The dither animation no longer draws over the composer footer. (#12)
- Settings dropdowns open again. (#7)
- Streamed replies are smooth. (#9)
- The global bottom activity strip is replaced by surfaces in context: a coordinator line above
  the composer, a "Waiting on you" banner, live thread subtitles, and the composer underweave.
  (#10) The sidebar CLI footer and the Overview plan-limits strip are removed. (#19)

### Developer tooling
- **Fast gate.** `./bin/agent-cli gate` runs the static checks, a single-pass test run, and the
  headless scene trees (`loom --scene-batch`) in one command. It also has a deterministic
  motion work budget and a design-drift check (`DESIGN.md` against `theme.rs`). (#38)
- **`./bin/agent-cli`.** One entry point for repo state, builds, tests, checks, scenes, the dev
  app, and PRs. Also the `verify-hub-protocol` TLA+ skill for the hub protocol. (#29)
- **Rune pin** bumped to `75cb4df2`, with a workflow to take in upstream Rune changes
  (`docs/rune-ingestion.md`). (#23)

## 2026-12-01: after phase 4 (#1 to #8)

Built from a gap analysis against Claude Projects.

- **Safer default.** New projects run threads in `acceptEdits`. `auto` is a per-project opt-in.
  Projects already saved keep their mode.
- **Question cards.** A claude thread's mid-turn `AskUserQuestion` shows as a card. Answer with
  an option, Skip, or by typing in the composer, and the turn continues.
- **Decision cards.** A thread that ends its turn on a choice offers 2 to 4 options. Each option
  has a one-line consequence, and one option is recommended.
- **Nine states:** Waiting on you, Failed, Ready for review, Parked on limit, Working, Queued,
  Merging, Stopped, Done. Failed and Stopped keep the session, so Resume continues it.
- **Threads message each other** through `messages` in their end-of-turn report. A chain stops
  after 6 hops until you or the coordinator speak.
- **Catch-up while away.** After 30 minutes with no input, thread results are held and arrive as
  one catch-up message when you are back.
- **Open PR** (opt-in): Review gains a button that pushes the branch and runs `gh pr create`.
- **Schedules while closed** (opt-in): a launchd agent runs due schedules while Loom is quit.

## Phase 4: polish (milestones R1 to R6)

The fixes from the design critique.

- **One place for each thing.** A thread's permission request is answered in the thread. The
  conversation shows a line that takes you there.
- **The send button says what Enter does:** Send, Queue, or Steer. Every icon has a tooltip.
- **Text is cut on purpose.** Branches and paths keep their head and tail. Previews end with an
  ellipsis and show the rest on hover.
- **Settings saves as you go.** Escape restores a field.
- **Compare tells the truth.** "Pick as winner" is disabled, with the reason, when the merge
  would refuse.

## Phase 3: tier 2 (milestones Q1 to Q5)

- **Provider handoff.** A thread can continue on the other provider in place, with the same
  thread, worktree, and checkpoints. The new session gets a handoff packet.
- **Fan-out.** Start 2 to 4 attempts at one prompt, each in its own worktree, then pick the
  winner on a Compare page. The winner goes through the guarded merge.
- **Session import.** Continue your existing `claude` and `pi` CLI sessions from Loom.
- **Prompt library and todos.** Saved prompts (`Cmd+P`). A todo can block a merge.
- **Project icons** and a test notification button.

## Phase 2: tier 1 (milestones P1 to P5)

- **Usage limits.** A thread stopped by a usage limit is parked and resumes after the reset.
- **Three ways to send.** Enter steers (or sends), Cmd+Enter stops and sends, Option+Enter
  queues.
- **Checkpoints.** Every turn ends with a checkpoint of the worktree and conversation. Revert
  files, chat, or both.
- **Diff comments** on the Review page.
- An activity strip along the bottom of the window (later replaced, see #10).

## Phase 1: the base app (milestones M0 to M10)

The coordinator, threads in worktrees, the hub, the guarded merge, memory, library, schedules,
the `claude` and `pi` adapters, `loomctl`, and `fakeagent`.
