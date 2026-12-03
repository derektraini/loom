--------------------------- MODULE LoomHubProtocol ---------------------------
(***************************************************************************)
(* The worker-slot, outbox, preparation, merge, pause and crash-recovery   *)
(* protocol of Loom's hub, as implemented in                               *)
(*   crates/loom-core/src/hub/{threads,maint,mod}.rs, thread_fsm.rs and    *)
(*   fanout.rs (the slot ceiling).                                         *)
(*                                                                         *)
(* The hub is one thread: every action below is one hub step, run to the   *)
(* end before the next, except that the app can die between any two of    *)
(* them (Crash). The one place the code relies on a crash landing inside a *)
(* step is `flush_outbox`, which writes "sending" durably before the write *)
(* to the worker; that step is split in two (the mark, then FlushWrite)    *)
(* and only Crash may run in between.                                      *)
(*                                                                         *)
(* Background work runs on other threads and reports back through the hub  *)
(* channel: a worktree `prepare()` (PrepDone), a `git::merge` (MergeDone)  *)
(* and the worker process itself (TurnStart, TurnEnd, Exited).             *)
(*                                                                         *)
(* Known bugs are modelled as the code has them; each fix is switched on   *)
(* by putting its id in FIXED, so one spec checks the code before and      *)
(* after a fix. SKILL.md lists them and how to run each.                   *)
(***************************************************************************)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS
    Threads,        \* model values, symmetric
    CAP,            \* worker slots (the project's parallel cap)
    MaxMsgs,        \* messages the user may send in one behaviour
    MaxCrashes,     \* app crashes in one behaviour
    FIXED,          \* subset of {"B1","B2","B3","B4","B5","B6","AnswerSlot","ForceStop"}
    SeparateTurns   \* TRUE: claude runs a mid-turn message as its own turn

States == {"Idle", "Queued", "Working", "WaitingOnYou", "ReadyForReview",
           "Landing", "Stopped", "Failed", "Resolved"}

VARIABLES
    st,         \* thread.json `state` (persisted)
    prepped,    \* thread.json `prepared`: the worktree exists (persisted)
    pend,       \* transcript messages with status "pending" (persisted)
    sending,    \* transcript messages with status "sending" (persisted)
    paused,     \* the project is Paused (persisted)
    live,       \* a `Live` entry exists
    prep,       \* `Live.preparing`
    session,    \* `Live.session` is Some: a worker process is running
    inTurn,     \* `Live.in_turn`
    owed,       \* `Live.pending_turns`
    answer,     \* holds its slot while waiting for the user's answer (AnswerSlot)
    stopReq,    \* Stop was pressed; the interrupt is unanswered
    outbox,     \* `ThreadRt.outbox` length (memory only)
    midSend,    \* inside flush_outbox, between "sending" and the write
    prepIF,     \* prepare() threads running
    mergeIF,    \* git::merge threads running
    crashed,    \* the app died; recover_project has not run yet
    crashes,
    sent        \* messages sent so far

vars == <<st, prepped, pend, sending, paused, live, prep, session, inTurn, owed,
          answer, stopReq, outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

Fixed(b) == b \in FIXED

TypeOK ==
    /\ st \in [Threads -> States]
    /\ prepped \in [Threads -> BOOLEAN]
    /\ pend \in [Threads -> 0..MaxMsgs]
    /\ sending \in [Threads -> 0..MaxMsgs]
    /\ paused \in BOOLEAN
    /\ live \in [Threads -> BOOLEAN]
    /\ prep \in [Threads -> BOOLEAN]
    /\ session \in [Threads -> BOOLEAN]
    /\ inTurn \in [Threads -> BOOLEAN]
    /\ owed \in [Threads -> 0..MaxMsgs]
    /\ answer \in [Threads -> BOOLEAN]
    /\ stopReq \in [Threads -> BOOLEAN]
    /\ outbox \in [Threads -> 0..MaxMsgs]
    /\ midSend \in [Threads -> BOOLEAN]
    /\ prepIF \in [Threads -> 0..2]
    /\ mergeIF \in [Threads -> 0..2]
    /\ crashed \in BOOLEAN
    /\ crashes \in 0..MaxCrashes
    /\ sent \in 0..MaxMsgs

-----------------------------------------------------------------------------
(* Slots: `Live::holds_slot` (+ the answer slot) and `Hub::has_slot_for`. *)

HoldsSlot(t) == (live[t] /\ (inTurn[t] \/ prep[t] \/ owed[t] > 0)) \/ answer[t]
Holders == {t \in Threads : HoldsSlot(t)}

\* B6: `running_in` counts the thread's own slot, so a thread between two owed turns
\* (`!in_turn && pending_turns > 0`) at the cap is told there is no slot for it.
HasSlotFor(t) ==
    IF Fixed("B6") THEN Cardinality(Holders \ {t}) < CAP ELSE Cardinality(Holders) < CAP

\* Nothing else runs on the hub while it is between "sending" and the write.
HubFree == ~crashed /\ \A t \in Threads : ~midSend[t]

\* `begin` may start a prepare(). B2 (fixed): a prepare() a pause drained still counts.
CanPrepare(t) == (Fixed("B2") => prepIF[t] = 0) /\ prepIF[t] < 2

-----------------------------------------------------------------------------
(* `dispatch_outbox` for a thread whose outbox holds `ob` messages (after the *)
(* new one was added) and whose state would be `s0`. Defines outbox', pend',  *)
(* sending', midSend', live', prep', session', prepIF', st'.                  *)

Dispatch(t, ob, pd, s0) ==
    LET flush ==   \* flush_outbox: (spawn and) mark the first message "sending"
            /\ outbox' = [outbox EXCEPT ![t] = ob - 1]
            /\ pend' = [pend EXCEPT ![t] = pd - 1]
            /\ sending' = [sending EXCEPT ![t] = @ + 1]
            /\ midSend' = [midSend EXCEPT ![t] = TRUE]
            /\ live' = [live EXCEPT ![t] = TRUE]
            /\ session' = [session EXCEPT ![t] = TRUE]
            /\ st' = [st EXCEPT ![t] = s0]
            /\ UNCHANGED <<prep, prepIF>>
        wait(s) ==
            /\ outbox' = [outbox EXCEPT ![t] = ob]
            /\ pend' = [pend EXCEPT ![t] = pd]
            /\ st' = [st EXCEPT ![t] = s]
            /\ UNCHANGED <<sending, midSend, live, prep, session, prepIF>>
    IN
    IF live[t] /\ inTurn[t] THEN flush                    \* steer: no extra slot
    ELSE IF ~(HasSlotFor(t) \/ answer[t]) THEN wait("Queued")   \* Ev::Enqueued
    ELSE IF live[t] /\ prep[t] THEN wait(s0)              \* waits for its prepare()
    ELSE IF prepped[t] THEN flush
    ELSE IF CanPrepare(t) THEN
        /\ outbox' = [outbox EXCEPT ![t] = ob]
        /\ pend' = [pend EXCEPT ![t] = pd]
        /\ live' = [live EXCEPT ![t] = TRUE]
        /\ prep' = [prep EXCEPT ![t] = TRUE]
        /\ prepIF' = [prepIF EXCEPT ![t] = @ + 1]
        /\ st' = [st EXCEPT ![t] = s0]
        /\ UNCHANGED <<sending, midSend, session>>
    ELSE wait("Queued")

-----------------------------------------------------------------------------

Init ==
    /\ st = [t \in Threads |-> "Idle"]
    /\ prepped = [t \in Threads |-> FALSE]
    /\ pend = [t \in Threads |-> 0]
    /\ sending = [t \in Threads |-> 0]
    /\ paused = FALSE
    /\ live = [t \in Threads |-> FALSE]
    /\ prep = [t \in Threads |-> FALSE]
    /\ session = [t \in Threads |-> FALSE]
    /\ inTurn = [t \in Threads |-> FALSE]
    /\ owed = [t \in Threads |-> 0]
    /\ answer = [t \in Threads |-> FALSE]
    /\ stopReq = [t \in Threads |-> FALSE]
    /\ outbox = [t \in Threads |-> 0]
    /\ midSend = [t \in Threads |-> FALSE]
    /\ prepIF = [t \in Threads |-> 0]
    /\ mergeIF = [t \in Threads |-> 0]
    /\ crashed = FALSE
    /\ crashes = 0
    /\ sent = 0

(* `send_to_thread`: persist as pending, then dispatch. *)
UserSend(t) ==
    /\ HubFree /\ ~paused /\ sent < MaxMsgs
    /\ Fixed("B5") => st[t] # "Landing"           \* B5: no turn may start during a merge
    /\ sent' = sent + 1
    /\ answer' = [answer EXCEPT ![t] = FALSE]       \* the answer's turn now holds the slot
    /\ Dispatch(t, outbox[t] + 1, pend[t] + 1, IF st[t] = "Resolved" THEN "Idle" ELSE st[t])
    /\ UNCHANGED <<prepped, paused, inTurn, owed, stopReq, mergeIF, crashed, crashes>>

(* The second half of flush_outbox: the write to the worker, and the loop. *)
FlushWrite(t) ==
    /\ ~crashed /\ midSend[t]
    /\ \/ \* Written. One more turn is owed unless folded into the running one.
          /\ owed' = [owed EXCEPT ![t] = IF ~inTurn[t] \/ SeparateTurns THEN @ + 1 ELSE @]
          /\ inTurn' = [inTurn EXCEPT ![t] = TRUE]
          /\ st' = [st EXCEPT ![t] = "Working"]                     \* Ev::TurnStarted
          /\ IF outbox[t] > 0
             THEN \* the next message is marked "sending" in the same loop
                  /\ outbox' = [outbox EXCEPT ![t] = @ - 1]
                  /\ pend' = [pend EXCEPT ![t] = @ - 1]
                  /\ UNCHANGED <<sending, midSend>>
             ELSE /\ sending' = [sending EXCEPT ![t] = @ - 1]
                  /\ midSend' = [midSend EXCEPT ![t] = FALSE]
                  /\ UNCHANGED <<outbox, pend>>
       \/ \* The write failed: marked "uncertain", never re-sent; the loop breaks.
          /\ sending' = [sending EXCEPT ![t] = @ - 1]
          /\ st' = [st EXCEPT ![t] = "Failed"]                      \* Ev::TurnError
          /\ midSend' = [midSend EXCEPT ![t] = FALSE]
          \* B1 (fixed): what is left in the outbox is marked failed with it.
          /\ IF Fixed("B1")
             THEN /\ outbox' = [outbox EXCEPT ![t] = 0]
                  /\ pend' = [pend EXCEPT ![t] = @ - outbox[t]]
             ELSE UNCHANGED <<outbox, pend>>
          /\ UNCHANGED <<owed, inTurn>>
    /\ UNCHANGED <<prepped, paused, live, prep, session, answer, stopReq, prepIF, mergeIF,
                   crashed, crashes, sent>>

(* `on_prepared`: the worktree prepare() finished (or failed). *)
PrepDone(t) ==
    /\ HubFree /\ prepIF[t] > 0
    /\ prepIF' = [prepIF EXCEPT ![t] = @ - 1]
    /\ LET wanted == live[t] /\ prep[t]       \* fenced: a pause drained the Live
       IN
       \/ \* Ok
          /\ prepped' = [prepped EXCEPT ![t] = TRUE]
          /\ IF wanted /\ ~paused /\ outbox[t] > 0
             THEN \* flush_outbox
                  /\ prep' = [prep EXCEPT ![t] = FALSE]
                  /\ outbox' = [outbox EXCEPT ![t] = @ - 1]
                  /\ pend' = [pend EXCEPT ![t] = @ - 1]
                  /\ sending' = [sending EXCEPT ![t] = @ + 1]
                  /\ midSend' = [midSend EXCEPT ![t] = TRUE]
                  /\ session' = [session EXCEPT ![t] = TRUE]
                  /\ UNCHANGED <<live, st>>
             ELSE IF wanted /\ ~paused
             THEN \* nothing to send
                  /\ prep' = [prep EXCEPT ![t] = FALSE]
                  /\ UNCHANGED <<live, st, outbox, pend, sending, midSend, session>>
             ELSE \* Not wanted any more: drop an empty Live, stay queued.
                  /\ prep' = [prep EXCEPT ![t] = FALSE]
                  /\ live' = [live EXCEPT ![t] = IF session[t] THEN @ ELSE FALSE]
                  /\ st' = [st EXCEPT ![t] = "Queued"]
                  /\ UNCHANGED <<outbox, pend, sending, midSend, session>>
       \/ \* Err
          /\ prep' = [prep EXCEPT ![t] = FALSE]
          /\ live' = [live EXCEPT ![t] = IF session[t] THEN @ ELSE FALSE]
          /\ st' = [st EXCEPT ![t] = IF wanted THEN "Failed" ELSE @]
          \* B1 (fixed): Failed drains the outbox and marks its messages failed.
          /\ IF wanted /\ Fixed("B1")
             THEN /\ outbox' = [outbox EXCEPT ![t] = 0]
                  /\ pend' = [pend EXCEPT ![t] = @ - outbox[t]]
             ELSE UNCHANGED <<outbox, pend>>
          /\ UNCHANGED <<prepped, sending, midSend, session>>
    /\ UNCHANGED <<paused, inTurn, owed, answer, stopReq, mergeIF, crashed, crashes, sent>>

(* `start_queued`: a queued thread with messages takes a free slot. The code runs *)
(* it after most hub steps; here it may run at any hub step, which only adds      *)
(* interleavings the code also allows.                                            *)
StartQueued(t) ==
    /\ HubFree /\ ~paused
    /\ st[t] = "Queued" /\ outbox[t] > 0 /\ ~HoldsSlot(t) /\ HasSlotFor(t)
    /\ ~(live[t] /\ prep[t])
    /\ (prepped[t] \/ CanPrepare(t))
    /\ Dispatch(t, outbox[t], pend[t], "Queued")
    /\ UNCHANGED <<prepped, paused, inTurn, owed, answer, stopReq, mergeIF, crashed, crashes, sent>>

-----------------------------------------------------------------------------
(* The worker process. *)

(* A message that arrived mid-turn starts its own turn after the first ended. *)
TurnStart(t) ==
    /\ HubFree /\ session[t] /\ ~inTurn[t] /\ owed[t] > 0
    /\ inTurn' = [inTurn EXCEPT ![t] = TRUE]
    /\ st' = [st EXCEPT ![t] = "Working"]
    /\ UNCHANGED <<prepped, pend, sending, paused, live, prep, session, owed, answer, stopReq,
                   outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

(* AgentEvent::TurnEnded, then on_turn_ended. *)
TurnEnd(t) ==
    /\ HubFree /\ session[t] /\ inTurn[t]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ stopReq' = [stopReq EXCEPT ![t] = FALSE]
    /\ \E how \in {"done", "changes", "needs", "interrupted", "error"} :
          /\ how = "interrupted" => stopReq[t]
          /\ owed' = [owed EXCEPT ![t] = IF how = "interrupted" \/ @ = 0 THEN 0 ELSE @ - 1]
          /\ st' = [st EXCEPT ![t] =
                CASE how = "done" -> "Idle"
                  [] how = "changes" -> "ReadyForReview"
                  [] how = "needs" -> "WaitingOnYou"
                  [] how = "interrupted" -> "Stopped"
                  [] how = "error" -> "Failed"]
          \* AnswerSlot: waiting on the user keeps the slot (if no other turn is owed).
          /\ answer' = [answer EXCEPT ![t] = Fixed("AnswerSlot") /\ how = "needs" /\ owed[t] = 1]
    /\ UNCHANGED <<prepped, pend, sending, paused, live, prep, session, outbox, midSend,
                   prepIF, mergeIF, crashed, crashes, sent>>

(* The 30 s tick gives up on an owed turn that never started. *)
GapExpire(t) ==
    /\ HubFree /\ live[t] /\ ~inTurn[t] /\ owed[t] > 0
    /\ owed' = [owed EXCEPT ![t] = 0]
    /\ UNCHANGED <<st, prepped, pend, sending, paused, live, prep, session, inTurn, answer,
                   stopReq, outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

(* AgentEvent::Exited: the process died. The Live goes. *)
Exited(t) ==
    /\ HubFree /\ session[t]
    /\ live' = [live EXCEPT ![t] = FALSE]
    /\ session' = [session EXCEPT ![t] = FALSE]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ owed' = [owed EXCEPT ![t] = 0]
    /\ prep' = [prep EXCEPT ![t] = FALSE]
    /\ stopReq' = [stopReq EXCEPT ![t] = FALSE]
    /\ st' = [st EXCEPT ![t] = IF inTurn[t] THEN "Failed" ELSE @]   \* Ev::Lost
    /\ UNCHANGED <<prepped, pend, sending, paused, answer, outbox, midSend, prepIF, mergeIF,
                   crashed, crashes, sent>>

-----------------------------------------------------------------------------
(* The user. *)

(* Stop: the protocol interrupt. The turn ends Interrupted when the worker answers. *)
Stop(t) ==
    /\ HubFree /\ live[t] /\ inTurn[t] /\ ~stopReq[t]
    /\ stopReq' = [stopReq EXCEPT ![t] = TRUE]
    /\ UNCHANGED <<st, prepped, pend, sending, paused, live, prep, session, inTurn, owed, answer,
                   outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

(* ForceStop: the 5 s deadline after an unanswered interrupt (or a second Stop) kills *)
(* the worker's process group and the thread is Stopped.                            *)
ForceStop(t) ==
    /\ Fixed("ForceStop")
    /\ HubFree /\ stopReq[t] /\ session[t]
    /\ live' = [live EXCEPT ![t] = FALSE]
    /\ session' = [session EXCEPT ![t] = FALSE]
    /\ inTurn' = [inTurn EXCEPT ![t] = FALSE]
    /\ owed' = [owed EXCEPT ![t] = 0]
    /\ stopReq' = [stopReq EXCEPT ![t] = FALSE]
    /\ answer' = [answer EXCEPT ![t] = FALSE]
    /\ st' = [st EXCEPT ![t] = "Stopped"]
    /\ UNCHANGED <<prepped, pend, sending, paused, prep, outbox, midSend, prepIF, mergeIF,
                   crashed, crashes, sent>>

(* Resolve: the user marks the thread done. It gives back an answer slot. *)
Resolve(t) ==
    /\ HubFree /\ st[t] \in {"Idle", "ReadyForReview", "WaitingOnYou", "Stopped", "Failed"}
    /\ ~(live[t] /\ inTurn[t])
    /\ st' = [st EXCEPT ![t] = "Resolved"]
    /\ answer' = [answer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<prepped, pend, sending, paused, live, prep, session, inTurn, owed, stopReq,
                   outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

(* `Hub::merge`: Merge pressed. Runs git::merge off the hub. *)
Merge(t) ==
    /\ HubFree /\ prepped[t] /\ mergeIF[t] < 2
    /\ ~(live[t] /\ inTurn[t])                                \* "still working"
    /\ Fixed("B4") => st[t] # "Landing"                       \* B4: one merge at a time
    /\ Fixed("B6") => (outbox[t] = 0 /\ ~HoldsSlot(t) /\ prepIF[t] = 0)  \* B6: nothing waiting or starting
    /\ st[t] \in {"Idle", "ReadyForReview", "WaitingOnYou", "Stopped", "Failed", "Queued", "Landing"}
    /\ st' = [st EXCEPT ![t] = "Landing"]                     \* Ev::MergeStarted
    /\ mergeIF' = [mergeIF EXCEPT ![t] = @ + 1]
    /\ answer' = [answer EXCEPT ![t] = FALSE]
    /\ UNCHANGED <<prepped, pend, sending, paused, live, prep, session, inTurn, owed, stopReq,
                   outbox, midSend, prepIF, crashed, crashes, sent>>

(* `on_merged` *)
MergeDone(t) ==
    /\ HubFree /\ mergeIF[t] > 0
    /\ mergeIF' = [mergeIF EXCEPT ![t] = @ - 1]
    /\ \E r \in {"Resolved", "WaitingOnYou", "ReadyForReview"} : st' = [st EXCEPT ![t] = r]
    /\ UNCHANGED <<prepped, pend, sending, paused, live, prep, session, inTurn, owed, answer,
                   stopReq, outbox, midSend, prepIF, crashed, crashes, sent>>

(* Pause: `halt_project` drains every Live synchronously. A prepare() thread cannot *)
(* be cancelled; it keeps running and reports later (fenced by `preparing`).       *)
Pause ==
    /\ HubFree /\ ~paused
    /\ paused' = TRUE
    /\ st' = [t \in Threads |->
                IF live[t] /\ prep[t] /\ ~session[t] THEN "Queued"
                ELSE IF live[t] /\ (inTurn[t] \/ owed[t] > 0) THEN "Stopped"
                ELSE st[t]]
    /\ live' = [t \in Threads |-> FALSE]
    /\ prep' = [t \in Threads |-> FALSE]
    /\ session' = [t \in Threads |-> FALSE]
    /\ inTurn' = [t \in Threads |-> FALSE]
    /\ owed' = [t \in Threads |-> 0]
    /\ stopReq' = [t \in Threads |-> FALSE]
    /\ answer' = [t \in Threads |-> FALSE]
    /\ UNCHANGED <<prepped, pend, sending, outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

Resume ==
    /\ HubFree /\ paused
    /\ paused' = FALSE
    /\ UNCHANGED <<st, prepped, pend, sending, live, prep, session, inTurn, owed, answer, stopReq,
                   outbox, midSend, prepIF, mergeIF, crashed, crashes, sent>>

-----------------------------------------------------------------------------
(* The app dies at any step boundary (or between "sending" and the write).   *)
(* Memory and every background thread go; the files stay.                    *)
Crash ==
    /\ ~crashed /\ crashes < MaxCrashes
    /\ crashed' = TRUE
    /\ crashes' = crashes + 1
    /\ live' = [t \in Threads |-> FALSE]
    /\ prep' = [t \in Threads |-> FALSE]
    /\ session' = [t \in Threads |-> FALSE]
    /\ inTurn' = [t \in Threads |-> FALSE]
    /\ owed' = [t \in Threads |-> 0]
    /\ answer' = [t \in Threads |-> FALSE]
    /\ stopReq' = [t \in Threads |-> FALSE]
    /\ outbox' = [t \in Threads |-> 0]
    /\ midSend' = [t \in Threads |-> FALSE]
    /\ prepIF' = [t \in Threads |-> 0]
    /\ mergeIF' = [t \in Threads |-> 0]
    /\ UNCHANGED <<st, prepped, pend, sending, paused, sent>>

(* `recover_project` at the next launch. Nothing uncertain is replayed. *)
Recover ==
    /\ crashed
    /\ crashed' = FALSE
    /\ LET certainQueued(t) == st[t] = "Queued" /\ sending[t] = 0 /\ pend[t] > 0
           inFlight(t) == st[t] \in {"Working", "Landing", "Queued"} /\ ~certainQueued(t)
           \* B3: only Working/Landing/Queued reconcile "sending"; a crash during a
           \* follow-up to any other state leaves it "sending" for ever.
           reconcile(t) == inFlight(t) \/ (Fixed("B3") /\ (sending[t] > 0 \/ pend[t] > 0))
       IN
       /\ outbox' = [t \in Threads |-> IF certainQueued(t) THEN pend[t] ELSE 0]
       /\ pend' = [t \in Threads |-> IF certainQueued(t) THEN pend[t]
                                     ELSE IF reconcile(t) THEN 0 ELSE pend[t]]
       /\ sending' = [t \in Threads |-> IF reconcile(t) THEN 0 ELSE sending[t]]
       /\ st' = [t \in Threads |-> IF inFlight(t) THEN "Stopped" ELSE st[t]]   \* Ev::Halted
    /\ UNCHANGED <<prepped, paused, live, prep, session, inTurn, owed, answer, stopReq, midSend,
                   prepIF, mergeIF, crashes, sent>>

-----------------------------------------------------------------------------

\* Nothing is in flight and nothing more can happen: the behaviour has ended.
Quiescent ==
    /\ ~crashed /\ sent = MaxMsgs
    /\ \A t \in Threads : prepIF[t] = 0 /\ mergeIF[t] = 0 /\ ~midSend[t] /\ ~inTurn[t] /\ owed[t] = 0

Done == Quiescent /\ UNCHANGED vars

Next ==
    \/ \E t \in Threads :
        \/ UserSend(t) \/ FlushWrite(t) \/ PrepDone(t) \/ StartQueued(t)
        \/ TurnStart(t) \/ TurnEnd(t) \/ GapExpire(t) \/ Exited(t)
        \/ Stop(t) \/ ForceStop(t) \/ Resolve(t) \/ Merge(t) \/ MergeDone(t)
    \/ Pause \/ Resume \/ Crash \/ Recover
    \/ Done

Spec == Init /\ [][Next]_vars

Symmetry == Permutations(Threads)

-----------------------------------------------------------------------------
(* The properties. *)

\* 1. Live and answer-holding threads never exceed the cap.
SlotCeiling == Cardinality(Holders) <= CAP

\* 2. At most one prepare() per thread.
NoConcurrentPrep == \A t \in Threads : prepIF[t] <= 1

\* 3. At most one git::merge per thread.
NoConcurrentMerge == \A t \in Threads : mergeIF[t] <= 1

\* 4. No worker turn, delivery or worktree setup while git::merge runs for the thread.
NoWorkDuringMerge ==
    \A t \in Threads : mergeIF[t] > 0 => (~inTurn[t] /\ ~midSend[t] /\ prepIF[t] = 0 /\ ~(live[t] /\ prep[t]))

\* 5. Nothing runs while the project is paused.
NoPausedWorker == paused => \A t \in Threads : ~inTurn[t] /\ ~midSend[t] /\ ~(live[t] /\ prep[t])

\* 6. A message waiting in memory always has a way out: its thread holds a slot (it is
\*    being delivered, prepared or steered) or is Queued (start_queued will take it).
NoStrandedOutbox ==
    (~crashed /\ ~paused) =>
        \A t \in Threads : (outbox[t] > 0 /\ ~midSend[t]) => (HoldsSlot(t) \/ st[t] = "Queued")

\* 6b. The same, from the files: every message persisted as pending is either in memory
\*     waiting for delivery or was reconciled; none is left pending and forgotten.
NoStrandedOutboxHealthy ==
    (~crashed /\ \A u \in Threads : ~midSend[u]) => \A t \in Threads : pend[t] = outbox[t]

\* 7. After recovery no message is left "sending".
NoUnreconciledSending ==
    (~crashed /\ \A u \in Threads : ~midSend[u]) => \A t \in Threads : sending[t] = 0

\* 8. NoDeadlock is TLC's own deadlock check: some step is always enabled (Done only
\*    when the behaviour has really ended).

\* A useful sanity check (not one of the nine): Queued threads that hold a slot
\* (B6's double count) are what strands the outbox after the owed turn starts.
=============================================================================
