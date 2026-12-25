--------------------------- MODULE LoomHubProtocol ---------------------------
(*
 * Formal model of Loom's hub thread lifecycle, worker-slot accounting,
 * worktree preparation, guarded merge, and crash recovery.
 *
 * Sync commit: 47548e85
 * Sync digest: 22122df47f5f7095d28ad581df1e2655441b17a4d26009ce50958c71032e22f5
 *
 * Covered source files (crates/loom-core/src/):
 *   - hub/threads.rs: has_slot_for, may_start, set_state, create_thread, start_queued,
 *       begin, on_prepared, send_to_thread, dispatch_outbox, after_turn, flush_outbox,
 *       stop_thread, force_stop, force_stop_and_switch_thread_model, on_agent,
 *       on_turn_ended, slots_taken, holds_answer_slot
 *   - hub/maint.rs: tick (gap timeout, overdue stop), apply_recovery, halt_in_flight_thread,
 *       halt_project, pause, resume, is_landing, merge, on_merged
 *   - hub/checkpoints.rs: checkpoint, checkpoint_pending, apply_checkpoint_result,
 *       flush_checkpoints_for (modelled via cpPending)
 *   - hub/pr.rs: check_and_merge, on_merge_checked, merge_pr, on_pr_merged (the merge
 *       guard and outcomes only; what GitHub answers is not modelled)
 *   - hub/mod.rs: Live::holds_slot, probes_ready, on_probes_done, Command::Send,
 *       Command::Merge
 *   - thread_fsm.rs: step
 *)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Threads,        \* Finite set of thread ids, e.g. {t1, t2}
    CAP             \* Project parallel cap (1 <= CAP <= HARD_MAX_PARALLEL)

VARIABLES
    probesReady,    \* BOOLEAN (Hub::probes_ready: gates worker launches on startup ProbesDone)
    projectStatus,  \* "Active" | "Paused"
    state,          \* [Threads -> ThreadState]
    prepared,       \* [Threads -> BOOLEAN]  (ThreadMeta.prepared)
    preparing,      \* [Threads -> BOOLEAN]  (Live.preparing)
    prepInFlight,   \* [Threads -> 0..2]     (count of active background prepare() threads)
    inTurn,         \* [Threads -> BOOLEAN]  (Live.in_turn)
    pendingTurns,   \* [Threads -> 0..2]     (Live.pending_turns; pi folds a mid-turn steer into the running turn)
    awaitingAnswer, \* [Threads -> BOOLEAN]  (ThreadRt.awaiting_answer)
    outbox,         \* [Threads -> 0..1]     (whether ThreadRt.outbox is non-empty)
    msgStatus,      \* [Threads -> {"pending", "sending", "settled"}]
    hasChanges,     \* [Threads -> BOOLEAN]  (git.ahead > 0)
    mergeInFlight,  \* [Threads -> 0..2]     (count of active background git::merge threads)
    cpPending,      \* [Threads -> BOOLEAN]  (Hub::checkpoints_pending > 0 for thread)
    modelPaused,    \* [Threads -> BOOLEAN]  (Hub::model_backoff.active_pause for thread's model)
    writingThread   \* Threads \cup {"none"} (hub between status="sending" and TurnStarted)

vars == <<
    probesReady, projectStatus, state, prepared, preparing, prepInFlight,
    inTurn, pendingTurns, awaitingAnswer, outbox, msgStatus,
    hasChanges, mergeInFlight, cpPending, modelPaused, writingThread
>>

ThreadStates == {
    "Idle", "Queued", "Working", "WaitingOnYou",
    "ReadyForReview", "Landing", "Stopped", "Failed", "Resolved"
}

(* Live::holds_slot (hub/mod.rs) *)
HoldsLiveSlot(t) == inTurn[t] \/ preparing[t] \/ pendingTurns[t] > 0

(* Hub::is_landing (hub/maint.rs): Landing state or a background merge job in flight *)
IsLanding(t) == state[t] = "Landing" \/ mergeInFlight[t] > 0

(* holds_answer_slot (hub/threads.rs:2686-2692) *)
HoldsAnswerSlot(t) ==
    /\ projectStatus = "Active"
    /\ awaitingAnswer[t]
    /\ state[t] = "WaitingOnYou"
    /\ ~HoldsLiveSlot(t)

(* slots_taken (hub/threads.rs:2677-2681): except excludes only holds_answer_slot *)
SlotsTakenExcept(except) ==
    Cardinality({u \in Threads : HoldsLiveSlot(u)})
    + Cardinality({u \in Threads : u /= except /\ HoldsAnswerSlot(u)})

SlotsTaken ==
    Cardinality({u \in Threads : HoldsLiveSlot(u) \/ HoldsAnswerSlot(u)})

(* has_slot_for -> may_start (hub/threads.rs): the project cap; HARD_MAX_PARALLEL is not
   reached with one project and CAP <= HARD_MAX_PARALLEL *)
HasSlotFor(t) == SlotsTakenExcept(t) < CAP

Perms == Permutations(Threads)

TypeOK ==
    /\ probesReady \in BOOLEAN
    /\ projectStatus \in {"Active", "Paused"}
    /\ state \in [Threads -> ThreadStates]
    /\ prepared \in [Threads -> BOOLEAN]
    /\ preparing \in [Threads -> BOOLEAN]
    /\ prepInFlight \in [Threads -> 0..2]
    /\ inTurn \in [Threads -> BOOLEAN]
    /\ pendingTurns \in [Threads -> 0..2]
    /\ awaitingAnswer \in [Threads -> BOOLEAN]
    /\ outbox \in [Threads -> 0..1]
    /\ msgStatus \in [Threads -> {"pending", "sending", "settled"}]
    /\ hasChanges \in [Threads -> BOOLEAN]
    /\ mergeInFlight \in [Threads -> 0..2]
    /\ cpPending \in [Threads -> BOOLEAN]
    /\ modelPaused \in [Threads -> BOOLEAN]
    /\ writingThread \in Threads \cup {"none"}

(* Threads start just created by Hub::create_thread (hub/threads.rs:194-298) *)
Init ==
    /\ probesReady = FALSE
    /\ projectStatus = "Active"
    /\ state = [t \in Threads |-> "Queued"]
    /\ prepared = [t \in Threads |-> FALSE]
    /\ preparing = [t \in Threads |-> FALSE]
    /\ prepInFlight = [t \in Threads |-> 0]
    /\ inTurn = [t \in Threads |-> FALSE]
    /\ pendingTurns = [t \in Threads |-> 0]
    /\ awaitingAnswer = [t \in Threads |-> FALSE]
    /\ outbox = [t \in Threads |-> 1]
    /\ msgStatus = [t \in Threads |-> "pending"]
    /\ hasChanges = [t \in Threads |-> FALSE]
    /\ mergeInFlight = [t \in Threads |-> 0]
    /\ cpPending = [t \in Threads |-> FALSE]
    /\ modelPaused = [t \in Threads |-> FALSE]
    /\ writingThread = "none"

(* -------------------------------------------------------------------------- *)
(* Hub::on_probes_done (hub/mod.rs:1148-1180)                                 *)
(* -------------------------------------------------------------------------- *)

ProbesDone ==
    /\ writingThread = "none"
    /\ ~probesReady
    /\ probesReady' = TRUE
    /\ UNCHANGED <<projectStatus, state, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, outbox, msgStatus,
                   hasChanges, mergeInFlight, cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Hub::start_queued -> begin (hub/threads.rs:300-373)                        *)
(* -------------------------------------------------------------------------- *)

StartQueued(t) ==
    /\ writingThread = "none"
    /\ probesReady
    /\ projectStatus = "Active"
    /\ state[t] = "Queued"
    /\ ~modelPaused[t]
    /\ HasSlotFor(t)
    /\ outbox[t] > 0
    /\ ~cpPending[t]
    /\ ~HoldsLiveSlot(t)
    /\ mergeInFlight[t] = 0
    /\ IF prepared[t]
       THEN /\ writingThread' = t
            /\ outbox' = [outbox EXCEPT ![t] = 0]
            /\ msgStatus' = [msgStatus EXCEPT ![t] = "sending"]
            /\ UNCHANGED <<preparing, prepInFlight>>
       ELSE /\ preparing' = [preparing EXCEPT ![t] = TRUE]
            \* begin(): a prepare() still in flight from before a pause is re-adopted
            \* (Hub::prep_inflight), never started a second time.
            /\ prepInFlight' = [prepInFlight EXCEPT ![t] = IF @ > 0 THEN @ ELSE 1]
            /\ UNCHANGED <<writingThread, outbox, msgStatus>>
    /\ UNCHANGED <<probesReady, projectStatus, state, prepared, inTurn, pendingTurns,
                   awaitingAnswer, hasChanges, mergeInFlight, cpPending, modelPaused>>

(* -------------------------------------------------------------------------- *)
(* Hub::send_to_thread -> dispatch_outbox -> begin/flush_outbox               *)
(* (hub/threads.rs:440-468, 588-604, 332-373, 754-888)                        *)
(* -------------------------------------------------------------------------- *)

\* Case A: in_turn => flush_outbox immediately (mid-turn steer, durable "sending").
SendMessageMidTurn(t) ==
    /\ writingThread = "none"
    /\ projectStatus = "Active"
    /\ ~IsLanding(t)
    /\ inTurn[t]
    /\ pendingTurns[t] < 2
    /\ writingThread' = t
    /\ outbox' = [outbox EXCEPT ![t] = 0]
    /\ msgStatus' = [msgStatus EXCEPT ![t] = "sending"]
    /\ UNCHANGED <<probesReady, projectStatus, state, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, hasChanges, mergeInFlight, cpPending, modelPaused>>

\* Case B2: ~in_turn, probes ready, model not paused, slot available, no pending checkpoint, prepared => flush_outbox immediately.
SendMessagePrepared(t) ==
    /\ writingThread = "none"
    /\ probesReady
    /\ projectStatus = "Active"
    /\ ~IsLanding(t)
    /\ ~inTurn[t]
    /\ ~modelPaused[t]
    /\ ~cpPending[t]
    /\ HasSlotFor(t)
    /\ ~preparing[t]
    /\ prepared[t]
    /\ writingThread' = t
    /\ outbox' = [outbox EXCEPT ![t] = 0]
    /\ msgStatus' = [msgStatus EXCEPT ![t] = "sending"]
    /\ state' = [state EXCEPT ![t] = IF @ = "Resolved" THEN "Idle" ELSE @]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, hasChanges, mergeInFlight, cpPending, modelPaused>>

\* Case B3: ~in_turn, probes ready, model not paused, slot available, no pending checkpoint, not prepared => begin() spawns prepare()
\* and ensures disk state is Queued while preparing so a crash mid-prep resumes cleanly.
SendMessageNeedsPrep(t) ==
    /\ writingThread = "none"
    /\ probesReady
    /\ projectStatus = "Active"
    /\ ~IsLanding(t)
    /\ ~inTurn[t]
    /\ ~modelPaused[t]
    /\ ~cpPending[t]
    /\ HasSlotFor(t)
    /\ ~preparing[t]
    /\ ~prepared[t]
    /\ outbox' = [outbox EXCEPT ![t] = 1]
    /\ msgStatus' = [msgStatus EXCEPT ![t] = "pending"]
    /\ preparing' = [preparing EXCEPT ![t] = TRUE]
    \* begin(): re-adopts a prepare() still in flight (Hub::prep_inflight).
    /\ prepInFlight' = [prepInFlight EXCEPT ![t] = IF @ > 0 THEN @ ELSE 1]
    /\ state' = [state EXCEPT ![t] = "Queued"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, inTurn, pendingTurns,
                   hasChanges, mergeInFlight, cpPending, modelPaused, writingThread>>

\* Case C: ~in_turn, probes not ready or model paused or no slot available or checkpoint pending => Queued, stays in outbox.
SendMessageQueued(t) ==
    /\ writingThread = "none"
    /\ projectStatus = "Active"
    /\ ~IsLanding(t)
    /\ ~inTurn[t]
    /\ (~probesReady \/ modelPaused[t] \/ ~HasSlotFor(t) \/ cpPending[t])
    /\ outbox[t] = 0
    /\ outbox' = [outbox EXCEPT ![t] = 1]
    /\ msgStatus' = [msgStatus EXCEPT ![t] = "pending"]
    /\ state' = [state EXCEPT ![t] = "Queued"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, hasChanges, mergeInFlight, cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Hub::flush_outbox completion (hub/threads.rs:815-880)                      *)
(* -------------------------------------------------------------------------- *)

CompleteSend(t) ==
    /\ writingThread = t
    /\ writingThread' = "none"
    /\ msgStatus' = [msgStatus EXCEPT ![t] = "settled"]
    /\ inTurn' = [inTurn EXCEPT ![t] = TRUE]
    \* pi folds a message sent mid-turn into the running turn: only a send while idle owes a turn.
    \* The hub's in_turn can lag the session's: the turn may have settled with its TurnEnded
    \* still on its way, or pi may read the steer only after the run settled (a
    \* `disposition: "started"` reply, MessageTaken { mid_turn: false }). Then the send starts a
    \* run of its own and owes a turn (Session::send returns Sent::Started, or MessageTaken adds
    \* it; the model counts it at the send).
    /\ \E folded \in BOOLEAN :
        pendingTurns' = [pendingTurns EXCEPT ![t] = IF inTurn[t] /\ folded THEN @ ELSE IF @ < 2 THEN @ + 1 ELSE 2]
    /\ state' = [state EXCEPT ![t] = "Working"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   outbox, hasChanges, mergeInFlight, cpPending, modelPaused>>

(* -------------------------------------------------------------------------- *)
(* Hub::on_prepared (hub/threads.rs:375-434)                                  *)
(* -------------------------------------------------------------------------- *)

PreparedOk(t) ==
    /\ writingThread = "none"
    /\ prepInFlight[t] > 0
    /\ prepInFlight' = [prepInFlight EXCEPT ![t] = @ - 1]
    /\ preparing' = [preparing EXCEPT ![t] = FALSE]
    /\ prepared' = [prepared EXCEPT ![t] = TRUE]
    /\ IF preparing[t] /\ projectStatus = "Active" /\ outbox[t] > 0
       THEN /\ writingThread' = t
            /\ outbox' = [outbox EXCEPT ![t] = 0]
            /\ msgStatus' = [msgStatus EXCEPT ![t] = "sending"]
            /\ UNCHANGED <<state, awaitingAnswer>>
       ELSE IF ~(preparing[t] /\ projectStatus = "Active")
       THEN /\ state' = [state EXCEPT ![t] = "Queued"]
            /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
            /\ UNCHANGED <<writingThread, outbox, msgStatus>>
       ELSE UNCHANGED <<writingThread, outbox, msgStatus, state, awaitingAnswer>>
    /\ UNCHANGED <<probesReady, projectStatus, inTurn, pendingTurns, hasChanges, mergeInFlight, cpPending, modelPaused>>

PreparedErr(t) ==
    /\ writingThread = "none"
    /\ prepInFlight[t] > 0
    /\ prepInFlight' = [prepInFlight EXCEPT ![t] = @ - 1]
    /\ preparing' = [preparing EXCEPT ![t] = FALSE]
    /\ IF preparing[t]
       THEN /\ state' = [state EXCEPT ![t] = "Failed"]
            /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
            \* fail_outbox: drains rt.outbox and marks unsent pending messages Delivery::Failed.
            /\ outbox' = [outbox EXCEPT ![t] = 0]
            /\ msgStatus' = [msgStatus EXCEPT ![t] = IF outbox[t] > 0 THEN "settled" ELSE @]
       ELSE UNCHANGED <<state, awaitingAnswer, outbox, msgStatus>>
    /\ UNCHANGED <<probesReady, projectStatus, prepared, inTurn, pendingTurns,
                   hasChanges, mergeInFlight, cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Worker agent events (hub/threads.rs:1496-2195, maint.rs:193-258)           *)
(* -------------------------------------------------------------------------- *)

TurnStartedOwed(t) ==
    /\ writingThread = "none"
    /\ ~inTurn[t]
    /\ pendingTurns[t] > 0
    /\ inTurn' = [inTurn EXCEPT ![t] = TRUE]
    /\ state' = [state EXCEPT ![t] = "Working"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   pendingTurns, outbox, msgStatus, hasChanges,
                   mergeInFlight, cpPending, modelPaused, writingThread>>

(* Hub::after_turn / force_stop / tick gap-timeout outbox dispatch when a thread becomes idle *)
HasSlotAfterRelease(t) ==
    Cardinality({u \in Threads : u /= t /\ (HoldsLiveSlot(u) \/ HoldsAnswerSlot(u))}) < CAP

DispatchIdleOutbox(t, isIdle, newCpPending, isModelPaused, baseState, baseAwaiting) ==
    IF projectStatus = "Active" /\ isIdle /\ outbox[t] > 0 /\ ~IsLanding(t)
    THEN IF probesReady /\ HasSlotAfterRelease(t) /\ ~newCpPending /\ ~isModelPaused
         THEN /\ writingThread' = t
              /\ outbox' = [outbox EXCEPT ![t] = 0]
              /\ msgStatus' = [msgStatus EXCEPT ![t] = "sending"]
              /\ state' = [state EXCEPT ![t] = baseState]
              /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = baseAwaiting]
         ELSE /\ writingThread' = "none"
              /\ UNCHANGED <<outbox, msgStatus>>
              /\ state' = [state EXCEPT ![t] = "Queued"]
              /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    ELSE /\ writingThread' = "none"
         /\ UNCHANGED <<outbox, msgStatus>>
         /\ state' = [state EXCEPT ![t] = baseState]
         /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = baseAwaiting]

TurnEndedDone(t) ==
    LET newPending == IF pendingTurns[t] > 0 THEN pendingTurns[t] - 1 ELSE 0
    IN /\ writingThread = "none"
       /\ inTurn[t]
       /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
       /\ pendingTurns' = [pendingTurns EXCEPT ![t] = newPending]
       /\ hasChanges' = [hasChanges EXCEPT ![t] = TRUE]
       /\ cpPending' = [cpPending EXCEPT ![t] = TRUE]
       /\ modelPaused' = [modelPaused EXCEPT ![t] = FALSE]
       /\ DispatchIdleOutbox(t, newPending = 0, TRUE, FALSE, "ReadyForReview", FALSE)
       /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight, mergeInFlight>>

TurnEndedNeedsInput(t) ==
    LET newPending == IF pendingTurns[t] > 0 THEN pendingTurns[t] - 1 ELSE 0
    IN /\ writingThread = "none"
       /\ inTurn[t]
       /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
       /\ pendingTurns' = [pendingTurns EXCEPT ![t] = newPending]
       /\ cpPending' = [cpPending EXCEPT ![t] = TRUE]
       /\ DispatchIdleOutbox(t, newPending = 0, TRUE, modelPaused[t], "WaitingOnYou", TRUE)
       /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight, hasChanges, mergeInFlight, modelPaused>>

TurnEndedUsageLimit(t) ==
    LET newPending == IF pendingTurns[t] > 0 THEN pendingTurns[t] - 1 ELSE 0
    IN /\ writingThread = "none"
       /\ inTurn[t]
       /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
       /\ pendingTurns' = [pendingTurns EXCEPT ![t] = newPending]
       /\ cpPending' = [cpPending EXCEPT ![t] = TRUE]
       /\ DispatchIdleOutbox(t, newPending = 0, TRUE, modelPaused[t], "WaitingOnYou", FALSE)
       /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight, hasChanges, mergeInFlight, modelPaused>>

TurnEndedInterrupted(t) ==
    /\ writingThread = "none"
    /\ inTurn[t]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ pendingTurns' = [pendingTurns EXCEPT ![t] = 0]
    /\ cpPending' = [cpPending EXCEPT ![t] = TRUE]
    /\ DispatchIdleOutbox(t, TRUE, TRUE, modelPaused[t], "Stopped", FALSE)
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight, hasChanges, mergeInFlight, modelPaused>>

\* Hub::force_stop (hub/threads.rs:1053-1066), from stop_thread (a second Stop or a
\* failed interrupt write) or from tick (stop_deadline past STOP_GRACE): the
\* worker never answered the interrupt, so its process group is killed and Live
\* is removed. Unlike on_turn_ended, force_stop does not schedule a checkpoint,
\* so dispatch_outbox observes the existing cpPending[t].
ForceStop(t) ==
    /\ writingThread = "none"
    /\ inTurn[t]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ pendingTurns' = [pendingTurns EXCEPT ![t] = 0]
    /\ DispatchIdleOutbox(t, TRUE, cpPending[t], modelPaused[t], "Stopped", FALSE)
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   hasChanges, mergeInFlight, cpPending, modelPaused>>

\* Hub::force_stop_and_switch_thread_model (hub/threads.rs): user-requested force-stop
\* mid-turn that checkpoints the interrupted turn, switches model/effort, and queues resume.
ForceStopAndSwitch(t) ==
    /\ writingThread = "none"
    /\ projectStatus = "Active"
    /\ ~IsLanding(t)
    /\ ~awaitingAnswer[t]
    /\ state[t] /= "WaitingOnYou"
    /\ inTurn[t]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ pendingTurns' = [pendingTurns EXCEPT ![t] = 0]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ cpPending' = [cpPending EXCEPT ![t] = TRUE]
    /\ IF outbox[t] = 0
       THEN /\ writingThread' = "none"
            /\ outbox' = [outbox EXCEPT ![t] = 1]
            /\ msgStatus' = [msgStatus EXCEPT ![t] = "pending"]
            /\ state' = [state EXCEPT ![t] = "Queued"]
       ELSE DispatchIdleOutbox(t, TRUE, TRUE, modelPaused[t], "Stopped", FALSE)
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   hasChanges, mergeInFlight, modelPaused>>

\* Off-actor loom-checkpoint worker finishes a turn-end snapshot (Hub::apply_checkpoint_result).
CheckpointDone(t) ==
    /\ writingThread = "none"
    /\ cpPending[t]
    /\ cpPending' = [cpPending EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, state, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, outbox, msgStatus,
                   hasChanges, mergeInFlight, modelPaused, writingThread>>

\* Per-model provider-error backoff pause recorded / cleared (hub/transient.rs, hub/threads.rs, hub/routing.rs).
RecordModelBackoff(t) ==
    /\ writingThread = "none"
    /\ ~modelPaused[t]
    /\ modelPaused' = [modelPaused EXCEPT ![t] = TRUE]
    /\ UNCHANGED <<probesReady, projectStatus, state, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, outbox, msgStatus,
                   hasChanges, mergeInFlight, cpPending, writingThread>>

ClearModelBackoff(t) ==
    /\ writingThread = "none"
    /\ modelPaused[t]
    /\ modelPaused' = [modelPaused EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, state, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, awaitingAnswer, outbox, msgStatus,
                   hasChanges, mergeInFlight, cpPending, writingThread>>

GapTimeout(t) ==
    /\ writingThread = "none"
    /\ ~inTurn[t]
    /\ pendingTurns[t] > 0
    /\ pendingTurns' = [pendingTurns EXCEPT ![t] = 0]
    /\ DispatchIdleOutbox(t, TRUE, cpPending[t], modelPaused[t], state[t], awaitingAnswer[t])
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, hasChanges, mergeInFlight, cpPending, modelPaused>>

StopWaitingThread(t) ==
    /\ writingThread = "none"
    /\ HoldsAnswerSlot(t)
    /\ state' = [state EXCEPT ![t] = "Stopped"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, outbox, msgStatus, hasChanges,
                   mergeInFlight, cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Hub::merge and Hub::on_merged (hub/maint.rs:960-1074), and the merges that *)
(* go through GitHub: Hub::check_and_merge / on_merge_checked and             *)
(* Hub::merge_pr / on_pr_merged (hub/pr.rs). Each is one background job.      *)
(* -------------------------------------------------------------------------- *)

StartMerge(t) ==
    /\ writingThread = "none"
    \* One merge at a time per thread and per shared repository checkout (Hub::merges_in_flight).
    /\ ~IsLanding(t)
    /\ \A u \in Threads : mergeInFlight[u] = 0
    /\ hasChanges[t]
    \* Refuse working, preparing, owed-turn, queued, or pending-outbox threads.
    /\ state[t] /= "Working"
    /\ state[t] /= "Queued"
    /\ ~HoldsLiveSlot(t)
    /\ prepInFlight[t] = 0
    /\ outbox[t] = 0
    /\ state' = [state EXCEPT ![t] = "Landing"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ mergeInFlight' = [mergeInFlight EXCEPT ![t] = @ + 1]
    \* Hub::merge flushes any pending checkpoint for this thread before starting git::merge.
    /\ cpPending' = [cpPending EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, outbox, msgStatus, hasChanges, modelPaused, writingThread>>

MergeDone(t) ==
    /\ writingThread = "none"
    /\ mergeInFlight[t] > 0
    /\ mergeInFlight' = [mergeInFlight EXCEPT ![t] = @ - 1]
    /\ state' = [state EXCEPT ![t] = "Resolved"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ hasChanges' = [hasChanges EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, outbox, msgStatus, cpPending, modelPaused, writingThread>>

\* The merge ended without merging, and the thread goes back to review
\* (Ev::TurnCompleted with changes): the local merge could not start, GitHub could
\* not be asked or refused the merge, GitHub has an open PR Loom did not know, or a
\* merged PR lacks the branch's newest commits.
MergeBack(t) ==
    /\ writingThread = "none"
    /\ mergeInFlight[t] > 0
    /\ mergeInFlight' = [mergeInFlight EXCEPT ![t] = @ - 1]
    /\ state' = [state EXCEPT ![t] = "ReadyForReview"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, outbox, msgStatus, hasChanges, cpPending, modelPaused, writingThread>>

\* Local merge hit conflicts and was aborted (Hub::on_merged -> Ev::MergeConflict):
\* WaitingOnYou without holding an answer slot.
MergeConflict(t) ==
    /\ writingThread = "none"
    /\ mergeInFlight[t] > 0
    /\ mergeInFlight' = [mergeInFlight EXCEPT ![t] = @ - 1]
    /\ state' = [state EXCEPT ![t] = "WaitingOnYou"]
    /\ awaitingAnswer' = [awaitingAnswer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<probesReady, projectStatus, prepared, preparing, prepInFlight,
                   inTurn, pendingTurns, outbox, msgStatus, hasChanges, cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Hub::pause / Hub::resume (hub/maint.rs:637-743)                            *)
(* -------------------------------------------------------------------------- *)

PauseProject ==
    /\ writingThread = "none"
    /\ projectStatus = "Active"
    /\ projectStatus' = "Paused"
    /\ state' = [t \in Threads |->
            IF preparing[t] /\ ~inTurn[t] /\ pendingTurns[t] = 0 THEN "Queued"
            ELSE IF inTurn[t] \/ pendingTurns[t] > 0 THEN "Stopped"
            ELSE state[t]]
    /\ awaitingAnswer' = [t \in Threads |->
            IF preparing[t] \/ inTurn[t] \/ pendingTurns[t] > 0 THEN FALSE
            ELSE awaitingAnswer[t]]
    \* halt_project demotes undelivered outbox messages on halted turns to rt.held (Delivery::Queued).
    /\ outbox' = [t \in Threads |->
            IF ~(preparing[t] /\ ~inTurn[t] /\ pendingTurns[t] = 0) /\ (inTurn[t] \/ pendingTurns[t] > 0) THEN 0
            ELSE outbox[t]]
    /\ msgStatus' = [t \in Threads |->
            IF ~(preparing[t] /\ ~inTurn[t] /\ pendingTurns[t] = 0) /\ (inTurn[t] \/ pendingTurns[t] > 0) /\ outbox[t] > 0 THEN "settled"
            ELSE msgStatus[t]]
    \* halt_project queues a turn checkpoint for every halted active turn (self.stopping is false on pause).
    /\ cpPending' = [t \in Threads |->
            IF ~(preparing[t] /\ ~inTurn[t] /\ pendingTurns[t] = 0) /\ (inTurn[t] \/ pendingTurns[t] > 0) THEN TRUE
            ELSE cpPending[t]]
    /\ inTurn' = [t \in Threads |-> FALSE]
    /\ preparing' = [t \in Threads |-> FALSE]
    /\ pendingTurns' = [t \in Threads |-> 0]
    /\ UNCHANGED <<probesReady, prepared, prepInFlight, hasChanges, mergeInFlight, modelPaused, writingThread>>

ResumeProject ==
    /\ writingThread = "none"
    /\ projectStatus = "Paused"
    /\ projectStatus' = "Active"
    /\ UNCHANGED <<probesReady, state, prepared, preparing, prepInFlight, inTurn, pendingTurns,
                   awaitingAnswer, outbox, msgStatus, hasChanges, mergeInFlight,
                   cpPending, modelPaused, writingThread>>

(* -------------------------------------------------------------------------- *)
(* Crash + Hub::apply_recovery / halt_in_flight_thread (hub/maint.rs:442-553) *)
(* -------------------------------------------------------------------------- *)

CrashAndRecover ==
    /\ probesReady' = FALSE
    /\ writingThread' = "none"
    /\ inTurn' = [t \in Threads |-> FALSE]
    /\ preparing' = [t \in Threads |-> FALSE]
    /\ prepInFlight' = [t \in Threads |-> 0]
    /\ pendingTurns' = [t \in Threads |-> 0]
    /\ awaitingAnswer' = [t \in Threads |-> FALSE]
    /\ mergeInFlight' = [t \in Threads |-> 0]
    \* halt_in_flight_thread queues a turn checkpoint on prepared halted threads.
    /\ cpPending' = [t \in Threads |->
            IF prepared[t] /\ (state[t] \in {"Working", "Landing"}
                               \/ (state[t] = "Queued" /\ msgStatus[t] /= "pending")
                               \/ msgStatus[t] = "sending")
            THEN TRUE
            ELSE FALSE]
    /\ state' = [t \in Threads |->
            IF state[t] = "Queued" /\ msgStatus[t] = "pending" THEN "Queued"
            ELSE IF state[t] \in {"Working", "Landing", "Queued"} \/ msgStatus[t] = "sending" THEN "Stopped"
            ELSE state[t]]
    /\ outbox' = [t \in Threads |->
            IF state[t] = "Queued" /\ msgStatus[t] = "pending" THEN 1
            ELSE 0]
    /\ msgStatus' = [t \in Threads |->
            IF state[t] = "Queued" /\ msgStatus[t] = "pending" THEN "pending"
            ELSE IF (state[t] \in {"Working", "Landing", "Queued"} /\ msgStatus[t] \in {"pending", "sending"})
                    \/ msgStatus[t] = "sending" THEN "settled"
            ELSE msgStatus[t]]
    /\ UNCHANGED <<projectStatus, prepared, hasChanges, modelPaused>>

Next ==
    \/ ProbesDone
    \/ \E t \in Threads :
        \/ StartQueued(t)
        \/ SendMessageMidTurn(t)
        \/ SendMessagePrepared(t)
        \/ SendMessageNeedsPrep(t)
        \/ SendMessageQueued(t)
        \/ CompleteSend(t)
        \/ PreparedOk(t)
        \/ PreparedErr(t)
        \/ TurnStartedOwed(t)
        \/ TurnEndedDone(t)
        \/ TurnEndedNeedsInput(t)
        \/ TurnEndedUsageLimit(t)
        \/ TurnEndedInterrupted(t)
        \/ ForceStop(t)
        \/ ForceStopAndSwitch(t)
        \/ CheckpointDone(t)
        \/ RecordModelBackoff(t)
        \/ ClearModelBackoff(t)
        \/ GapTimeout(t)
        \/ StopWaitingThread(t)
        \/ StartMerge(t)
        \/ MergeDone(t)
        \/ MergeBack(t)
        \/ MergeConflict(t)
    \/ PauseProject
    \/ ResumeProject
    \/ CrashAndRecover

Spec == Init /\ [][Next]_vars

(* ========================================================================== *)
(* Safety Invariants                                                          *)
(* ========================================================================== *)

\* 1. Worker slots never exceed the project cap.
SlotCeiling == SlotsTaken <= CAP

\* 2. No thread ever has two concurrent worktree prepare() threads in flight.
NoConcurrentPrep == \A t \in Threads : prepInFlight[t] <= 1

\* 3. No thread ever has two concurrent git::merge operations in flight.
NoConcurrentMerge == \A t \in Threads : mergeInFlight[t] <= 1

\* 3b. At most one merge job runs at a time against the shared repository checkout.
NoConcurrentRepoMerge == Cardinality({t \in Threads : mergeInFlight[t] > 0}) <= 1

\* 4. No worker turn or worktree prep runs on a thread while git::merge is in flight.
NoWorkDuringMerge ==
    \A t \in Threads : mergeInFlight[t] > 0 => (~inTurn[t] /\ ~preparing[t])

\* 5. No worker turn, prep, or owed turn runs while the project is paused.
NoPausedWorker ==
    projectStatus = "Paused" =>
        \A t \in Threads : ~inTurn[t] /\ ~preparing[t] /\ pendingTurns[t] = 0

\* 6. On an active project, a pending outbox message is never stranded on a non-queued idle thread.
NoStrandedOutbox ==
    (projectStatus = "Active" /\ writingThread = "none") =>
        \A t \in Threads : outbox[t] > 0 => (HoldsLiveSlot(t) \/ state[t] = "Queued")

\* 6b. Even excluding Failed threads (from workspace prep error), an outbox message is never stranded.
NoStrandedOutboxHealthy ==
    (projectStatus = "Active" /\ writingThread = "none") =>
        \A t \in Threads :
            (outbox[t] > 0 /\ state[t] /= "Failed") => (HoldsLiveSlot(t) \/ state[t] = "Queued")

\* 7. Outside an active write step, no message is left stuck in "sending".
NoUnreconciledSending ==
    writingThread = "none" => \A t \in Threads : msgStatus[t] /= "sending"

=============================================================================
