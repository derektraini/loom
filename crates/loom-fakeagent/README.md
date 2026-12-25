# loom-fakeagent (`fakeagent`)

`fakeagent` is a deterministic stand-in for the `pi` CLI. A scenario file drives it, not a model. It speaks the `--mode rpc` and `--mode json` formats of pi-coding-agent 1.7.0, checked against `fixtures/pi/`.

Every test above `loom-engine` runs against it.

```
LOOM_PI_BIN=<target>/debug/fakeagent  FAKEAGENT_SCENARIO=fixtures/scenarios/basic.json  FAKEAGENT_LOG=/tmp/fa  loom ...
```

In Rust tests, add `loom-fakeagent` as a dev-dependency and use the helpers in `src/lib.rs`:

```rust
let bin = loom_fakeagent::bin_path();            // builds the binary on first use
let pi = loom_engine::pi::Pi::at(bin);               // or set LOOM_PI_BIN
let calls = loom_fakeagent::invocations(&log_dir);   // what the app actually sent
```

`bin_path()` runs `cargo build --bin fakeagent` once per test process and returns `<target>/<profile>/fakeagent`. To skip the build, set `LOOM_FAKEAGENT_BIN`.

## Modules

| Module | Responsibility |
|---|---|
| `main.rs` | Argument dispatch: `--version`, `--list-models`, `auth check`, or pi mode. |
| `lib.rs` | Test helpers (`bin_path`, `invocations`) for other crates. |
| `pi.rs` | The pi mode: `--mode rpc` (long-lived) and `--mode json` (one-shot). |
| `scenario.rs` | Loads the scenario file and matches `when` rules. |
| `store.rs` | The invocation log and the per-session state that outlive one process. |
| `native.rs` | Writes pi's own session store in its real on-disk format, for resume tests. |

## Invocations it answers

| argv | behaviour |
|---|---|
| `--version` or `-v` | Prints `1.7.0`. `FAKEAGENT_VERSION` overrides it. |
| `--list-models` | Prints two Claude models under `anthropic`. |
| `auth check ...` | Prints `{"status":"ready",...}`. With `FAKEAGENT_LOGGED_IN=0`, prints `"not_ready"` and exits 1. |
| `--mode json ...` | **One-shot.** It writes pi JSONL turn events and exits. |
| `--mode rpc ...` | **Session.** It reads pi JSONL RPC commands on stdin until EOF. |

Any other argv prints a usage line and exits 2.

It reads `--session`, `--session-id`, `--session-dir`, `--no-session`, and `--model`. No `--model` gives `pi-fake-1`.

It accepts every other flag and only logs it.

## Environment

| variable | meaning |
|---|---|
| `FAKEAGENT_SCENARIO` | The scenario JSON. If it is unset, there are no rules (see the defaults below). A missing or invalid file is fatal (exit 2). |
| `FAKEAGENT_LOG` | A folder. Each invocation writes `<n>.json` in it (see below). |
| `LOOM_ROLE` | `coordinator` or `thread`: which rules apply. The engine sets it. The default is `thread` for sessions and `coordinator` for one-shots. |
| `LOOM_THREAD_ID` | The value that `when.thread` matches. |
| `LOOM_OUTBOX` | The folder that the `outbox` step writes into. |
| `PI_CODING_AGENT_DIR` | If set, it writes native session records (`src/native.rs`) for resume tests. It never falls back to the real `~/.pi`. |

## Scenario format

```json
{ "rules": [ { "when": { ... }, <outcome> }, ... ] }
```

For each turn, it uses the **first** rule whose `when` matches.

### `when` (every key is optional, and every key present must match)

| key | matches |
|---|---|
| `role` | `"coordinator"` or `"thread"`. |
| `event` | The `type` attribute of the **last** `<event type="...">` tag in the prompt or message. |
| `contains` | A substring of the prompt or message. A list means all of them. |
| `not_contains` | A substring that must be absent. A list means none of them. |
| `event_contains` | A substring of the **body of the last `<event>`** only. Use it for coordinator rules: the prompt also carries the recent conversation, so `contains` matches earlier messages too. |
| `turn` | The 1-based count of user messages for this session id, **kept across respawns**. |
| `thread` | `LOOM_THREAD_ID`. |
| `attempt` | The 1-based count of invocations that got exactly this text for this role (for retry tests). |

An unknown key never matches, so a typo cannot turn a rule into a catch-all. A rule with no `when` matches everything.

### Outcomes for a whole turn (usually coordinator rules)

| key | effect |
|---|---|
| `"envelope": {...}` | With Loom's `loom_respond` extension (a schema one-shot), it calls `loom_respond` with the object, streamed as `toolcall_delta` chunks. Without it, it writes a fenced ```` ```json ```` text answer. |
| `"text": "..."` | A plain text answer with no `structured_output`, for the fenced-JSON fallback path. |
| `"fail": "message"` | A `result` with `subtype:"success"` and `is_error:true`. A one-shot then exits 1. |
| `"exit_code": n` | The process exits after `init`, with no `result`. |
| `"hang": true` | It never answers (for timeout tests). It still obeys an interrupt. |
| `"ignore_abort": true` | With `hang`. The turn hangs inside a tool call. It acknowledges an abort but never ends the turn. Only a signal ends the process. |
| `"delay_ms": n` | It waits before any of the above. You can combine it with them. |
| `"wait_for": "/path"` | It waits until the file exists before any of the above. An interrupt ends the wait. |
| `"usage": {...}` | Overrides `result.usage` fields. It also accepts `total_cost_usd` and `context_window`. |

### `"script": [ ...steps ]` (usually thread rules)

The steps run in order. The stream has the shape of the real CLI's stream.

| step | effect |
|---|---|
| `{"text":"...","delay_ms":20,"repeat":1}` | One assistant text message, streamed as deltas. With `repeat > 1`, it writes `text` once per tick, `delay_ms` apart: a long turn that you can interrupt. |
| `{"thinking":"..."}` | A thinking block (deltas and message). |
| `{"tool":"Bash","input":{...},"ask_permission":true,"result":"ok","is_error":false}` | A tool call. See the next list. |
| `{"fs":{"write":"rel/path","content":"..."}}` | Writes a file relative to the cwd. |
| `{"git_commit":"message"}` | Runs `git add -A && git commit -m` in the cwd as `fake <fake@example.invalid>`. |
| `{"outbox":{"name":"notes.md","content":"..."}}` | Writes a file into `$LOOM_OUTBOX`. |
| `{"report":{...}}` | A final text block that contains a fenced ```` ```loom-report ```` JSON block. |
| `{"sleep_ms":n}` | Waits. An interrupt ends the wait. |
| `{"wait_for":"/path"}` | Waits until the file exists. An interrupt ends the wait. |
| `{"rate_limit":{"status":"rejected","resets_in_secs":2}}` | Ends the run on a usage-limit error. A reset time (`resets_in_secs` or `resets_at`) reaches Loom through `__loom_retry_after__` like a 429 `retry-after`. With none, or `"no_reset": true`, resume is manual. A `status` other than `rejected` does nothing (pi has no meter events). |
| `{"result_error":"text"}` | Ends the turn with `is_error:true` and this text. |
| `{"exit":3}` | The process exits at once, mid-turn, with no `result`. |
| `{"extension_ui_dialog":{"method":"confirm","title":"..."}}` | A third-party pi extension opens a blocking dialog (`extension_ui_request`). It waits for the answer and logs it under `ui_dialogs`. |

A `tool` step works like this:

- A gated tool goes through Loom's tool gate as `loom-worker.mjs` does it: an `extension_ui_request` with the `__loom_tool_gate__:` sentinel, then approved or denied status. An allow returns `result`. A deny returns an error result, and the script continues. An ungated tool gets the approved status at once.
- For `AskUserQuestion`, `ask_permission` opens an `extension_ui_request` input dialog, and the answers become the tool result.
- `"run_ms": n` keeps the tool running that long before its result. An interrupt ends the wait.
- `"run_until": "/path"` keeps the tool running until the file exists. An interrupt ends the wait.
- `"via_extension": true` runs the real `loom-worker.mjs` (from `--extension`) under `node`.
  A small harness calls its `tool_call` hook and bridges `ctx.ui.input` and `ctx.ui.setStatus`
  to the RPC stream. Its env (for example
  `LOOM_PRE_TOOL`) is the extension's env. A block is logged under `tool_blocked` with its
  reason.

### Defaults when no rule matches

- Coordinator: the envelope `{"say":"(fakeagent: no rule matched)","actions":[]}`.
- Thread: the text `ack: <first 80 chars of the message>`, then a `loom-report` with `status:"done"`.

## Fixed behaviour

- **Sessions.** `--session-id X` opens session X or creates it, and its state (turns, cost) is kept across respawns.
- **Interrupt.** An `abort` at any time ends the running turn. An `abort` that arrives before the run starts aborts it.
- **Steering.** Matches real pi 1.7 (`fixtures/pi/pi-1.7.0-rpc-steer.capture.txt`). A mid-turn steer runs at the next tool boundary (`steered`, `at: "tool"`, reply `Noted: <text>`). Queued messages at turn end run as an inner turn (`at: "end"`, `followed_up`). Each run ends with `agent_settled`, and remaining messages log under `dropped`.
- **stdin EOF.** It exits 0 once idle. It finishes a turn in progress first.
- **Usage.** Every turn reports `{input_tokens:100, output_tokens:20, cache_read_input_tokens:1000, cache_creation_input_tokens:50}`. `total_cost_usd` is **cumulative for each session id across respawns** (+0.001 per turn, kept in the state folder), so tests can check delta accounting. One-shots report a flat `0.0005`. `contextWindow` is 200000.
- **Ids.** Ids are deterministic for each process: `msg_fake_000001`, `toolu_fake_000002`, `perm_fake_000003`, and so on. A run with no session id gets `pi-fake-<log index>`, with the index in 6 digits (`pi-fake-000001`).

## Invocation log (`$FAKEAGENT_LOG/<n>.json`)

It rewrites the log as input arrives, so a test can read it while the process runs or after the process was killed.

```json
{ "n": 2, "pid": 123, "argv": ["--mode", "rpc", "..."], "cwd": "/abs/worktree",
  "env": { "LOOM_ROLE": "thread", "LOOM_THREAD_ID": "t-0001" },
  "role": "thread", "session_id": "…", "resume": true,
  "prompt": "one-shots only: the whole stdin",
  "stdin": [ { "type": "prompt", "message": "…" }, { "type": "extension_ui_response", … } ],
  "turns": [ { "turn": 3, "rule": 12, "text": "the message" } ],
  "permissions": [ { "request_id": "perm_fake_000003", "tool": "Bash", "behavior": "allow", "session": true, "response": { … } } ] }
```

`env` holds only the variables that start with `LOOM_`. `turns[].rule` is the index of the matched rule. `null` means the default behaviour. Some runs add `steered`, `followed_up`, `dropped`, `model_changes`, `thinking_changes`, `ui_dialogs`, and `tool_blocked`.

`fixtures/scenarios/basic.json` uses every whole-turn outcome except `ignore_abort`, and every step kind except `run_ms`, `run_until`, `no_reset`, `extension_ui_dialog`, and `via_extension`. The `loom-engine` and `loomctl` tests (`tests/fake_pi.rs`, `tests/cli.rs`) run against it.

## Testing

```sh
./bin/agent-cli test -p loom-fakeagent
```

The unit tests cover scenario matching (`src/scenario.rs`), the pi mode (`src/pi.rs`), and native session-store records (`src/native.rs`). The `loom-engine`, `loom-core`, `loom-app`, and `loomctl` integration tests cover the behaviour end to end.
