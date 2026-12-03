# Loom

A local Claude Projects for this Mac, built on [Rune](https://github.com/anomalyco/rune). One
long-running project conversation (the coordinator) routes work to threads; each thread is a
local `claude` or `pi` CLI session with its own context and, for code, its own git worktree and
branch. Projects carry instructions, memory, a library of context files, and an Overview pane.

**What "local" means here.** The app, its data, the sessions and all coordination live on this
Mac. Inference goes through your own signed-in `claude` / `pi` CLI, which talks to its hosted
provider. Loom holds no credentials and passes your `HOME` and auth environment through
untouched. It never pushes, fetches, or sends anything anywhere itself, with one opt-in
exception: turn on **Pull requests** in a project's Settings and Review gains **Open PR**, which
pushes that thread's branch to `origin` and opens a pull request through your own `gh`. The
PR's state (open, draft, merged, closed, review decision) then shows on the thread.

## Since 2026-12-01

Built after phase 4, from a gap analysis against Claude Projects. All merged to `main`.

- **Safer default.** New projects run threads in `acceptEdits`; `auto` is a per-project opt-in
  (Settings). Projects already saved keep their mode.
- **Question cards.** A claude thread's mid-turn `AskUserQuestion` shows as a card in the thread.
  Answer with an option, Skip, or by typing in the composer; the turn carries on.
- **Decision cards.** A thread that ends its turn on a choice offers 2 to 4 options, each with a
  one-line consequence, and its recommended pick. Pick one above the conversation composer or on
  the thread's report; typing a reply still works.
- **Nine states**: Waiting on you, Failed, Ready for review, Parked on limit, Working, Queued,
  Merging, Stopped, Done. Failed (the turn errored or its worker died) and Stopped (you stopped
  it, Loom quit, or the project was paused) both keep the session: Resume picks it up.
- **Threads message each other** through `messages` in their end-of-turn report. Each one is
  delivered to the named thread, noted in both transcripts and told to the coordinator. A chain
  stops after 6 hops until you or the coordinator speak.
- **Catch-up while away.** After 30 minutes with no keyboard or mouse input, thread results are
  held and arrive as one catch-up message when you are back (see step 7 below).
- **Open PR** (opt-in, Settings > Pull requests): Review gains a button that pushes the branch
  and runs `gh pr create`; the PR's state shows on the thread.
- **Schedules while closed** (opt-in, switch on the Scheduled tab): a launchd agent runs due
  schedules with Loom quit. Details under [Run it](#run-it).

## Since phase 4 (merged to `main`)

The design critique's fixes. What you will notice:

- **One place for each thing.** A thread's permission request is answered in the thread; the
  conversation shows a line that takes you there. "Coordinator is thinking" is said by the
  strip at the bottom and nowhere else. The sidebar shows each project's goal.
- **The send button says what Enter does**: Send, Queue (the coordinator is mid-turn) or Steer
  (the thread is mid-turn). Hover it for the modifier keys. Every icon has a tooltip.
- **Text is cut on purpose.** Branches and paths keep their head and tail, previews end with an
  ellipsis and show the rest on hover, titles wrap. Paths read relative to the project.
- **Settings saves as you go**; there is no Save button. Escape restores a field.
- **Compare tells the truth**: "Pick as winner" is disabled, with the reason, whenever the
  merge would refuse. Each checkpoint has one Revert with a menu.
- **Room where it is needed**: a wider thread panel, a hidden rail while a project has no
  threads, and the same window chrome on every page.

## Since phase 3 (branch `phase3/tier2`)

- **Provider handoff.** A thread can continue on the other provider in place ("Continue on pi" /
  "Continue on claude" in its menu, and on a thread parked on a usage limit). Same thread,
  worktree and checkpoints; the new session is briefed with a handoff packet you can read on the
  event in the thread.
- **Fan-out.** "Fan out" by the composer starts 2 to 4 attempts at one prompt, each in its own
  worktree from the same commit, and a compare page to pick the winner. The winner goes through
  the guarded merge; the others are archived and can be reopened. While a fan-out runs, its
  attempts may use up to 4 worker slots instead of 2.
- **Session import.** "Import session" in the Overview lists your `claude` and `pi` CLI sessions
  for the project's repository. Importing continues the real session from Loom (it is resumed,
  not copied); a session whose folder is gone imports read-only and can be continued as a new thread.
- **Prompt library and todos.** Saved prompts, global and per project, behind the library button
  on either composer or Cmd+P. A per-project todo list in the Context tab; a todo flagged
  "blocks merge" holds the merge (and a fan-out pick) until it is checked.
- **Project icons, test notification.** Each project has an icon from a built-in set (Settings >
  General). "Send test notification" there is how to give Loom macOS's permission to notify.

## Since phase 2 (branch `phase2/tier1`)

- **Activity strip.** One line along the bottom of the window that always says what Loom is
  doing, in words: "All quiet.", "Coordinator is thinking…", a chip per running thread with its
  current tool and elapsed time, a pinned count of what is waiting on you (also on the Dock
  icon). The halftone dot field at its left edge shows the same state without words.
- **Usage limits.** A thread stopped by a usage limit is parked, across restarts, and resumed
  shortly after the limit resets (or by hand when the CLI gave no reset time). The Overview
  shows the account's 5-hour and 7-day usage with reset countdowns.
- **Three ways to send.** Enter steers a running turn (or just sends), Cmd+Enter stops the turn
  and sends, Option+Enter queues for when it ends. The line under each composer says what Enter
  will do right now.
- **Checkpoints.** Every turn ends with a checkpoint of the thread's worktree (in a hidden git
  ref) and conversation. A thread's Checkpoints tab reverts files, chat or both; a revert is
  itself checkpointed, so it can be undone.
- **Diff comments.** On the Review page any line can take a comment; "Send comments" posts the
  open ones to the thread as one message.

## Run it

```sh
open /Volumes/Mini-External/Development/Builds/loom/Loom.app   # the built bundle
# or from source (debug build, also takes Rune's headless flags):
. scripts/env.sh && cargo run -p loom-app
```

- Data: `~/Library/Application Support/Loom` (override with `LOOM_HOME`). Plain files and JSONL.
- Worktrees: `~/Developer/Worktrees/loom/<project>/<repo>/<thread>` when that folder exists,
  else `LOOM_HOME/worktrees`; set `worktree_root` in `config.json` to change it.
- CLIs: found through `LOOM_CLAUDE_BIN` / `LOOM_PI_BIN`, `claude_bin` / `pi_bin` in
  `config.json`, your PATH, your login shell's PATH, then the usual install folders, so a
  Finder launch works. `loomctl doctor` shows what was found.
- The first time Loom touches a repository or worktree on an external drive, macOS asks whether
  it may access a removable volume. Allow it; Loom waits on that prompt.
- Schedules run while Loom is open. To run them while it is closed too, flip the switch on the
  Overview's Scheduled tab (or `loomctl background on`). That installs a per-user launchd agent
  (`~/Library/LaunchAgents/dev.loom.schedules.plist`) that runs `loomctl background tick` every
  minute and at login. A tick with nothing due only reads the schedule files. When something is
  due it starts a windowless hub, fires each missed schedule once (never a backlog), waits for the
  work to go quiet (45 minutes at most), posts one notification and exits. Threads keep the
  project's permission mode, so a tool that needs approval waits for you. If you open Loom during
  a run, it waits for the runner to reach a quiet moment (two minutes at most) before loading.
  `loomctl background status` shows the state; the log is `LOOM_HOME/logs/background.log`.
  Nothing runs while you are logged out; the Mac's sleep delays a run until it wakes.

Settings that change behaviour (per project in Settings, app-wide in `LOOM_HOME/config.json`):

| Setting | Default | What it does |
|---|---|---|
| Permission mode (project) | `acceptEdits` | Edits go ahead, commands ask. `manual` asks for both; `auto` lets the CLI decide and can run destructive commands unasked. |
| Pull requests (project) | off | Adds Open PR to Review. Needs `gh` signed in. |
| `away_after_secs` | 1800 | Idle seconds before results are held for a catch-up. 0 turns it off. |
| `report_batch_secs` | 90 | How long a finished report waits for other working threads to share one coordinator turn. |
| `background_schedules` | false | Run schedules while Loom is closed (the Scheduled tab switch sets it). |

## Build

`scripts/env.sh` points at a private toolchain and puts build output on the external drive
(`/Volumes/Mini-External/Development/Builds/loom`) when it is mounted; anywhere else it uses the
toolchain on PATH and `<checkout>/target`. It remembers the choice in `.scratch/env.stamp`.

```sh
. scripts/env.sh
cargo build --workspace            # debug: loom, loomctl, fakeagent
scripts/bundle.sh                  # release build + Loom.app (signed by scripts/sign.sh)
scripts/dev.sh start               # "Loom Dev.app" beside the installed Loom, own data folder
```

`scripts/sign.sh` uses the first valid `Apple Development:` identity in the keychain, so macOS
keeps notification and folder permissions across rebuilds; with none it signs ad-hoc and warns.
`scripts/dev.sh` keeps its data in `LOOM_DEV_HOME` (default `~/Library/Application Support/Loom
Dev`), titles its window "Loom Dev", and refuses to touch `/Applications/Loom.app` or its data.

## Fast checks

```sh
./bin/agent-cli gate               # static checks + workspace tests + every scene + motion budget
./bin/agent-cli test -- some_name  # one pass, fake CLI, clean git config
./bin/agent-cli scenes --png       # every scene, light and dark, from one `loom --scene-batch`
./bin/agent-cli tla                # model-check the hub protocol (needs Java)
```

Output is `key=value` lines (`--json` for one object); a failure prints `why=` and `fix=`.
`loom --scene-batch jobs.json` renders a list of `(scene, size, theme, scale, tree, snap)` jobs
from one process start. `crates/loom-app/tests/motion_budget.rs` counts view builds, allocations
and animation frames for key transitions against `motion_budget.json`; `motion_rules.rs` checks
that keyboard actions call `tx.instant()`. Moving Rune: [docs/rune-ingestion.md](docs/rune-ingestion.md).
The hub protocol's TLA+ model: [.claude/skills/verify-hub-protocol](.claude/skills/verify-hub-protocol/SKILL.md).

## Verify

```sh
scripts/verify.sh m3               # every check of milestones M0..M3
scripts/verify.sh p2               # M0..M10 and phase-2 milestones P1..P2
scripts/verify.sh q2               # ... and phase-3 milestones Q1..Q2
scripts/verify.sh r2               # ... and phase-4 milestones R1..R2
scripts/verify.sh all              # everything
LOOM_REAL=1 scripts/verify.sh all  # also the real-CLI checks (haiku, low effort, capped budget)
```

Each check ends PASS, FAIL, BLOCKED (a precondition outside the repo is missing) or DEFERRED
(deliberately not run or not built), with the cause written down. Results land in
`evidence/<milestone>/` (`scorecard.md`, `verify.json`, `logs/`, `scenes/`). A pane rendering
is never counted as a feature working: behaviour is proved by the driven tests and the real-CLI
checks.

## Layout

| Path | What |
|---|---|
| `crates/loom-engine` | Process + protocol layer: JSONL framing, process groups, `claude` and `pi` adapters, executable resolution. No UI. |
| `crates/loom-core` | Model, store, coordinator (prompt, envelope, executor), thread state machine, memory, library, usage, git, schedules, and the hub actor that owns all state. |
| `crates/loom-app` | The Rune UI (`loom`): sidebar, conversation, Overview, thread view, Context, Scheduled, Review, Settings. |
| `crates/loomctl` | Headless driver: `doctor`, `oneshot`, `session`, `status`, `smoke`. |
| `crates/loom-fakeagent` | `fakeagent`: a deterministic stand-in for both CLIs, driven by scenario files. Every test above the engine runs against it. |
| `fixtures/` | Real protocol captures (`claude/`, `pi/`) and scenarios. |
| `evidence/` | Verify results per milestone (`m0`…`m10`, `p1`…`p5`, `all`) and screenshots of the real window (`windowed/`, `phase2/windowed/`). |
| `docs/design/` | The two plans and two critiques this build merged. `docs/keys.md` lists the stable element keys; `docs/rune-cheatsheet.md` is a source-verified Rune API summary. |
| `STATUS.md`, `SPIKES.md` | Where things stand (decisions in force, known gaps); answers to the plan's unknowns. |
| `docs/history/` | The full phase 1-4 build report and milestone log, with every scorecard. |

## How a message flows

1. You type in the conversation. The hub appends it to `conversation.jsonl`, then queues a
   coordinator turn (user messages go ahead of thread reports).
2. The coordinator is a fresh `claude -p` one-shot with a bounded prompt (instructions, memory
   index, thread table with digests, recent conversation, this event) and a JSON schema. It
   returns `{"say": ..., "actions": [...]}`; `say` streams into the conversation.
3. The hub validates each action and records it in `dispatch.jsonl` under a
   `(message, hop, index)` key before and after running it, so nothing is dispatched twice and
   anything uncertain after a crash is reported, not replayed.
4. `start_thread` creates a worktree and branch from a pinned base commit and spawns a session;
   `send_to_thread` resumes the existing one. At most two workers run at once. A message sent
   while a thread's turn runs steers that turn; the coordinator's own turn cannot be steered, so
   a message typed while it is busy waits in a visible queue.
5. A thread ends each turn with a `loom-report` block, and the hub checkpoints its worktree and
   conversation. The hub files its deliverables into the
   library, queues memory candidates, updates the thread's Overview group, and hands the report
   to the coordinator, which may comment or suggest follow-ups (it cannot start threads from a
   report).
6. If the coordinator's reply cannot be used after one retry, the message gets a manual chooser:
   Answer here / New thread / Existing thread.
7. Reports are batched: one that lands while other threads still work waits for theirs (up to
   `report_batch_secs`, 90 s), unless the thread needs you. After `away_after_secs` (30 min) with
   no keyboard or mouse input on the Mac, reports are held (on disk) and arrive as one catch-up
   message when you are back: what needs you, what failed, what finished. Thread states and the
   Dock badge still update at once. Set `away_after_secs` to 0 in `config.json` to turn it off.
