---
name: verify-hub-protocol
description: Model-check Loom's hub protocol (worker slots, outbox delivery, worktree prepare, merge, pause, crash recovery) with TLA+/TLC. Use after any change to crates/loom-core/src/hub/{threads,maint,mod}.rs, thread_fsm.rs or fanout.rs, or when reasoning about a race in those files.
---

# Verify the hub protocol

`spec/LoomHubProtocol.tla` models the parts of the hub where interleavings bite: who holds a
worker slot, how a message moves from `pending` through `sending` to `sent`, the background
`prepare()` and `git::merge` threads, pause/resume, Stop, and a crash at any step boundary
followed by `recover_project`. Two symmetric threads, one slot (`CAP = 1`), claude's separate
turns (`SeparateTurns = TRUE`, the `pending_turns` counter), up to two messages and one crash.

## Run it

```sh
.claude/skills/verify-hub-protocol/spec/check.sh            # the model as configured: all must hold
.claude/skills/verify-hub-protocol/spec/check.sh --isolate  # each known finding, one at a time
./bin/agent-cli tla                                          # the same as --isolate, key=value output
```

Needs Java 11+ and node; the script fetches `tla2tools.jar` (v1.8.0) into `.scratch/tla/`.
A counterexample is printed by `spec/view.mjs` as a step list with only the variables that
changed, per thread. A full run takes seconds.

## What is checked

| Property | Meaning |
|---|---|
| `SlotCeiling` | threads holding a slot (live work or a held answer slot) never exceed `CAP` |
| `NoConcurrentPrep` | at most one `prepare()` per thread |
| `NoConcurrentMerge` | at most one `git::merge` per thread |
| `NoWorkDuringMerge` | no turn, delivery or worktree setup for a thread while its merge runs |
| `NoPausedWorker` | nothing runs while the project is paused |
| `NoStrandedOutbox` | a message waiting in memory has a way out: the thread holds a slot or is Queued |
| `NoStrandedOutboxHealthy` | every message persisted `pending` is still waiting in memory or was reconciled |
| `NoUnreconciledSending` | after recovery no message is left `sending` |
| `NoDeadlock` | TLC's deadlock check: some step is always enabled |

## Known findings and their fix flags

Each bug is modelled the way the code has it; putting its id in `FIXED` (in the `.cfg`)
switches the model to the fixed behaviour. When a fix lands in Rust, add its id to `FIXED`
in `LoomHubProtocol.cfg` in the same PR. `--isolate` proves each fix is still needed.

| Id | Finding (as of the Phase A baseline) | Breaks |
|---|---|---|
| B1 | `on_prepared` sets `Failed` without draining `rt.outbox` or marking its messages `failed`. The same in `flush_outbox` when a write fails mid-loop. | `NoStrandedOutbox` |
| B2 | `halt_project` drops the `Live` while a `prepare()` thread is still running; pause + resume starts a second `prepare()` for the same worktree. | `NoConcurrentPrep` |
| B3 | `recover_project` reconciles `sending`/`pending` only for `Working`/`Landing`/`Queued`; a crash during a follow-up to an `Idle`, `ReadyForReview`, `Stopped`, `Failed` or `WaitingOnYou` thread leaves it `sending` (or `pending`) for ever. | `NoUnreconciledSending`, `NoStrandedOutboxHealthy` |
| B4 | `Hub::merge` checks `live.in_turn`, not `state == Landing`: a second Merge press starts a second `git::merge`. | `NoConcurrentMerge` |
| B5 | `send_to_thread` does not refuse a `Landing` thread: a turn starts while its branch is being merged. | `NoWorkDuringMerge` |
| B6 | `Hub::merge` does not refuse a `Queued` thread with messages waiting (they are stranded once it leaves `Queued`); and `has_slot_for` counts the thread's own slot, so a message arriving in claude's inter-turn gap (`!in_turn && pending_turns > 0`) at the cap is queued behind itself and stranded when the owed turn starts. | `NoStrandedOutbox` |

Two more flags model Phase B features: `AnswerSlot` (a thread waiting on the user keeps its
slot; Stop, Resolve, a merge, pause or a crash give it back) and `ForceStop` (5 s after an
unanswered interrupt the worker's process group is killed and the thread is `Stopped`).

## Keeping the model honest

- The model over-approximates *when* `start_queued` runs (any hub step). That only adds
  interleavings the code also allows; it can hide nothing the code does.
- When you change one of the modelled files, change the matching action here first, run
  `check.sh --isolate`, then change the Rust. A property that stops failing without a fix flag
  means the model drifted from the code.
- Not modelled: permissions and question cards, handoffs, fan-out groups beyond the slot rule,
  usage-limit parks, the coordinator. Add them as actions when a bug report lands there.
