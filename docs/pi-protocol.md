# pi protocol notes

These are the facts about the `pi` CLI (pi-coding-agent 1.7.0) that shape Loom's adapter,
`crates/loom-engine/src/pi.rs`. Each fact was checked against a live pi. The raw captures are in
`fixtures/pi/`. To install pi, see [install.md](install.md).

## Processes

- A thread is a long-lived `pi --mode rpc` process that speaks JSONL commands and events. The
  coordinator and other one-shots are `pi --mode json --no-session`.
- A one-shot's prompt goes in on stdin. pi puts piped stdin in front of the first prompt
  argument.
- `--session-id` opens the session with that id for the cwd, or creates it (stderr warns when it
  creates one). So one flag serves the first spawn and every resume. Sessions live in
  `threads/<tid>/pi-sessions`.
- A thread imported from a pi session by an earlier Loom continues its own record in place with `--session <file>`. pi appends
  to the same file.

## Turns and usage

- `agent_end` is not the end of a turn. Only `agent_settled` means that pi will not continue by
  itself.
- Usage arrives per assistant message (`message_end.message.usage`, with `cost.total` for that
  message), not per turn. The adapter adds up a turn's messages. It reports a cumulative cost
  that starts from `get_session_stats.cost` when the session starts. The same reply has `tokens` (`input`,
  `output`, `cacheRead`, `cacheWrite`, `total`) and `contextUsage` (`tokens`, `contextWindow`, `percent`).

## Loom's extensions

Loom loads its bundled extensions with `--extension`. They talk to Loom over pi's RPC
`extension_ui_request` and `extension_ui_response` channel.

- **`loom-worker.mjs`** (threads) hooks every tool call (`pi.on("tool_call")`), so Loom applies
  the permission mode, the scope guard, and the project's grants. It also registers
  `AskUserQuestion` and `TodoWrite` (the whole task list in each call). Captures:
  `pi-1.7.0-rpc-tool-gate.capture.txt` (recorded when the extension had `TaskCreate`) and `pi-1.7.0-rpc-question.capture.txt`. When the
  project sets a `pre_tool` policy script (`LOOM_PRE_TOOL`), the hook runs it first, after the
  budget check. A non-zero exit, a timeout, or a spawn error blocks the call with
  `__loom_tool_denied__` and never reaches Loom's gate (see
  [configuration.md](configuration.md#policy-script-before-each-tool-call)).
- **`loom-coordinator.mjs`** (one-shots with a schema) gives structured output. See the next
  section.

## Structured output from one-shots

pi has no `--json-schema` flag. Loom passes `--extension loom-coordinator.mjs` and
`LOOM_RESPONSE_SCHEMA_FILE`, a temp file that Loom deletes when the one-shot returns. The
extension registers `loom_respond` with that schema. pi checks the arguments, and the
extension's `tool_call` hook returns `{ block: true, reason: "Response recorded.", terminate: true }`,
so the loop ends with no extra model turn.

The captures on `google/gemini-4-neon` and `anthropic/claude-opus-5-5` at low
thinking (`pi-1.7.0-json-coordinator-{neon,opus}.capture.txt`) show:

- Both models accept the full `envelope::SCHEMA`. Neither needs a provider-specific
  `tool_choice`.
- The arguments stream as `message_update` `toolcall_start`, `toolcall_delta`, and
  `toolcall_end`. Opus streams `say` across several deltas. Neon sends the whole object in one
  delta, with its keys sorted (`actions` before `say`).
- The stopped call ends with `tool_execution_end` (`isError: true`, `terminate: true`), then
  `agent_settled { aborted: false }`, and exit 0. The parser ignores the tool events of
  `loom_respond` and ends the turn as completed.
- A one-shot can use the tools `read`, `find`, `grep`, `ls`, and `loom_respond`. A one-shot with
  a schema and no tools gets `--no-builtin-tools`. It does not get `--no-tools`, because that
  also deletes the extension tools.
- Each `toolcall_start` for `loom_respond` resets the live text (`AgentEvent::StructuredReset`).
  So a call that pi retries after a schema error never runs together with the first one. The
  last valid call is the answer.
- The fenced-JSON parser stays as the fallback for a model that answers in plain text.

## Other captures

`fixtures/pi/` also has `pi-1.7.0-rpc-set-model.capture.txt` (a model switch in a live session), and
`pi-1.7.0-rpc-steer.capture.txt` (a message sent while a turn runs).

## History

The original spikes, including the claude protocol facts from before Loom ran only on pi, are preserved in git history.
