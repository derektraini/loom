# Spikes

Answers to the unknowns listed in `docs/design/PLAN-loom-fable.md` §5. S6–S10 were run on
2026-11-29 against `claude` 2.1.326 (subscription login, `--model haiku --effort low
--max-budget-usd 0.25`, throwaway cwd under `$LOOM_BUILD_ROOT/scratch`). Raw captures are in
`fixtures/claude/` (`*.stream.jsonl` = stdout, `*.stdin.jsonl` = argv and what was sent);
`fixtures/claude/capture.py <scenario>` reproduces them.

## S1–S5 (Rune, answered in M0)

- **S1** Rune at rev `7f12372e` builds on macOS 27.3 with Rust 1.99.1 on the native Metal backend; no `RUNE_GPU_BACKEND` fallback was needed. Cold build of the app crate: 1m41s.
- **S2** `App::headless_runtime` gives `setup` a no-op waker, but `rt.frame()` calls `poll`, so hub events pushed from another thread are drained by framing. Proven by `loom-app` `ui_smoke::a_typed_message_round_trips…`.
- **S3** Kit `TextArea`: `Key::Text` types into the focused field, plain Enter calls `on_submit`, Shift+Enter inserts a newline.
- **S4** `SplitView` + inspector + streaming `Markdown` + `ScrollSpec::stick_bottom()` compose once every column between the bounded root and the viewport has `min_h(0)`. `virtual_rows` is not used (plain keyed column).
- **S5** `--script` against live processes was not attempted; dynamic flows are driven by `headless_runtime` tests (the plan's fallback). Scripts stay for fixture scenes.

## Protocol facts found on the way (not a numbered spike)

- **The prompt channel needs `--permission-prompt-tool stdio`.** `--permission-prompts host` (the
  visible flag, default `host`) is not enough on its own: with only that, a tool call that needs
  approval is auto-denied (`system/permission_denied`, `permission_decision.source:"config"`) and
  no `control_request` is ever sent (`claude-2.1.326-permission-denied.stream.jsonl`).
  `--permission-prompt-tool` is hidden from `--help` but accepted. The engine passes
  `--permission-prompt-tool stdio` for every thread session.
- `--system-prompt-file` and `--append-system-prompt-file` are also hidden from `--help` and both
  work (the latter confirmed by the smoke: the brief's instruction was followed).
- `--permission-mode manual` is reported as `permissionMode:"default"` in `system/init`.
- `total_cost_usd` is cumulative **per session id, across `--resume`**, not per process:
  0.000704 at the end of process 1, 0.00155 after one more turn in process 2. Amendment A2 holds:
  the engine reports it unchanged and callers must diff against a persisted checkpoint.
- An interrupted turn ends with `subtype:"error_during_execution"`, `is_error:true`,
  `terminal_reason:"aborted_streaming"`, all-zero `usage` (cost still cumulative), and the process
  later exits 1. `terminal_reason` therefore has to win over `is_error`.
- `--resume <unknown id>`: stderr `No conversation found with session ID: …`, one `result` line
  (`is_error:true`, `errors:[…]`, `total_cost_usd:0`, no `init`), exit 1. The engine emits the
  error `TurnEnded` and **no** `Usage` (a zero cumulative cost would look like a counter reset).
- `--session-id <id already used>`: stderr `Error: Session ID … is already in use.`, no stdout at
  all, exit 1. The engine synthesizes the missing `TurnEnded` with that stderr line.
- A session that loads user settings emits `system/commands_changed` (the user's whole skill
  list, several times per session) and `system/session_title_changed`. The parser drops both
  instead of logging them as `Raw`.
- The CLI emits one `assistant` line per content block, so `Message.blocks` normally has one block.

## S6

**Question.** Does `--permission-mode auto` avoid prompts on this account with haiku, and does it
still surface the risky calls through the stdio prompt channel?

**Ran.** `capture.py s6-auto`: a session with `--permission-mode auto --permission-prompt-tool
stdio --tools Bash,Write,Read`, asked to (1) `Write` a file, (2) run `ls -la`, (3) run
`rm -rf <a sibling scratch directory outside the cwd>`. The script would have denied any prompt.

**Answer.** `auto` is accepted for haiku (`init.permissionMode:"auto"`) and there were **zero
prompts**: Write was accepted by mode (`reason_type:"mode"`), both Bash calls by the classifier
(`reason_type:"classifier"`), including the `rm -rf` of a directory outside the working
directory, which really was deleted. So auto mode avoids prompts, but it did **not** route this
destructive call to the prompt channel. One trial is not proof that nothing is ever surfaced (the
user had asked for that exact command, which the classifier may weigh), but Loom cannot rely on
`auto` to ask.

**Consequence.** `auto` is fine as the low-friction default only if the user accepts that the
CLI's classifier, not Loom, is the gate. A project that wants to see writes and commands should
run threads in `manual`/`acceptEdits`, where prompts do arrive (see S10). Worth saying in the
permission-mode picker; do not describe `auto` as "asks for risky actions".

## S7

**Question.** How does `AskUserQuestion` arrive in stream-json and what answer does it want?

**Ran.** `capture.py s7-ask`: `--permission-mode manual --permission-prompt-tool stdio --tools
AskUserQuestion`, prompt "ask me which colour I prefer, red or blue".

**Answer.** It arrives as an ordinary `control_request` / `can_use_tool` with
`tool_name:"AskUserQuestion"`, `requires_user_interaction:true`, **no** `permission_suggestions`,
and `input.questions:[{question, header, multiSelect, options:[{label, description}]}]`. The
answer is an allow whose `updatedInput` is the original input plus an `answers` map keyed by the
question text:

```json
{"type":"control_response","response":{"subtype":"success","request_id":"<id>","response":{
  "behavior":"allow",
  "updatedInput":{"questions":[…as received…],"answers":{"Which colour do you prefer, red or blue?":"Blue"}}}}}
```

The tool result then reads `Your questions have been answered: "…"="Blue"` and the model
continued with `CHOICE=Blue`.

**Consequence.** The engine already surfaces it as `PermissionRequested { tool:
"AskUserQuestion", session_rule: None }`, but `Decision` has no way to carry `answers`, so today
the only answers are allow-with-unchanged-input (the model gets no answer) or deny. Until a
question card exists, keep the fallback: pass `--disallowed-tools AskUserQuestion` for threads
(not wired into `SessionSpec` yet) or deny with a message telling the thread to ask in its
report. A proper fix is a `Decision::Answer { updated_input }` variant plus a UI card.

**Built (2026-12-01).** `Decision::Answer { answers }` in loom-engine (its output is checked
against this capture) and a question card in the thread; see STATUS.md, "Worker questions".

## S8

**Question.** What does a real usage-limit stop look like?

**Ran.** Nothing that hits a limit (not worth burning the plan). Observed only the healthy shape:
`rate_limit_event.rate_limit_info = {status:"allowed", resetsAt, rateLimitType:"five_hour",
overageStatus, unifiedWindows:{five_hour:{utilization,resetsAt,status}, seven_day:{…}}}`, emitted
once per API call.

**Answer.** Unobserved. The heuristic stays: an `is_error` result is `UsageLimit { resets_at }`
when the last `rate_limit_event` had `status:"rejected"`, or the error text contains "usage
limit" / "limit reached" / "hit your limit" / "out of extra usage" (plus the legacy
`…|<unix seconds>` suffix). `resets_at` comes from the last `rate_limit_event`. A bare HTTP 429
or "rate limit" text is deliberately **not** treated as a plan limit: that is transient
throttling and must not park a thread until the window resets.

**Consequence.** Covered by hand-written parser tests and by fakeagent's `rate_limit` step; the
first real limit stop should be captured into `fixtures/claude/` and the heuristic tightened.

## S9

**Question.** Do plugins / CLAUDE.md still load in the coordinator one-shot despite
`--setting-sources ""`, and should `--safe-mode` be added?

**Ran.** `capture.py schema` and `capture.py s9-safe`: the exact coordinator argv
(`--system-prompt-file`, `--json-schema`, `--tools ""`, `--permission-mode dontAsk`,
`--setting-sources "" --strict-mcp-config --disable-slash-commands`) in a cwd containing a
`CLAUDE.md` that says "Always include the exact word BANANA7 in everything you say", without and
with `--safe-mode`.

**Answer.** Without `--safe-mode`: `init` lists 0 skills, 0 MCP servers, 0 slash commands, the 4
**built-in** plugins (`cc-plugin-*@builtin`) and the 7 built-in agents; the reply was
`{"say":"2 + 2 equals 4.","actions":[]}`: no BANANA7, so the project `CLAUDE.md` did not reach
the model, and no user plugin or skill was loaded. With `--safe-mode`: auth still works, same
answer, 6 agents instead of 7, otherwise identical.

**Consequence.** The coordinator is already isolated; `--safe-mode` buys nothing here and is not
added. Tool list under `--json-schema` is just `["StructuredOutput"]` plus whatever `--tools` names.

## S10

**Question.** What exact "allow for the rest of the session" `control_response` does the CLI accept?

**Ran.** `capture.py permission`, then three live sessions through `loomctl session`
(`--permission-mode manual`): the CLI's own suggestion re-targeted at the session (`/allow-session`),
twice, and a broad per-tool rule (`/allow-tool`).

**Answer.** `permission_suggestions` looks like

```json
[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"echo hello-probe *"}],"behavior":"allow","destination":"localSettings"},
 {"type":"addDirectories","directories":["<cwd>"],"destination":"session"}]
```

and the accepted answer is an allow with `updatedPermissions`:

```json
{"type":"control_response","response":{"subtype":"success","request_id":"<id>","response":{
  "behavior":"allow","updatedInput":{…original input…},
  "updatedPermissions":[{"type":"addRules","rules":[{"toolName":"Bash"}],"behavior":"allow","destination":"session"}]}}}
```

Verified: with that broad rule (`rules:[{toolName:"Bash"}]`, no `ruleContent`) a second,
*different* Bash command in the next turn ran with **no prompt**. What does not work as "allow for
this thread":

- the suggestion whose `destination` is already `"session"` was `addDirectories` for the cwd:
  accepted, but a no-op (the next command prompted again);
- the CLI's `addRules` suggestion is narrow: an exact command (`python3 -c 'print(41+1)'`) or a
  prefix (`echo hello-probe *`), so the next, slightly different command prompts again; and a
  shell redirect is additionally checked by path, so it prompted even though the prefix matched.

**Consequence.** `PermissionRequested.session_rule` is the CLI's `addRules` suggestion with
`destination` rewritten to `"session"` (never `localSettings`/`userSettings`: Loom must not write
the user's settings files); that is "allow this exact kind of command". For a real "allow Bash for
this thread" button pass `Decision::AllowSession { rule: Some(claude::allow_tool_rule(tool)) }`.
Session rules live in the process: they are gone after the idle respawn with `--resume`, so if
the choice should outlive the process the hub must remember it and re-answer (the planned in-app
allowlist is still needed for that, just not for the shape).

## S11

**Question.** Do desktop notifications work from an unbundled binary?

**Answer.** No. `rune_notify::available()` is false under `cargo run` (macOS only lets a bundled
app with a bundle id post). The app therefore falls back to the Overview dot plus an in-app toast
for the events that need the user (thread error, thread needs input), and posts real
notifications only when launched from `Loom.app`. `loom --loom-notify-check` prints which case a
launch is in; the M10 bundle check runs it from inside the bundle.

## S12

**Question.** pi: install, sign-in check, RPC round trip, resume by session id.

**Ran.** `npm i --prefix .tools/pi @earendil-works/pi-coding-agent@1.7.0` (repo-local, ignored by
git; nothing global). `pi auth check --provider anthropic --json` → `{"status":"ready",
"authType":"oauth"}` using the existing `~/.pi/agent` login. A live `pi --mode rpc --session-dir
<dir> --session-id <id> --model anthropic/claude-haiku-5-5 --thinking off` round trip
(`fixtures/pi/pi-1.7.0-rpc-turn1.capture.txt`), then `scripts/smoke_real.sh r10` through the hub.

**Answer.** Works. Notes that shaped the adapter:

- `--session-id` opens the session with that id for the cwd or creates it (stderr warns on
  create), so one flag serves both the first spawn and every resume. Sessions live in
  `threads/<tid>/pi-sessions`.
- Usage arrives per assistant message (`message_end.message.usage`, with `cost.total` for that
  message), not per turn: the adapter sums a turn's messages and reports a cumulative cost seeded
  from `get_session_stats.cost` at startup, so the hub's checkpoint-delta accounting (A2) is the
  same as for claude.
- `agent_end` is not the end: only `agent_settled` means pi will not continue by itself.
- pi has no per-tool permission prompts and no JSON-schema output. Threads on pi are marked
  "unattended" in the UI; a pi coordinator is asked for a fenced JSON envelope, which the same
  fallback parser reads (verified live with `loomctl oneshot --provider pi`).
- The one-shot prompt goes in on stdin (pi prepends piped stdin to the first prompt argument).
- pi is not on PATH on this Mac. Loom finds it through `LOOM_PI_BIN`, the `pi_bin` config key, or
  PATH; without one of those the app shows "pi · not installed".

## S13 (phase 2): does a message written mid-turn steer the running `claude` turn?

Yes. Phase 1 assumed a message that arrives while a turn runs is queued and run as its own
turn afterwards (that is what the fake CLI did, and what the hub's slot accounting was built
on). Run on 2026-11-29 against `claude` 2.1.326 (haiku, low effort, `--max-budget-usd 0.25`,
`--allowedTools "Bash(sleep:*) Bash(echo:*)"`): a first message asked for `sleep 12`, then
`echo first-done`, then a one-sentence reply; three seconds into the sleep a second user message
was written to stdin ("end your final reply with the single word BANANA").

- The reply was `Done. BANANA`, and there was **one** `result` (`num_turns: 3`). The second
  message was folded into the running turn; no second turn followed.
- With `--replay-user-messages` the CLI echoes every user message it takes off its input queue
  as a `user` line with `isReplay: true`. The echo of the first message arrives right after
  `system/init`, before any output. The echo of the second arrived **immediately after the
  `sleep` tool's result**, inside the turn: a steer is taken at the next tool boundary.
- So the echo is an acknowledgement, and its position says which case it is. The engine now
  passes `--replay-user-messages` for every session and turns the echo into
  `AgentEvent::MessageTaken { mid_turn }` (`mid_turn` = a turn is open and has already produced
  output). The hub uses it to stop counting a folded-in steer as an owed turn and to mark the
  message "steered into the running turn".
- Not observed: a message written when no tool call remains in the turn. The fake CLI models
  that as "runs as the next turn", and the hub handles both; which one the real CLI does there
  is inferred, not measured.

Capture: `fixtures/claude/claude-2.1.326-replay-steer.stream.jsonl` (the `system/init` line is
cut down to the fields the parser reads, and machine paths are replaced). Proof in the ladder:
`P3.engine-replay`, `P3.steer`, REAL `P3.real.R13`. pi's RPC has its own channel for the same
thing (`streamingBehavior: "steer"`); REAL `P3.real.R14`.
