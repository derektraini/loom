# Architecture

This page names Loom's crates and follows one message through the hub. Each crate's README
lists its modules and tests.

## Crates

| Crate | What it is |
|---|---|
| [`loom-engine`](../crates/loom-engine) | Process and protocol layer. Spawns the `pi` CLI, frames its JSONL, manages process groups, and finds the executables. No UI, no async runtime. |
| [`loom-core`](../crates/loom-core) | Domain model, on-disk store (`Clock`/`StoreFs`), and coordinator (prompt, envelope, digests, `read_github`, `search_memory`, remote ops). Also owns the thread FSM, path-scoped memory, library, plan, steps, usage, friction log, git, and stall watchdog. Includes `readiness`, `builds`, `checks`, `advisor`, `autopilot`, `scope`, `runnable`, `pi_addons`, and the **hub** actor. No UI. |
| [`loom-app`](../crates/loom-app) | The Rune UI (`loom` binary): sidebar, conversation with Strand bar, thread view, 3-pane Review, and the right rail. Also owns the composer deck, Overview sheet, Settings, bottom terminal (`⌘J`), and headless scenes. |
| [`loom-playground`](../crates/loom-playground) | Standalone Rune UI playground (`scripts/playground.sh`, `./bin/agent-cli playground`) with 8 Tier 1 component labs and grouped access to all `loom_app::scenes::SCENES`, isolated from live Loom data and `hub.lock`. |
| [`loomctl`](../crates/loomctl) | Headless driver: `doctor`, `status`, `inspect`, `pre-tool`, `update`, `swap`, `smoke`. |
| [`loom-term`](../crates/loom-term) | Headless terminal engine for the bottom pane. Runs the user's shell on a PTY with an `alacritty_terminal` model, row snapshots, key encoding, and scoped sessions. No Rune types or `loom-core` dependency. |
| [`loom-genui`](../crates/loom-genui) | Pure generative UI crate (no `loom-core`, `loom-app`, `fs`, `net`, or `process` imports), re-exported by `loom-core` as `loom_core::openui`. |
| [`loom-fakeagent`](../crates/loom-fakeagent) | `fakeagent`, a deterministic stand-in for `pi`, driven by scenario files. Every test above the engine runs against it. |

`loom-app` and `loomctl` both drive the hub in `loom-core`. The hub drives sessions through
`loom-engine`.

## How a message flows

1. You type in the conversation. The hub appends it to `conversation.jsonl`, then queues a
   coordinator turn (user messages go ahead of thread reports).
2. The coordinator runs as a fresh `pi` one-shot with a bounded prompt and a JSON schema.
   The prompt carries instructions, memory index, plan, thread digests, recent chat, and this
   event. It returns `{"say": ..., "actions": [...]}`, and `say` streams into the conversation.
3. The hub checks each action and records it in `dispatch.jsonl` under a
   `(message, hop, index)` key before and after it runs. The hub never dispatches an action
   twice. After a crash, it reports an uncertain action and does not replay it.
4. `start_thread` creates a worktree and branch from a pinned base commit and spawns a session.
   `send_to_thread` resumes the existing one. A project runs at most its worker cap at once. A
   message sent with `Enter` while a thread's turn runs queues for the next turn.
   `Cmd+Shift+Enter` (or **Steer**) steers the active turn. You cannot steer the coordinator's
   own turn, so a message typed while it is busy waits in a visible queue.
5. A thread ends each turn with a `loom-report` block, and the hub checkpoints its worktree and
   conversation. The hub files deliverables into the library, queues memory candidates, updates
   the thread's state, and gives the report to the coordinator. It also writes one `outcome`
   conversation entry for the turn, which the coordinator does not read. The coordinator can
   comment or suggest follow-ups, but it cannot start threads from a report. A report's own
   `suggest_threads` show at once as a Start card. Nothing starts until you press Start.
6. If the coordinator's reply is still unusable after one retry, the message gets a manual
   chooser: Answer here, New thread, or Existing thread.
7. The hub batches reports. A report that arrives while other threads still work waits for
   theirs (up to `report_batch_secs`), unless the thread needs you. After `away_after_secs` with
   no keyboard or mouse input, the hub holds reports on disk, and they arrive as one catch-up
   message.
