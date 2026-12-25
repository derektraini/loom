# tear-hub-host (Pass-2)

Standalone, workspace-excluded `tear-host` model-based test binary driving real `Hub` + `fakeagent` + a local fake `gh` shim + a worktree `setup_cmd` hook against all `LoomHubProtocol.tla` invariants:

- `SlotCeiling` (`recovered_waiting_tids` mirrors `LoomHubProtocol.tla:57-61,419` where `CrashAndRecover` resets in-memory `awaitingAnswer` to `FALSE`)
- `NoConcurrentPrep`
- `NoConcurrentMerge` (per-thread, matching `LoomHubProtocol.tla`)
- `NoConcurrentRepoMerge` (extra invariant outside `LoomHubProtocol.tla` for same-repo merge serialization, matching `t-0161`)
- `NoWorkDuringMerge`
- `NoPausedWorker`
- `NoStrandedOutbox` (including `Failed` threads after worktree prep error, guarding fixed bug #1)
- `NoStrandedOutboxHealthy`
- `NoUnreconciledSending` (including simulated mid-send crash recovery on `ReadyForReview`/`Stopped`/`Idle`/`WaitingOnYou`, guarding fixed bug #3)

Tests served:
- `hub-protocol`: sequential Pass-2 model test (`StartThread { Commit | Question | Slow }`, `StartThreadFailPrep`, `Send`, `StopThread`, `ResumeThread`, `Pause`, `Resume`, `Merge`, `CrashAndRecover`, `CrashMidSend`, `Tick`), driven by `ManualClock`.
- `hub-protocol-concurrent`: concurrent-round Pass-2 model test (`concurrency = 2`).
- `hub-timers-faults`: deterministic Pass-3 model test combining `ManualClock` (`HubOptions::tick = Duration::ZERO` + explicit `HubHandle::tick()`) and `FaultFs` (`EIO` / partial-write injection at `WriteTmp`, `SyncTmp`, `Rename`, and `Append`) against `AtomicJsonIntegrity`, `SlotCeiling`, `DiskMonotonicity`, `StateDiskConvergence`, and `RetryBudgetBounded`.

Kept outside `[workspace].members` so normal workspace builds/tests do not compile the `tear-host` binary or pull `tear-host` into the root `Cargo.lock` (`loom-core` dev-dependencies already use `tear-pbt` from `anomalyco/tear`).

## Build and Run

```sh
cargo build -p loom-fakeagent --bin fakeagent
cargo build --manifest-path tools/tear-hub-host/Cargo.toml
```

Run a campaign:

```sh
GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 LOOM_FAKEAGENT_BIN="$PWD/target/debug/fakeagent" \
  npx -y @anomaly/tear test --host "tools/tear-hub-host/target/debug/tear-hub-host" \
  --test hub-protocol --runs 25 --time 60s --seed 1 --keep-going --max-trials 15
```

Or replay a shrunk `tpbt1_` token twice to confirm determinism:

```sh
GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 LOOM_FAKEAGENT_BIN="$PWD/target/debug/fakeagent" \
  npx -y @anomaly/tear test --host "tools/tear-hub-host/target/debug/tear-hub-host" \
  --test hub-protocol --replay <TOKEN> --twice
```
