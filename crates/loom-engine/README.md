# loom-engine

`loom-engine` is Loom's process and protocol layer. It starts the user's own signed-in `pi` CLI and turns its wire formats into normalized `AgentEvent` values.

`loom-engine` has no Rune dependency and no async runtime. It uses `std::process` with one reader thread per pipe. It holds no credentials, and it passes the user's `HOME` and auth environment through unchanged.

## Modules

| Module | Responsibility |
|---|---|
| `lib.rs` | The public `Provider`, `Session`, `Cancel`, `Probe`, `Oneshot`, `SessionSpec`, `TurnEnd`, and `EventSink` types, and `provider(id)`. |
| `event.rs` | Normalized `AgentEvent`, `Block`, `Decision`, `Delivery`, `EndReason`, and `TurnUsage` types. Includes `http_status` and `http_statuses` shared by retries, stalls, and failed turns. |
| `pi.rs` | The `pi` CLI adapter: `--mode json` one-shots and `--mode rpc` long-lived sessions. Sessions load the bundled `loom-worker.mjs` extension. It gates each tool call for permission and scope, and registers `AskUserQuestion` and `TodoWrite`. One-shots load `loom-coordinator.mjs`, which returns structured output through the `loom_respond` tool. |
| `proc.rs` | Shared child-process management: one process group per child (`setsid`), pipe reader threads, and shutdown with `SIGTERM`, then `SIGKILL`. |
| `jsonl.rs` | Byte-level JSONL framing on LF only, with UTF-8 reassembly and record size limits. |
| `archive.rs` | A per-thread archive of the raw CLI stdout lines (`RawArchive`, `wrap_handler`). Each file has a 2 MiB cap and one rotated backup. A write error never stops a live session. |
| `resolve.rs` | Executable discovery. The search order is the `LOOM_*_BIN` override, the config path, `PATH`, the login shell's `PATH`, then common install prefixes. `git_program` names the git behind Apple's `/usr/bin/git` stub. |
| `testing.rs` | The `WithEnv` provider wrapper. Tests use it to give each test its own `fakeagent` environment variables, so tests can run in parallel. |

## Testing

To run all unit and integration tests, run this command. The tests use `loom-fakeagent` and make no real CLI calls.

```sh
./bin/agent-cli test -p loom-engine
```

To run only the unit tests:

```sh
./bin/agent-cli test -p loom-engine --lib
```

The real-CLI checks run through the hub: `scripts/smoke_real.sh r10`, `r27` to `r30` (opt-in, spending plan usage on `haiku` at low effort).

## Test coverage

| Target | What it covers |
|---|---|
| `--lib` unit tests | `jsonl` framing and truncation, `proc` group termination, `resolve` search order, `archive` rotation, `sessions` parsing, and `pi` parser edge cases. |
| `tests/fake_pi.rs` | The `Pi` adapter end to end against `fakeagent` (`--mode rpc` and `--mode json`). The `pre_tool` tests run the real `loom-worker.mjs` hook under `node` (`via_extension`), so they need `node` on `PATH` and fail without it. |
