# Loom

A local Claude Projects for this Mac, built on [Rune](https://github.com/anomalyco/rune). One
long-running project conversation (the coordinator) routes work to threads; each thread is a
local `claude` or `pi` CLI session with its own context and, for code, its own git worktree and
branch. Projects carry instructions, memory, a library of context files, and an Overview pane.

**What "local" means here.** The app, its data, the sessions and all coordination live on this
Mac. Inference goes through your own signed-in `claude` / `pi` CLI, which talks to its hosted
provider. Loom holds no credentials and passes your `HOME` and auth environment through
untouched. It never pushes, fetches, or sends anything anywhere itself.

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

## Build

No system Rust is needed or touched. `scripts/env.sh` points at a private toolchain and puts
build output on the external drive (`/Volumes/Mini-External/Development/Builds/loom`).

```sh
. scripts/env.sh
cargo build --workspace            # debug: loom, loomctl, fakeagent
scripts/bundle.sh                  # release build + Loom.app (ad-hoc signed)
```

## Verify

```sh
scripts/verify.sh m3               # every check of milestones M0..M3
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
| `docs/design/` | The two plans and two critiques this build merged. `docs/keys.md` lists the stable element keys; `docs/rune-cheatsheet.md` is a source-verified Rune API summary. |
| `STATUS.md`, `REPORT.md`, `SPIKES.md` | Milestone states and decisions; the morning report; answers to the plan's unknowns. |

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
   `send_to_thread` resumes the existing one. At most two workers run at once.
5. A thread ends each turn with a `loom-report` block. The hub files its deliverables into the
   library, queues memory candidates, updates the thread's Overview group, and hands the report
   to the coordinator, which may comment or suggest follow-ups (it cannot start threads from a
   report).
6. If the coordinator's reply cannot be used after one retry, the message gets a manual chooser:
   Answer here / New thread / Existing thread.
