# fakeagent

A deterministic stand-in for the `claude` CLI. It speaks the stream-json wire format of
Claude Code 2.1.326 (shapes copied from `fixtures/claude/*.stream.jsonl`), driven by a scenario
file instead of a model. Every test above `loom-engine` runs against it.

```
LOOM_CLAUDE_BIN=<target>/debug/fakeagent  FAKEAGENT_SCENARIO=fixtures/scenarios/basic.json  FAKEAGENT_LOG=/tmp/fa  loom ...
```

In Rust tests, add `loom-fakeagent` as a dev-dependency and use the helpers in `src/lib.rs`:

```rust
let bin = loom_fakeagent::bin_path();            // builds the binary on first use
let claude = loom_engine::claude::Claude::at(bin);   // or set LOOM_CLAUDE_BIN
let calls = loom_fakeagent::invocations(&log_dir);   // what the app actually sent
```

`bin_path()` runs `cargo build --bin fakeagent` once per test process and returns
`<target>/<profile>/fakeagent`; set `LOOM_FAKEAGENT_BIN` to skip the build.

## Invocations it answers

| argv | behaviour |
|---|---|
| `--version` | prints `2.1.326 (Claude Code)` (override: `FAKEAGENT_VERSION`) |
| `auth status --json` | prints `{"loggedIn":true,...}` (`FAKEAGENT_LOGGED_IN=0` → `false`, exit 1) |
| `-p ...` without `--input-format stream-json` | **one-shot**: all of stdin is the prompt, one turn, exit |
| `-p --input-format stream-json ...` | **session**: one turn per `user` line on stdin, until stdin closes |
| `--mode rpc` | reserved for pi (M8); exits 2 today |

Flags it reads: `--session-id`, `--resume`, `--json-schema`, `--model` (`haiku|sonnet|opus|fable` →
`claude-<alias>-5-5`, anything else verbatim, none → `claude-fake-1`), `--tools`, `--permission-mode`.
Everything else is accepted and only logged.

## Environment

| variable | meaning |
|---|---|
| `FAKEAGENT_SCENARIO` | scenario JSON. Unset → no rules (the defaults below). A missing or invalid file is fatal (exit 2). |
| `FAKEAGENT_LOG` | directory; each invocation writes `<n>.json` (see below) |
| `FAKEAGENT_STATE` | directory for per-session state; default `$FAKEAGENT_LOG/state`, else a temp dir |
| `LOOM_ROLE` | `coordinator` or `thread`: which rules apply. Default: `thread` for sessions, `coordinator` for one-shots. (The engine sets it.) |
| `LOOM_THREAD_ID` | matched by `when.thread` |
| `LOOM_OUTBOX` | directory the `outbox` step writes into |

## Scenario format

```json
{ "rules": [ { "when": { ... }, <outcome> }, ... ] }
```

For every turn the **first** rule whose `when` matches is used.

### `when` (all keys optional; all present keys must match)

| key | matches |
|---|---|
| `role` | `"coordinator"` or `"thread"` |
| `event` | the `type` attribute of the **last** `<event type="...">` tag in the prompt / message |
| `contains` | substring of the prompt / message; a list means all of them |
| `not_contains` | substring that must be absent; a list means none of them |
| `event_contains` | substring of the **body of the last `<event>`** only. Use this for coordinator rules: the prompt also carries the recent conversation, so `contains` matches earlier messages too. |
| `turn` | 1-based count of user messages for this session id, **persisted across respawns** |
| `thread` | `LOOM_THREAD_ID` |
| `attempt` | 1-based count of invocations that received exactly this text for this role (retry tests) |

An unknown key never matches (a typo cannot turn a rule into a catch-all). No `when` matches everything.

### Outcomes for a whole turn (usually coordinator rules)

| key | effect |
|---|---|
| `"envelope": {...}` | With `--json-schema`: emitted like the real CLI: `init`, a `StructuredOutput` tool_use whose input streams as ~3 `input_json_delta` chunks (`say` first), the assistant message, and a `result` with `structured_output` = the object. Without `--json-schema`: a fenced ```` ```json ```` text answer. |
| `"text": "..."` | plain text answer, no `structured_output` (for the fenced-JSON / repair path) |
| `"fail": "message"` | `result` with `subtype:"success"`, `is_error:true`; a one-shot then exits 1 |
| `"exit_code": n` | die after `init` without a `result` |
| `"hang": true` | never answer (timeout tests); still obeys an interrupt |
| `"delay_ms": n` | wait before any of the above (can be combined) |
| `"usage": {...}` | override `result.usage` fields; `total_cost_usd` and `context_window` are also accepted here |

### `"script": [ ...steps ]` (usually thread rules)

Steps run in order; the stream is shaped like the real CLI's.

| step | effect |
|---|---|
| `{"text":"...","delay_ms":20,"repeat":1}` | one assistant text message streamed as deltas. `repeat > 1` emits `text` once per tick, `delay_ms` apart: a long, interruptible turn. |
| `{"thinking":"..."}` | a thinking block (deltas + message) |
| `{"tool":"Bash","input":{...},"ask_permission":true,"result":"ok","is_error":false}` | a tool call. With `ask_permission` it sends `control_request can_use_tool` (with `permission_suggestions`: a narrow `localSettings` rule and a `session` rule) and waits for the `control_response`. Allow → `tool_result` with `result`. Deny → an error `tool_result` carrying the deny message, and the script continues. An allow that carries `updatedPermissions` is remembered for the rest of the process, so that tool is not asked again. `"run_ms": n` makes the tool take that long between its `tool_use` and its `tool_result` (interruptible). |
| `{"fs":{"write":"rel/path","content":"..."}}` | write a file relative to the cwd |
| `{"git_commit":"message"}` | `git add -A && git commit -m` in the cwd as `fake <fake@example.invalid>` |
| `{"outbox":{"name":"notes.md","content":"..."}}` | write into `$LOOM_OUTBOX` |
| `{"report":{...}}` | a final text block containing a fenced ```` ```loom-report ```` JSON block |
| `{"sleep_ms":n}` | wait (interruptible) |
| `{"rate_limit":{"status":"rejected","resets_in_secs":2}}` | emit a `rate_limit_event`; `rejected` ends the turn as an `is_error` result that mentions the usage limit (`api_error_status: 429`). `"no_reset": true` leaves every reset time out (the event's and the text's), for the manual-resume path. |
| `{"result_error":"text"}` | end the turn with `is_error:true` and this text |
| `{"exit":3}` | die immediately, mid-turn, without a `result` |

### Defaults when no rule matches

- coordinator: envelope `{"say":"(fakeagent: no rule matched)","actions":[]}`
- thread: text `ack: <first 80 chars of the message>` followed by a `loom-report` with `status:"done"`

## Fixed behaviour

- **Sessions**: `--session-id X` creates session state on its first turn; `--resume X` continues it.
  `--resume` of an unknown id prints `No conversation found with session ID: X`, emits the same
  error `result` as the real CLI and exits 1. `--session-id` of an existing session prints
  `Error: Session ID X is already in use.` and exits 1 (also real behaviour).
- **Interrupt**: a `control_request` `interrupt` is acknowledged at any time; mid-turn it ends the
  turn with `terminal_reason:"aborted_streaming"` (`is_error:true`, zero usage). The process then
  exits 1 when stdin closes, like the real CLI.
- **Queued input**: a user message that arrives mid-turn runs as the next turn. With
  `--replay-user-messages` (which the engine always passes for sessions) it behaves like the
  real CLI instead: every message is echoed with `isReplay: true` when it is taken, and a message
  that arrived mid-turn is **folded into the running turn at the next tool boundary** (after a
  `tool` step's result): echoed, logged under `steered`, and answered with a `Noted: <text>`
  message. If no tool step follows, it still runs as the next turn.
- **stdin EOF**: exit 0 once idle; a turn in progress is finished first.
- **Usage**: every turn reports `{input_tokens:100, output_tokens:20, cache_read_input_tokens:1000,
  cache_creation_input_tokens:50}`. `total_cost_usd` is **cumulative per session id across
  respawns** (+0.001 per turn, persisted in the state dir), so delta accounting can be tested.
  One-shots report a flat `0.0005`. `contextWindow` is 200000.
- **Ids** are deterministic: `msg_fake_000001`, `toolu_fake_000002`, `perm_fake_000003`, ... per
  process; a one-shot without `--session-id` gets `00000000-0000-4000-8000-<log index>`.

## Invocation log (`$FAKEAGENT_LOG/<n>.json`)

Rewritten as input arrives, so it can be read while the process runs or after it was killed.

```json
{ "n": 2, "pid": 123, "argv": ["-p", "..."], "cwd": "/abs/worktree",
  "env": { "LOOM_ROLE": "thread", "LOOM_THREAD_ID": "t-0001" },
  "role": "thread", "session_id": "…", "resume": true,
  "prompt": "one-shots only: the whole stdin",
  "stdin": [ { "type": "user", "message": { … } }, { "type": "control_response", … } ],
  "turns": [ { "turn": 3, "rule": 12, "text": "the message" } ],
  "permissions": [ { "request_id": "perm_fake_000003", "tool": "Bash", "behavior": "allow", "session": true, "response": { … } } ] }
```

`env` holds only variables starting with `LOOM_`. `turns[].rule` is the index of the matched rule
(`null` = default behaviour).

`fixtures/scenarios/basic.json` exercises every outcome and step kind and is what the engine's
and loomctl's own tests run against.
