export const title = "Loom Hub Protocol (2 threads, cap 1)";

const fmtThread = (v, t) => {
  const tags = [];
  if (v.prepInFlight[t] > 1) tags.push("2x prep");
  else if (v.preparing[t]) tags.push("prepping");
  else if (v.prepInFlight[t] === 1) tags.push("stray prep");

  if (v.writingThread === t) tags.push("sending");
  else if (v.msgStatus[t] === "sending") tags.push("stuck sending");

  if (v.mergeInFlight[t] > 1) tags.push("2x merge");
  else if (v.mergeInFlight[t] === 1) tags.push("merging");

  if (v.cpPending[t]) tags.push("checkpointing");
  if (v.modelPaused[t]) tags.push("model-paused");

  if (v.inTurn[t]) tags.push(`turn(${v.pendingTurns[t]})`);
  else if (v.pendingTurns[t] > 0) tags.push(`owed(${v.pendingTurns[t]})`);

  if (v.outbox[t] > 0 && v.state[t] !== "Queued" && !v.preparing[t] && !v.inTurn[t] && v.pendingTurns[t] === 0) {
    tags.push("stranded msg");
  } else if (v.outbox[t] > 0 && v.state[t] === "Queued") {
    tags.push("queued msg");
  }

  return `${t}: ${v.state[t]}${tags.length ? ` [${tags.join(", ")}]` : ""}`;
};

export const state = (v) => {
  const flags = [];
  if (!v.probesReady) flags.push("Probing");
  if (v.projectStatus === "Paused") flags.push("Paused");
  const p = flags.length ? `${flags.join(", ")} | ` : "";
  return `${p}${fmtThread(v, "t1")} / ${fmtThread(v, "t2")}`;
};

export const step = (action) => {
  const labels = {
    ProbesDone: "startup probes finish",
    StartQueued: "hub starts a queued thread",
    SendMessageMidTurn: "message steers running turn",
    SendMessagePrepared: "message starts prepared thread",
    SendMessageNeedsPrep: "message starts worktree setup",
    SendMessageQueued: "message queues thread (cap full)",
    CompleteSend: "worker accepts message",
    PreparedOk: "worktree setup finishes",
    PreparedErr: "worktree setup fails",
    TurnStartedOwed: "owed second turn starts",
    TurnEndedDone: "turn finishes with commits",
    TurnEndedNeedsInput: "turn asks user a question",
    TurnEndedUsageLimit: "turn parks on usage limit",
    TurnEndedInterrupted: "turn is interrupted",
    ForceStop: "turn is force-stopped",
    ForceStopAndSwitch: "turn is force-stopped to switch model and resume",
    CheckpointDone: "turn-end checkpoint finishes",
    RecordModelBackoff: "repeated provider errors pause thread's model",
    ClearModelBackoff: "model backoff clears on tick or manual override",
    GapTimeout: "owed turn gap times out",
    StopWaitingThread: "user stops waiting thread",
    StartMerge: "user presses Merge",
    MergeDone: "merge finishes",
    MergeBack: "merge ends without merging",
    MergeConflict: "merge hits conflicts",
    PauseProject: "user pauses project",
    ResumeProject: "user resumes project",
    CrashAndRecover: "Loom crashes and recovers",
  };
  return labels[action] ?? action;
};

export const group = (v) => {
  if (v.projectStatus === "Paused") return "paused";
  if (v.writingThread !== "none") return "sending";
  return "active";
};

export const colors = {
  active: "blue",
  paused: "tan",
  sending: "yellow",
};
