---
name: verify-hub-protocol
description: "Formally verify Loom's hub thread lifecycle, worker-slot accounting, worktree preparation, guarded merge, and crash-recovery protocol with TLA+ and /statechart. Use before merging changes to crates/loom-core/src/hub/{threads,maint,mod,checkpoints,pr}.rs or crates/loom-core/src/thread_fsm.rs."
---

# Verify Hub Protocol

This skill model-checks Loom's hub thread lifecycle, worker-slot accounting, worktree preparation, guarded merge, and crash recovery. It uses a TLA+ specification checked exhaustively by TLC through the pstack `/statechart` skill.

## Coverage and sync commit

- **Sync commit:** `47548e85`
- **Sync digest:** `cc9c1617fe4dca6c33f938b301cecd112ea451d42510b7ce2a61c5526e563c00`
- **Spec:** `.claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla`
- **Config:** `.claude/skills/verify-hub-protocol/spec/LoomHubProtocol.cfg`
- **View:** `.claude/skills/verify-hub-protocol/spec/view.mjs`

Covered files and functions:

| File | Functions |
| --- | --- |
| `crates/loom-core/src/hub/threads.rs` | `has_slot_for`, `may_start`, `set_state`, `create_thread`, `start_queued`, `begin`, `on_prepared`, `send_to_thread`, `dispatch_outbox`, `after_turn`, `flush_outbox`, `stop_thread`, `force_stop`, `force_stop_and_switch_thread_model`, `on_agent`, `on_turn_ended`, `slots_taken`, `holds_answer_slot` |
| `crates/loom-core/src/hub/maint.rs` | `tick` (30 s `gap_since` timeout, overdue stop), `apply_recovery`, `halt_in_flight_thread`, `halt_project`, `pause`, `resume`, `is_landing`, `merge`, `on_merged` |
| `crates/loom-core/src/hub/mod.rs` | `Live::holds_slot`, `probes_ready`, `on_probes_done`, `Command::Send`, `Command::Merge` |
| `crates/loom-core/src/hub/checkpoints.rs` | `checkpoint`, `checkpoint_pending`, `apply_checkpoint_result`, `flush_checkpoints_for` (modelled via `cpPending`) |
| `crates/loom-core/src/hub/pr.rs` | `merge_pr`, `on_pr_merged`, `check_and_merge`, `on_merge_checked` (shared `mergeInFlight` guard and outcomes) |
| `crates/loom-core/src/thread_fsm.rs` | `step` (typed state in, typed state out) |

### Check if a change touches covered code

Run `python3 scripts/check_tla_sync.py` (enforced by `./bin/agent-cli checks`), or inspect the diff directly:

```sh
git diff --stat 5bed2b80f984fb1e2a0db26f2a9d77c754837fc2 -- \
  crates/loom-core/src/hub/threads.rs \
  crates/loom-core/src/hub/maint.rs \
  crates/loom-core/src/hub/mod.rs \
  crates/loom-core/src/hub/checkpoints.rs \
  crates/loom-core/src/hub/pr.rs \
  crates/loom-core/src/thread_fsm.rs
```

Also inspect uncommitted changes with `git diff --stat` on those six paths. If any covered function changed, update `LoomHubProtocol.tla` to match the new code before you run the check.

## Properties checked

| Invariant | Promise | Harm if broken |
| --- | --- | --- |
| `SlotCeiling` | Threads holding a live or answer slot never exceed `CAP`. | Too many worker processes run at once and ignore the project cap. |
| `NoConcurrentPrep` | At most one background `prepare()` thread runs per thread. | Two `git worktree add` and `setup_cmd` runs race on one worktree. |
| `NoConcurrentMerge` | At most one background `git::merge` runs per thread. | Two `git merge` processes corrupt or abort each other in the main checkout. |
| `NoConcurrentRepoMerge` | At most one background merge runs at a time against a shared repository checkout. | Two threads merging into the same repo race on `.git/index.lock` and `refs/heads/<base>`. |
| `NoWorkDuringMerge` | No worker turn or worktree setup runs while `git::merge` is in flight. | A worker edits or commits on a branch while Loom merges that branch, and `on_merged` overwrites `Working` with `Resolved`. |
| `NoPausedWorker` | While a project is paused, no worker turn, setup, or owed turn is active. | A paused project keeps spending tokens or editing files. |
| `NoStrandedOutbox` | On an active project outside a write step, every thread with a pending outbox message holds a live slot or stays `Queued`. | A pending user message sits in `rt.outbox` and `start_queued` never delivers it. |
| `NoStrandedOutboxHealthy` | Same as `NoStrandedOutbox`, excluding threads in `Failed`. | A healthy thread drops a user message into `rt.outbox` forever. |
| `NoUnreconciledSending` | Outside the atomic write window, no message remains in `"sending"` on disk. | After a crash mid-send, recovery never marks the message `"uncertain"` or warns the user. |
| `NoDeadlock` | The hub protocol always has an enabled step. | The protocol reaches a stuck state with no legal move. |

## Run the check

1. Run `python3 scripts/check_tla_sync.py --run-tlc` (which invokes the pstack `statechart` `sh` launcher and checks the report against the baseline), or invoke the pstack `/statechart` `sh` launcher directly on `.claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla` with `--config .claude/skills/verify-hub-protocol/spec/LoomHubProtocol.cfg --view .claude/skills/verify-hub-protocol/spec/view.mjs --out .scratch/hub-check`. Delete `.scratch/hub-check` when the run ends.
2. Confirm that **Rules not checked** is empty. At the current baseline (all 10 invariants holding), TLC explores 1,541 distinct states in a few seconds and checks every invariant. (Earlier baselines: 2,931 at t-0174 resync `5bed2b80`, 2,343 at t-0161 + PR #229 `cpPending`, 9,047 at `13769f41`, 11,328 with `MergeBack` in t-0064, 22,583 with late-steer `Sent::Started` in t-0100, 1,204 before `cpPending`.)
3. Read the `/statechart` report and `chart.mmd`. Compare the passing and breaking rules against the baseline below.

### Baseline

- **Holds:** `TypeOK`, `SlotCeiling`, `NoConcurrentPrep`, `NoConcurrentMerge`, `NoConcurrentRepoMerge`, `NoWorkDuringMerge`, `NoPausedWorker`, `NoStrandedOutbox`, `NoStrandedOutboxHealthy`, `NoUnreconciledSending`, and `NoDeadlock` (5,762 distinct states; includes `probesReady` startup gate, `modelPaused` per-model provider-error backoff gate, `MergeConflict`, and accurate `cpPending` handling in `ForceStop`, `PauseProject`, and `CrashAndRecover`).
- **Open findings in HEAD (0):**
  1. *(Fixed.)* `NoStrandedOutbox` — `on_prepared` (`hub/threads.rs`) drains `rt.outbox` and marks unsent pending messages `Delivery::Failed` (clearing `pending_prompt`) via `fail_outbox` before moving the thread to `Failed`; `begin` keeps disk state `Queued` while preparing (`!prepared`) so a crash mid-prep resumes cleanly, and `flush_outbox` also drains remaining outbox messages on spawn/send errors. `hub_safety::workspace_prep_failure_drains_outbox_and_marks_pending_messages_failed` replays it.
  2. *(Fixed in #102.)* `NoConcurrentPrep` — `begin` re-adopts an in-flight preparation (`Hub::prep_inflight`); `hub_safety::resuming_while_the_worktree_is_still_being_prepared_runs_the_setup_once` replays it.
  3. *(Fixed.)* `NoUnreconciledSending` — `scan_transcript_into` (`hub/maint.rs`) scans `"sending"` across quiet and `WaitingOnYou` transcripts via `QUIET_RECOVERY_RE`/`WAITING_RECOVERY_RE`, `load_project_inner` (`hub/mod.rs`) defers head persistence on full-scan threads, and `apply_recovery` (`hub/maint.rs`) halts any thread carrying `Delivery::Sending` via `halt_in_flight_thread` (marking `"sending"` as `"uncertain"` and halting to `Stopped`). `hub_safety::mid_send_crash_on_non_queued_threads_is_reconciled_to_uncertain_and_stopped` replays it.
  4. *(Fixed in t-0161.)* `NoConcurrentMerge` & `NoConcurrentRepoMerge` — `Hub::merges_in_flight` tracks active merges by `(slug, tid) -> canonical repo_path` across local `merge`, `merge_pr`, and `check_and_merge`, refusing duplicate thread merges and concurrent same-repo merges; `hub_pr::same_repo_merges_serialize_and_clean_ready_thread_may_merge_while_paused` and `hub_pr::send_and_second_merge_are_refused_while_a_thread_is_landing` replay them. `Command::Merge` remains permitted while `Paused` for clean non-queued threads with no pending outbox (no worker spawned, no tokens spent).
  5. *(Fixed in t-0161.)* `NoWorkDuringMerge` — `send_to_thread`, `send_thread_with`, `send_queued_now`, `dispatch_outbox`, `begin`, `start_queued`, `resolve_peer`, `resolve_thread`, `ask_rebase`, and `pr_refusal` all refuse while `Hub::is_landing(slug, tid)` (`Landing` or in `merges_in_flight`), and `Hub::merge` refuses `Working`, `holds_slot()`, and `prep_inflight`.
  6. *(Fixed in t-0161.)* `NoStrandedOutboxHealthy` — `Hub::merge` refuses `Queued` threads and any thread with non-empty `rt.outbox`; `after_turn`, `force_stop`, and the 30 s `gap_since` timeout dispatch any remaining `rt.outbox` once idle; and `halt_project` demotes undelivered `rt.outbox` messages on halted turns to `rt.held` (`Delivery::Queued`) so they are neither stranded nor auto-sent on resume. `hub_pr::merge_refuses_a_queued_thread_with_pending_outbox_messages` replays it.

Any break in `TypeOK`, `SlotCeiling`, `NoConcurrentPrep`, `NoConcurrentMerge`, `NoConcurrentRepoMerge`, `NoWorkDuringMerge`, `NoPausedWorker`, `NoStrandedOutbox`, `NoStrandedOutboxHealthy`, `NoUnreconciledSending`, or `NoDeadlock` is a regression.

## Real bug vs. modeling error

When `/statechart` reports a new violation:

1. **Map every step to Rust.** Open each covered function named by the counterexample steps and verify whether every guard in the real Rust code appears in the matching TLA+ action.
2. **Check for a missing guard (modeling error).** If the Rust code has a guard that blocks one of the counterexample steps (for example, `accepting(slug)` or `t.state != ThreadState::Landing`) and `LoomHubProtocol.tla` omitted it, fix `LoomHubProtocol.tla` and re-run `/statechart`.
3. **Replay on the real `Hub` (real bug).** If every step is legal in the Rust code, replay the exact action sequence against `Hub` (following `crates/loom-core/tests/hub_safety.rs` with `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`). Never weaken an invariant to make a real bug pass.

## Update the verification after an intended change

1. Edit `.claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla` so every changed transition, guard, or state variable matches the new Rust code one-for-one.
2. Update `.claude/skills/verify-hub-protocol/spec/view.mjs` if you add or rename actions or states.
3. Re-run `/statechart` and confirm **Rules not checked** is empty. If the state count passes 100,000, keep symmetry enabled (`SYMMETRY Perms`) and avoid unbounded counters.
4. Update the **Baseline** section above if open findings were fixed.
5. Update **Sync commit** and **Sync digest** (`python3 scripts/check_tla_sync.py --print-digest`) in this file and in `LoomHubProtocol.tla` **only after** you confirm the spec matches the code and `/statechart` ran on it. `Sync digest` hashes all six covered files directly so the pin survives squash-merges, rebase-merges, and single-commit PRs.

## Scope, bounds, and assumptions

- **Checked:** 2 symmetric threads (`t1`, `t2`) in 1 project with `CAP = 1`, pi steer folding (a mid-turn send owes no turn, unless the session had already settled and the send starts its own run: `Sent::Started` or `MessageTaken { mid_turn: false }`, counted at the send), `pendingTurns` up to 2, boolean non-empty `outbox` (`0..1`), `prepInFlight` and `mergeInFlight` capped at 2 (at most one thread reaches 2 to bound post-bug exploration), single-threaded hub atomicity with crashes allowed at any step including between durable `"sending"` and `set_state(TurnStarted)`.
- **Not checked:** Multi-project `HARD_MAX_PARALLEL` (8), `s.send()` I/O errors (`FailSend`), provider handoff (`hub/handoff.rs`), coordinator action idempotency (`dispatch.jsonl`), permission-card expiry, `git` internals, and liveness/fairness properties.
