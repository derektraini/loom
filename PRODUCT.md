# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

Loom is a macOS desktop app. Rune draws its whole UI. It is not AppKit and not a browser. Impeccable has no macOS value, so this file records `web`, and the rules below apply:

- Loom keeps its own visual system.
- Loom follows macOS for keys, window chrome (traffic lights, full-size content, drag regions), menus, the Dock badge, notifications, and the system Reduce Motion setting.
- There is no CSS, DOM, or dev server. `impeccable shot` and live mode do not apply. To look at a surface, use Rune's headless renders (`loom --snap out.png --scene <name> [--theme dark|light]`, `--list-scenes`, `--tree`) or the real window (`scripts/dev.sh`).

## Users

- Mac engineers running parallel coding-agent tasks with a signed-in `pi` CLI, from first-time users getting started quickly and daily keyboard-first power users. Setup and first run must never assume one maintainer's machine.
- They install the signed disk image from the repo's GitHub Releases page (since 0.1.0), or build from source. `scripts/sign.sh` signs the bundle with the builder's own Apple Development identity, or ad-hoc without one. The disk image is not notarized.

## Product Purpose

Loom is a local, desktop version of Claude Projects. A project has one long-running conversation (the coordinator). It also has instructions, memory, a library of context files, a queue of what needs the user, and an Overview sheet. The coordinator answers in place or gives work to threads. Each thread is a real `pi` CLI session with its own context. A code thread also has its own git worktree and branch.

Success: Loom carries long, real work across parallel threads, and the user stops for a thread only when it needs them.

## Positioning

These claims separate Loom from Claude Projects and other agent apps. All three must stay true:

1. **One conversation routes work.** The user talks to one coordinator. It answers in place, starts a new thread, or sends to a thread that already works in that area. It says which.
2. **Any model, one thread.** A thread can switch models in place and keep its history, worktree, and checkpoints. Or it can start fresh in the same worktree, with a handoff packet the user can read.
3. **Works while you are away.** After 30 minutes with no input, Loom holds thread results. When the user is back, it gives one catch-up message: what needs you, what failed, what finished. Opt-in Auto-pilot can shepherd code threads through safeguards, Advisor review, rebases, and PR push up to human Sign & Merge.

Locality is a fact about Loom (see Capabilities and Constraints), but it is not a claim that separates Loom from its neighbours.

## Operating Context

- macOS on Apple silicon. Data is plain files and JSONL in `~/Library/Application Support/Loom` (`LOOM_HOME` overrides it). Worktrees go in `~/Developer/Worktrees/loom/<project>/<repo>/<thread>` when `~/Developer/Worktrees` exists, and in `LOOM_HOME/worktrees` when it does not.
- The user's own `pi` CLI does the inference with the user's own sign-in. Loom runs `gh` only for the opt-in Open PR.
- Surfaces: the main screen has the project sidebar, the centre, and the "Needs you" queue.
  - The sidebar has a row for each project, with its goal and one status line that names the most urgent true state.
  - The centre shows the coordinator conversation, the open thread (transcript, steps, cards, checkpoints), or unified PR Review (diff, comments, safeguards, Advisor receipt, Merge/PR actions).
  - The right rail ranks **Needs you** (asks, stalls, tripped Auto-pilot), **Ready to land** (in land order, with Details), **In progress**, and the last three done. In a narrow window, the rail floats from the "Needs you N" toolbar badge.
  - The Overview sheet is a dialog with two tabs. Plan is the coordinator's plan, with what changed since you last looked. Files is the library and what each thread made. The queue footer opens Plan or Files.
  - Full-window pages are Project Settings (4 tabs: General, Workflow, Environment, Manage) and Loom Settings (3 tabs: General, Agents, Advanced). Both save as you go.
- Daily rituals:
  - start or steer a thread
  - answer a permission request or pick a decision option, on its queue card or in the thread
  - review a diff, comment on lines, and merge
  - revert a checkpoint
  - resume a thread that is parked on a usage limit, failed, or stopped
- A Loom Dev build can run beside the installed Loom (`scripts/dev.sh`, separate `LOOM_HOME`).

## Capabilities and Constraints

**Thread states.** The user sees nine: Waiting on you, Failed, Ready for review, Parked on limit, Working, Queued, Merging, Stopped, Done. Failed and Stopped keep the session, and Resume continues it. The engine words "Landing" and "Idle" are never shown (`scripts/check_state_names.py`).

**Decisions in force.** Maintainer decisions. The full table is in STATUS.md.

- Permission mode default is `acceptEdits`. `manual` is available. `auto` is a per-project opt-in, because in spike S6 `auto` ran `rm -rf` outside the worktree.
- The user answers a thread's permission request on its queue card or in that thread. The conversation does not show it.
- Merge is in-app and guarded: clean checkout on the base branch, `--no-ff`, abort on conflict, never push.
- Locality: everything Loom owns stays on this Mac. Loom holds no credentials and passes `HOME` and auth through. It never pushes or fetches, except the opt-in Pull requests setting.
- Workers: each project runs up to its own cap (1 to 8, default 2), at most 8 app-wide.
- Question cards: a thread's mid-turn `AskUserQuestion`, through Loom's bundled pi extension.
- Decision cards: 2 to 4 options, label up to 40 characters, consequence up to 200, one recommended. Typing a reply still works.
- Thread messages: up to 3 per report, 2000 characters each. A chain stops after 6 hops until the user or coordinator speaks.
- Project instructions: 16,000 characters at most.
- Usage limits: a parked thread resumes 30 s after the reset when the service sends `retry-after`. Without one, you resume it or switch its model. Project Settings > Manage and Loom Settings > Advanced show tokens and cost.
- Default models: coordinator `google/gemini-4-argon` (low), threads `anthropic/claude-opus-5-5` (medium). pi is required.

**Other capabilities:**

- per-turn checkpoints (revert files, chat, or both)
- diff line comments and prose citations (Cite)
- per-thread safeguards (agent-verified and Advisor-escalated, carried forward across clean rebases) that hard-gate landing while keeping Open PR ungated
- async pre-land Advisor reviews and opt-in Auto-pilot thread shepherding up to the human Sign & Merge boundary
- the coordinator's plan, and thread steps from the agent's own task list
- a stall watchdog, and one automatic retry after a temporary service error
- project memory and a library of context files
- an integrated bottom terminal pane (`⌘J`)

**Technical constraints:**

- Rust on Rune at a pinned revision (`docs/rune-cheatsheet.md`). No file I/O on the UI thread.
- Tests drive the real runtime against `fakeagent`. Never run a real CLI to provoke a usage limit.
- All cut-short text goes through `trunc.rs` (`scripts/check_truncation.py`). Its modes are middle, end, end after N lines (`end_lines`), and wrap.
- The conversation, thread transcript, right rail, Files tab, and Plan tab use `virtual_rows`. Loom builds and draws only the rows inside the viewport. Smaller bounded lists stay eager.

**Undecided:**

- Notarization. `scripts/dist.sh` notarizes only when a Developer ID certificate and a notarytool profile exist, and the published disk images are not notarized.

## Brand Commitments

- Name "Loom", bundle id `dev.loom.app`, a generated letter-mark icon (`assets/Loom.icns`, `scripts/make_icon.py`). Loom Dev shows the same mark on an orange tile above a DEV badge (`assets/LoomDev.icns`, `make_icon.py --dev`), so the two apps never look alike.
- No ASCII or text glyphs as visuals, anywhere in the app (2026-11-29). No spinner, loader, or indeterminate-progress components (`scripts/check_no_glyph_visuals.py`).
- The halftone dither field (`dither.rs`) and Strand dot-scope bars (`scope.rs`) carry Loom's activity signals. Words always go with them.
- The motion tokens in `theme.rs` are settled. Do not retune them without a stated reason.
- Voice: say state in plain words. Controls say what they will do (the send button reads Send, Queue, or Steer). A disabled control gives its reason. Docs are in ASD-STE100 (Simplified Technical English).

## Evidence on Hand

- Real protocol captures: `fixtures/pi/` (pi 1.7.0).
- Window screenshots and scene renders are in `evidence/`, which is gitignored and local only.

Do not invent these. None exist:

- external adoption metrics or testimonials
- a notarized build

## Product Principles

1. **One place for each thing.** Each state, request, and action lives in one place. Other surfaces point to it and do not repeat it.
2. **Say what is true, in words.** State names, labels, and disabled reasons describe the real state. A picture never carries a state alone.
3. **Safe by default, reach by opt-in.** Defaults keep edits in worktrees and keep everything on the Mac. More reach (`auto` mode, Open PR, Auto-pilot) is an explicit, per-project or per-switch choice.
4. **Interrupt only when it matters.** Batch reports, hold results while the user is away, and put forward only what waits on the user.
5. **Never guess after a failure.** Persist first and dispatch once. After a crash, report what is uncertain and do not replay it. Failed and Stopped keep the session so the user decides.

## Accessibility & Inclusion

- Text tiers meet contrast minimums in both themes (`theme.rs`, `light_pass`, and its test). In the light theme, muted text is at least 7.7:1 on the page and 7.0:1 on a card. Faint text is at least 4.62:1 and 4.2:1.
- Every icon-only control has an accessible name and a tooltip (`scripts/check_tooltips.py`).
- Loom follows macOS Reduce Motion. The dither field shows a still picture, and Loom skips the startup motion.
- Each send mode has a key (Enter, Cmd+Enter, Option+Enter), and the Send button's label and tooltip say what Enter and the modifiers do. Full keyboard coverage of every action is not verified.
