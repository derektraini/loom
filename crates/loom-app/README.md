# loom-app

`loom-app` is the Loom desktop application (the `loom` binary): a native Rune UI over the hub in `loom-core`.

The UI thread never touches project files. A user action sends a `Command` message to the hub thread. The hub pushes `UiEvent` updates back through a queue and wakes Rune's frame loop. `docs/keys.md` lists the stable element keys of every view. Before you change UI layout, colours, or motion, read `DESIGN.md`.

## Modules

| Module | Responsibility |
|---|---|
| `lib.rs`, `main.rs` | `AppSpec`, window chrome, top-level keyboard shortcuts (`on_key`), the notification click handler, and the `--scene-batch` and `--loom-notify-check` entry points. |
| `state.rs` | `UiState`: a mirror of the hub state, plus visual state (panes, drafts, dialogs, the active screen, and saved indicators). |
| `bridge.rs` | The queue between the hub and the UI, and the `setup`, `poll`, `on_focus`, and `shutdown` hooks that windowed runs and headless tests share. |
| `cli_install.rs` | First-open Terminal setup helper and one-click `loomctl` PATH symlink installer with `readlink` conflict protection. |
| `view/` | The views. Their files are listed in the next table. |
| `theme.rs` | The light and dark palette (`Kit::from_palette`), motion tokens (`theme::motion`), custom icons, and shared control builders (`theme::icon_button`). |
| `devbuild.rs` | Loom Dev › Rebuild & Relaunch. Reads Info.plist (`dev.loom.app.dev`, `LOOM_DEV_REPO`), syncs the branch (`loom_core::devsync`), and runs `scripts/dev.sh --stage` off-thread. Shows progress or errors in a toast, spawns `--relaunch=<pid>`, and quits. |
| `dither.rs` | The ordered-dither (Bayer) halftone field for indeterminate activity and startup/welcome art. No text glyphs are used as visuals. |
| `trunc.rs` | The one truncation component (`middle`, `end`, `wrap`), `thread_title` (a thread's title, with its id in the tooltip), and the `display_path` formatter. |
| `urgency.rs` | Pure cross-project urgency selector. Shared by the Dock badge (`bridge.rs`, `strip.rs`), Right Rail `All · N` (`view/queue.rs`), `⌘]`/`⌥⌘]` (`jump_needs_you`), and `⌘K` (`view/palette.rs`). |
| `prose.rs` | Markdown rendering for agent prose. Draws inline code spans, status pills, lead-label icons, scan marks, thread title links, and inline annotations. |
| `emphasis.rs` | Agent prose styling (after pi-emphasis): pill group inks, typed inline-code inks, and scan-mark inks. Also defines the `rune::Icon` for each pill word and lead label. |
| `compose.rs` | The send mode rules (Enter, Cmd+Shift+Enter, Cmd+Enter, Option+Enter) and the state of the send control. |
| `listbox.rs` | Shared listbox navigation (`Down`, `Up`, `Home`, `End`, `Enter`, `Tab`, `Escape`), scroll windowing, inline trigger matching, and WAI-ARIA combobox wiring for the four filtered pickers. |
| `layers.rs` | One ordered overlay stack (`top_layer`, `has_blocking_modal`, `dismiss_top`) that pauses page shortcuts under blocking modals and dismisses only the front-most layer on Escape. |
| `macos_chrome.rs` | macOS titlebar traffic-light placement (`Horizontal` at `(16, 25)` for Expanded/Hidden/Settings and `Vertical` centered in the 56 pt slim sidebar rail) via a KVO-safe AppKit `-layout` hook. |
| `focus_recovery.rs` | Focus recovery for dynamic lists (Needs You queue, Overview threads, Settings permission grants, and Settings prompts) when a focused item disappears. |
| `fswatch.rs` | Which folders changed since they were last read, from macOS file system events, so the Files tab reads only those again. |
| `genui.rs` | Per-card ephemeral UI state (`GenUiStore`, `CardLock`, local Tabs/Disclosure/DataTable/chart-hover state, reply-once locking, composer-submit retirement, and per-entry memo invalidation). |
| `html_review.rs` | Ephemeral pure-stdlib `127.0.0.1:0` HTML prototype review server: intercepts thread-owned `.html`/`.htm` opens, injects the Shadow-DOM review bar (`html_review_bar.js`) and Compare split-pane shell, enforces 128-bit token + `Host`/`Origin` checks, sanitizes Unicode bidi/zero-width/tag chars, and queues feedback via `Command::Send` (`SendMode::Queue`). |
| `rail.rs` | Width allocation for the horizontal panes, and the rules that open and hide the right rail by itself. |
| `scope.rs` | The dot scope (after Hex's `dot_scope`): two signal wires braided across a dot bed on composers, queue cards, and In progress rows. Only Working and Thinking move. |
| `strip.rs` | The pure activity model behind the status lines, the waiting banner, the rail subtitles, and the composer's dither mode. |
| `terminal.rs` | Bottom terminal state: one `loom-term` shell per view (Coordinator per repo, each thread), lazy spawn, row cache, ⌘J focus return, poll, and actions. |
| `tool_runs.rs` | Collapses consecutive tool calls in a thread transcript into one-line summaries. |
| `totbuild.rs` | Settings → Advanced → Developer Local ToT build-and-swap + Release revert orchestration: checkout auto-detection, cancellable Phase 1 `scripts/bundle.sh` and `loomctl update --force --stage-to`, pre-swap backup restore, detached `loomctl swap` handoff, and startup rollback receipt handling. |
| `images.rs`, `markup.rs` | Staging of pasted and dropped images, and the image viewer's markup (pen, arrow, box, highlight), burned into a new PNG. |
| `icons.rs` | Procedural project icons: woven letter-marks and dither tiles. |
| `notify.rs` | The desktop notification seam (`System` through `rune-notify`, `Recorder` in tests) and the Settings test notification. |
| `ports.rs` | Off-thread per-scope listening TCP port monitor (`LOOM_PORT_OFFSET` + `.loom/ports.json`) and PID-verified `SIGTERM` stopper. |
| `scenes.rs`, `scenes/` | Fixture scenes for headless captures (`--scene NAME`), with no hub, disk, or child processes. |
| `scene_batch.rs` | The in-process batch runner (`loom --scene-batch --manifest FILE`). It renders trees, and PNGs if asked, for the jobs in a manifest in one startup. |

The `view/` folder has one file for each surface:

| Module | Responsibility |
|---|---|
| `view/mod.rs` | The main window: sidebar, centre (conversation, thread, or PR Review), and right rail ("Needs you", "Ready to land", "In progress"). Opens Overview and full-window Settings. |
| `view/advisor.rs` | Calm collapsible pre-land Advisor receipt shared by the Thread and Review surfaces. |
| `view/model_deck.rs` | Shared Tactile Model Deck (2-column family-clustered Model Card Grid + 5-step ascending Signal-Bar Effort strip) and Composer Advisor chip & popover for Coordinator and Thread. |
| `view/log_card.rs` | A command's output as a log card: the recessed well, the severity filter bar, one styled Mono row per line, Pause, and the streaming footer. |
| `view/sidebar.rs` | The project list, New project, and archived projects. |
| `view/conversation.rs` | The coordinator's transcript with thread cards, suggestion cards, instruction proposals, and the manual routing chooser, over the composer. |
| `view/queue.rs` | The "Needs you" queue: the right rail, and the same panel floating from the toolbar badge in a narrow window. |
| `view/tour.rs` | Phase 2 interactive feature-discovery onboarding: fixed 46 pt Guide Strip, persistent neutral Tour sandbox toolbar pill, sidebar resume chip, and in-memory command handler. |
| `view/terminal.rs` | The bottom terminal pane: the 32 pt header (scope, folder, status, Stop, Clear, ⋯, ×), the `rune::grid` screen with its cursor, IME caret, keys, selection and right-click menu. |
| `view/thread.rs` | One open thread: transcript, tool rows, permission cards, its own composer, Stop, and the thread menu. It also says what a thread imported by an earlier Loom is (where it works, read-only). |
| `view/overview.rs` | The Overview sheet, a fixed 640×560 modal with the Plan, Files, and Scheduled tabs. |
| `view/plan.rs` | The Plan tab: the coordinator's plan drawn as a document, with progress, freshness, and the live state of each thread that a step names. |
| `view/ports.rs` | Calm per-thread and terminal listening-ports chip (`:port` / `N ports`) and Floating popover (`ports-popover`) with Open in browser and PID-safe Stop. |
| `view/context.rs` | The Files tab's head and its first section, the library. |
| `view/files.rs` | The Files tab's thread sections (what each thread made, read off the UI thread) and the search over names and titles. |
| `view/scheduled.rs` | The Scheduled tab inside Overview: local recurring jobs, inline preset/scope editor, and progressive-disclosure guardrails. |
| `view/review.rs` | The Review page: diff against the pinned base and guarded merge. Shows Merge PR #N for open PRs and Mark merged when already merged on GitHub. |
| `view/checks.rs` | Shared Safeguards UI (Review, thread strip chip and popover, report receipts, right-rail Details drawer, and coordinator safeguard receipts). |
| `view/settings.rs` | The project Settings page: General, Agents, Workflow, Environment, Memory, Prompts, Add-ons, Usage, and Manage. |
| `view/loom_settings.rs` | Loom Settings, for every project on this Mac: General, Agents, Workflow, Prompts, Add-ons, and Advanced. |
| `view/pi_addons.rs` | The Add-ons tab on both settings pages: what pi loads, with Open, Show in Finder, Refresh, and switches. |
| `view/new_project.rs` | The New project dialog: name, goal, repositories, and files. |
| `view/palette.rs` | The command palette (Cmd+K, or the sidebar's Search row). |
| `view/prompts.rs` | The prompt library button on both composers, the picker (Cmd+P), and the prompt manager. |
| `view/slash.rs` | The slash-skill picker on both composers. |
| `view/mention.rs` | The `@` thread picker on both composers (title first, id fallback). Inserts title chips (sent as `@t-0025`) and draws mentions as titles. |
| `view/viewer.rs` | Image tiles and the image viewer with markup tools. |
| `view/openui/` (`mod.rs`, `charts.rs`, `tables.rs`, `forms.rs`) | Generative UI from ```` ```openui ```` fences: GPU charts, metrics, tables, `DataTable`, `Form`/`Submit`, `Choice`, `Tabs`, `Disclosure`, `Steps`, `Suggestions`, and card locking. |
| `view/dialog.rs` | Loom's dialogs and toasts. They use the kit's `Dialog` and `Toast` element keys and modal stack, but Loom draws them itself. |

## Testing

To run all unit tests and headless UI integration tests:

```sh
./bin/agent-cli test -p loom-app
```

To run the static UI checks (no text-glyph visuals, state names, icon tooltips, truncation, `DESIGN.md` drift, and Rune pins):

```sh
./bin/agent-cli checks
```

To list or render headless fixture scenes:

```sh
./bin/agent-cli scene --build --list
./bin/agent-cli scene conversation --theme dark
```

To run the optimized motion and frame-budget benchmark:

```sh
. scripts/env.sh && cargo test -p loom-app --profile bench-ui --test motion_budget
```

## Test coverage

| Target | What it covers |
|---|---|
| `--lib` unit tests | `bridge`, `compose`, `dither`, `genui`, `icons`, `images`, `markup`, `prose`, `rail`, `scene_batch`, `scope`, `strip`, `theme`, `tool_runs`, `trunc`, and the view helpers in `conversation`, `mention`, `openui`, `sidebar`, and `viewer`. |
| `tests/ui_smoke.rs` | The headless Rune proof end to end: composer input goes to the hub and the provider, and the reply comes back in the view. |
| `tests/ui_flows.rs` | The core user flows: project creation, chat, persistence across restarts, settings, review, and dialogs. |
| `tests/ui_home.rs` | A fresh project's home: how Loom works, ways to start that fill the composer and never send, and a first message that becomes the goal. |
| `tests/ui_devbuild.rs` | Rebuild & Relaunch: hidden without a dev bundle, compile error toasts, busy-thread prompts, staged relaunch (fake `dev.sh`). Also covers remote sync and dirty/diverged checkouts. |
| `tests/ui_crumb.rs` | The unread dot on a thread's "Coordinator" crumb, and how it clears. |
| `tests/ui_decisions.rs` | Decision cards in the "Needs you" queue, and the recorded picks in the thread panel. |
| `tests/ui_questions.rs` | Worker `AskUserQuestion` cards answered with one press, and a pi tool-gate card answered from the queue. |
| `tests/ui_model_switch.rs` | A pi thread switches model in place: Switch model on a parked thread, and mid-turn model changes. |
| `tests/ui_slash.rs` | Filtering, keyboard navigation, and insertion in the slash-skill picker, on both composers. |
| `tests/ui_composer_polish.rs` | Long-paste chips, Ctrl+S draft stash and restore, and subsequence fuzzy matching in the command palette and `@` thread picker. |
| `tests/ui_keyboard_and_titles.rs` | Keyboard-first navigation shortcuts (⌘[, Esc, ⇧⌘D, ⇧⌘H, ⌘], ⌥⌘]), command-palette thread verbs, auto-promoted `@t-NNNN` title chips, and active-first `@` ranking. |
| `tests/ui_plan.rs` | The Plan tab: the coordinator writes the plan, the queue footer and the Overview show it, and "since you looked" marks what changed between visits. |
| `tests/ui_terminal.rs` | Bottom terminal: ⌘J toggle and focus return, shell vs Loom chords, per-thread shells, minimum-window layout, and an ignored streaming perf check. |
| `tests/ui_truth.rs` | UX review PR B: unmerged Done keeps Merge, instant send, refusal recovery, and persistent per-thread drafts. Also checks Send again and same-frame Review, Merge, and permission responses. |
| `tests/ui_steps.rs` | A thread's task list: the queue row shows the current step and "1 of 3", and the thread header opens the whole list. |
| `tests/ui_log_card.rs` | The thread command log card: level filter tabs, Pause with buffered line counts, Resume, and Hide/re-open. |
| `tests/ui_files.rs` | The Files tab: what each thread made, beside the library, with titles read from the documents, a search, and a fold at five. |
| `tests/ui_close_tooltips.rs` | Every dialog and toast close button has a tooltip. |
| `tests/ui_a11y_bridge.rs` | AccessKit `snapshot`/`act` helpers, every-scene naming and ARIA structure audit, APG combobox/dialog/radio-group/disclosure checks, layer shortcut blocking, and focus recovery. |
| `tests/ui_phase2.rs` | Contextual activity, dither modes, limit park and resume, send modes, checkpoints, and diff comments. |
| `tests/ui_phase3.rs` | The Start fresh and Switch model flows. |
| `tests/ui_phase3b.rs` | The prompt picker and manager, Safeguards and their landing guard on Review, Add as safeguard, and coordinator safeguard receipts. |
| `tests/ui_phase4.rs` | The Phase 4 design rules: one live permission card, text integrity, tooltips, auto-saving Settings, and grouping by thread state. |
| `tests/audit_break_ui.rs` | Stress tests of layout, truncation, overflow, and hit areas with worst-case data. |
| `tests/audit_mcp_names.rs` | Readable `mcp__<server>__<tool>` names in rows, cards, and activity lines. |
| `tests/motion_rules.rs` | The `DESIGN.md` motion rules (floating panel timing, no press scale on rows). |
| `tests/motion_budget.rs` | Deterministic budgets for view builds, allocations, animation frames, and CPU time during layout transitions. |
| `tests/ui_perf.rs` | How frame cost scales with long conversation and thread histories. |
