# Loom: a local-only Claude Projects, built on Rune

Working name **Loom** (binary `loom`). Plan only; no application code exists yet.
Written 2026-11-28 from the three sources plus live probes on this Mac mini (macOS 27.3, arm64, 12 cores, 24 GB).

## 0. What I verified on this machine (read first)

| Item | Finding | Consequence |
|---|---|---|
| `claude` | `/Users/dtrain/.local/bin/claude`, **2.1.326**, signed in (`apiKeySource: none`, subscription) | Primary provider. Everything below marked "verified" was run here. |
| `pi` | **Not on PATH.** `~/.pi/agent/{auth.json,settings.json,sessions}` exist (default provider `anthropic`, model `claude-opus-5-5`), so it was used here before. npm has `@earendil-works/pi-coding-agent` **1.7.0** (bin `pi`); I read its shipped docs, did not run it. | Brief's premise is wrong for pi. Default: overnight run installs it to a repo-local prefix (section 6, R2). pi protocol details are from docs, not from a live run. |
| Rust | **No `cargo`, `rustc`, `rustup`.** Rune pins toolchain `1.99.1` (exists on static.rust-lang.org). Xcode 27.2 present. | M0 must install rustup. Biggest schedule unknown is the cold Rune build. |
| `ffmpeg`, `dx`, `brew` | Absent | No `--video`; no hot reload. Use PNG strips and `cargo run`. |
| Rune | Cloned `dev` @ `7f12372ecb722e27dd97efaca56a1fc1698bc4bf` (2026-11-29). Pre-release, pin a rev. | Pin exactly this rev. |
| Disk | Internal 61 GB free, `/Volumes/Mini-External` 308 GB free, mounted | Build output goes external. |

Verified `claude` headless protocol (captures: `fixtures/` beside this file):

- **One-shot stream**: `claude -p --output-format stream-json --verbose --include-partial-messages`. Lines: `system/init` (session_id, model, tools, permissionMode), `system/status`, `stream_event` (Anthropic SSE: `content_block_delta` with `text_delta` / `thinking_delta` / `input_json_delta`), `assistant` (full message + per-message `usage`), `user` (tool_result), `rate_limit_event`, `result`.
- **Long-lived bidirectional**: add `--input-format stream-json`; write `{"type":"user","message":{"role":"user","content":[{"type":"text","text":"…"}]}}` per turn. A fresh `system/init` precedes every turn. Closing stdin exits 0.
- **Session identity**: `--session-id <uuid>` on first spawn, `--resume <uuid>` later (verified, including from a different cwd).
- **Permission prompts**: only with `--permission-prompt-tool stdio`. Then stdout carries `{"type":"control_request","request_id":…,"request":{"subtype":"can_use_tool","tool_name","input","description","permission_suggestions":[…],"tool_use_id"}}` and the app answers `{"type":"control_response","response":{"subtype":"success","request_id":…,"response":{"behavior":"allow","updatedInput":{…}}}}`. Without that flag the call is auto-denied (`system/permission_denied`).
- **Interrupt**: `{"type":"control_request","request_id":"x","request":{"subtype":"interrupt"}}` → `control_response`, then `result` with `terminal_reason:"aborted_streaming"`. Process exit code after an interrupted turn was 1: treat as benign.
- **Structured output**: `--json-schema '<schema>'` → `result.structured_output` is the parsed object. With stream-json it arrives as a `StructuredOutput` tool_use whose `input_json_delta`s stream (`{"say": "2`, ` + 2 = 4`, …), so a `say` field placed first can render live.
- **Usage**: `result.usage` is per turn (`input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`); `result.total_cost_usd` and `result.modelUsage` are **cumulative per process** (also gives `contextWindow`). `rate_limit_event.rate_limit_info` gives `status`, `resetsAt`, and `unifiedWindows.{five_hour,seven_day}.utilization`.
- **Flags that work**: `--system-prompt-file`, `--append-system-prompt-file`, `--permission-mode auto|acceptEdits|dontAsk|manual|plan|bypassPermissions`, `--effort low..max`, `--model haiku|sonnet|opus|fable`, `--tools "Read,Glob,Grep"` / `""`, `--setting-sources ""`, `--strict-mcp-config`, `--disable-slash-commands`, `--add-dir`, `--max-budget-usd`. `--bare` is unusable (it disables OAuth).

pi protocol (from its docs 1.7.0, **unverified live**): `pi --mode rpc` is long-lived JSONL; stdin commands `{"id","type":"prompt","message"}` (plus `streamingBehavior:"steer"|"followUp"` while running), `abort`, `get_session_stats`; stdout events `message_update` (`assistantMessageEvent.type: text_delta|thinking_delta|toolcall_*`, cumulative `usage:{input,output,cacheRead,cacheWrite,totalTokens,cost{total}}`), `tool_execution_start|update|end`, `message_end`, `agent_end`, `agent_settled`. Sessions: `--session-id <id>` opens-or-creates, `--session-dir <dir>`. Models `--model provider/id`, `--thinking off..max`. `--append-system-prompt <text|path>`. Split records on LF only. pi has **no per-tool permission prompts** and **no JSON-schema output**.

Rune facts the design relies on (from `README.md`, `ARCHITECTURE.md`, `crates/rune/README.md`, `crates/rune-kit/README.md`, `examples/README.md`):

- View is `fn view(&State, &mut Cx<State>) -> El`; handlers get `&mut State`. Single UI thread; **no file I/O on it**. Background work reaches the UI through `AppSpec::setup` (gives a `Waker`) and `poll(state, clock, tx)`.
- Debug builds get the headless CLI for free: `--snap out.png [--scene X] [--size WxH] [--theme dark|light] [--settle]`, `--tree tree.json`, `--list-scenes`, `--script s.json --strip strip.png`. Release needs the `tooling` feature. `on_ready` is skipped headless unless `--realtime`.
- Tests drive the real runtime: `App::new(spec).headless_runtime(size, env)`, `rt.find(key)`, `rt.pointer_down/up`, `rt.key(KeyEvent{..})`, `rt.frame(dt)`, `rt.elements()` (`ElementInfo{key,path,role,label,text,rect,…}`), `rt.accessibility_json()`. `headless_runtime` wires `poll` and `setup`.
- `rune-kit` already ships the pieces: `shell::{SplitView, Sidebar, SidebarRow(RowStatus), Toolbar, Page, PaneState}`, `Markdown` (streaming, GFM tables, syntax-coloured fences, selectable), `diff` (`diff::parse(git diff)`), `TextArea` (`.plain()` composer), `Dialog`, `Menu`, `Select`, `SegmentedControl::as_tabs()`, `Badge`, `Toast`, `Tree/FileTree`, `Table`, `Spinner`, `Progress`. Core has `ScrollSpec::stick_bottom()`, `virtual_rows`, `.streaming(true)` / `.reveal(..)` growth, `tx.open_folder`, `on_drop_files`, `Tx::open_path/reveal_path`, `rune-notify`.

## 1. Feature map

### 1.1 Projects beta feature → Loom

| Projects beta | Loom (local) |
|---|---|
| Project = one long-running coordinator conversation | Project folder on disk + `conversation.jsonl`; coordinator turns are `claude -p` one-shots with assembled context (section 2.4) |
| Sidebar **Projects** list, **New project** | Sidebar list of local projects; "New project" row |
| New project dialog: Name, "What do you want to work on?" (goal), Context (+ repos, files, folders, Drive) | Same dialog. Repos = local git checkouts picked with a folder dialog. Files/folders copied into the library. No Drive. |
| First-turn exploration + **Setup recommendations** | On create, one coordinator turn in propose-only mode → **Suggested threads** list (nothing auto-starts). Toggle in the dialog, default on only if a repo was added. |
| Routing: quick question answered in place; new work → new thread or the thread already in that area; several tasks → several threads; Claude says which | Coordinator envelope actions `start_thread`, `send_to_thread`, and `say` (section 2.4). Thread cards render in the conversation and open the thread. |
| **Suggested threads** list, arrow to start one, button to start all | `suggest_threads` action → card with per-item start and "Start all" (executed by the app with no model call) |
| Threads: separate sessions, own context, report back | One local CLI session per thread (`claude` stream-json or `pi --mode rpc`) |
| Cloud thread works on its own branch | Own git worktree + branch `loom/<tid>-<slug>` per (thread, repo) |
| Opens a PR, watches CI, auto-fix | **Review**: `git diff <base>...<branch>` in the kit Diff view; "Merge into <base>" (local), "Ask thread to fix" |
| Overview pane, **Threads** tab grouped: Ready for review / Waiting on you / Working / Landing / Idle / Resolved | Same six groups, local definitions (section 2.5) |
| Mark resolved, auto-resolve after last step or 7 days idle, Reopen | Same: menu item, after merge, 7-day sweep at launch and hourly |
| **Context** tab: files you added + files threads produced ("library") | `library/files` (yours) + `library/artifacts/<tid>` (thread outbox), one list with origin badges; Add context, Replace on name clash, Open, Reveal |
| **Scheduled tasks** tab (cloud routines) | Local schedules that fire while Loom is open (section 1.2) |
| Side-panel button with dot; desktop notifications (Claude posted, thread error, thread needs input; optional every turn; per-project off) | Same dot; `rune-notify` notifications when bundled as `.app`, Dock-less fallback = dot + toast; per-project setting |
| Open a thread: read messages, own message box, answer permission prompt, **Stop** | Thread view in the Overview pane with transcript, tool pills, permission card (Allow once / Allow for this thread / Deny), composer, Stop |
| Message in thread goes straight to it; conversation follow-up reaches it only if matched | Identical: thread composer bypasses the coordinator; conversation uses routing |
| Models: Threads model + effort; Coordinator model; per-task override by asking; per-thread model picker | Settings > General: provider + model + effort for threads, provider + model + effort for coordinator. `start_thread.model/effort/provider` override. Thread picker applies at the next process spawn. |
| Defaults: Opus everywhere, threads medium, conversation low | Same defaults for `claude`; tests use `haiku` + low |
| No context management: threads compact; conversation works from recent messages, recent threads, memory | CLI auto-compacts threads. Coordinator is stateless per turn by construction. |
| "Tune how Claude runs": propose-first, max N threads, shorter updates, etc.; saved to memory, not enforced | Saved to `memory/preferences.md` **and** two are enforced by the app: `max_parallel_threads` (default 3) and `require_go_ahead` (default off) |
| Auto mode; prompts live in the thread; approve once or for rest of thread | `--permission-mode auto` + `--permission-prompt-tool stdio`; "rest of thread" replies with the `permission_suggestions` session rule |
| Run a thread on your own computer; folder allow card; Worktree toggle | Every thread is this. Per-repo "Use worktree" toggle (default on); off = run in the folder itself with a warning about concurrent edits |
| Project memory (`MEMORY.md` index + files; remember/forget by asking; Settings > Memory > Auto memory) | Section 3 |
| Project instructions, ≤ 16,000 chars, sent to every new thread and the coordinator | `instructions.md`, hard limit in the editor, Save changes / Discard; coordinator edits arrive as a confirm card |
| Repositories every thread clones; `CLAUDE.md`, skills, agents, commands loaded | Local CLI in the worktree loads all of it natively, plus `.mcp.json`, hooks and permission rules (same as the doc's "thread on your computer") |
| Cloud environment: network, env vars, secrets, setup script | Per-project `setup_cmd` run in each new worktree and an `env` map (non-secret) in `project.json`; everything else inherited from the user's shell |
| Connectors, plugins, skills on the claude.ai account | Whatever the installed CLI already has configured. Coordinator runs with none (`--strict-mcp-config`, `--setting-sources ""`), matching "the project conversation itself has no connectors" |
| Settings: name, icon, goal; Coordinator; Threads; Instructions; Repositories; Environment; Usage; Memory; continue when limits reset; Restart Claude; Pause; Archive; Delete | All present as a full-window `shell::Page` with tabs General / Memory / Environment / Usage / Advanced |
| Usage: token use by thread and by the conversation | `usage.jsonl` ledger → table per thread + coordinator row; plus live five-hour / seven-day utilization from `rate_limit_event` |
| Usage limit: wait, auto-continue at reset (setting, default on) | Thread → Waiting on you (limit) with reset time; timer re-sends "continue" at `resetsAt` if the setting is on |
| Pause (stop everything, refuse messages), Resume | Interrupt + close every process, banner over the composer, schedules skipped |
| Archive / Unarchive, Delete | Move to `projects/.archive/`; Delete removes the project folder and (after an explicit confirm listing them) its worktrees. Branches are kept. |
| "Claude's replies aren't getting through" → Restart Claude | Coordinator turn timeout (120 s) or crash → banner + Restart (kills the turn, clears the queue) |
| Troubleshooting messages | Local set: CLI not found / not signed in / too old; worktree could not be created; ran out of context; reached the turn limit; lost process |
| "Give me a status update on every thread"; "list what each assumed" | Coordinator sees every thread's last report; `read_thread` action pulls a transcript digest for a follow-up turn |
| Threads use subagents, loops, workflows | Native CLI behaviour, untouched |

### 1.2 OUT (cloud-only), each with its local replacement

| Out | Why | Local replacement |
|---|---|---|
| Cloud sessions, sandboxes, "keeps working after you close the laptop" | No cloud | Local processes; `caffeinate -i` held while any thread is Working (setting, default on) |
| Mobile app, steering from phone, Remote Control | Needs Anthropic relay | None |
| Claude GitHub App, PR creation, CI watching, auto-fix, GitHub SSO setup | Cloud GitHub flow | Local branch + Review diff + local merge. Loom never pushes. |
| "Landing" = PR approved / merge queue | No PR | Landing = local merge in progress |
| Google Drive folders | Cloud | Local folders only |
| Cloud environments (network allowlist, network secrets, hosted setup script), self-hosted runners | Cloud infra | `setup_cmd` + `env` + inherited shell |
| claude.ai connectors/plugins/skills account toggles, per-thread connector switch | Account feature | CLI's own local config |
| Cloud scheduled tasks (routines) | Cloud | In-app scheduler, runs only while Loom is open (no launchd agent) |
| Sharing, org controls, plan gating, waitlist, 500 threads/day account cap | Account features | Single user; local safety fuse of 100 thread starts/day |
| "Continue in project" from a cloud session | Cloud sessions | Stretch: "Import local session" picks a `~/.claude/projects/**.jsonl`, coordinator reads a digest and proposes setup. Not in the overnight ladder. |
| Usage credits prompts | Billing | Show the CLI's error text verbatim |
| Trusted-devices setting | Remote Control | None |

## 2. Architecture

### 2.1 Repo and crates

Repo at `~/Developer/loom` (confirm `/Volumes/Mini-External` is mounted first). `CARGO_TARGET_DIR=/Volumes/Mini-External/Development/Builds/loom/target`. Evidence in `~/Developer/Results/loom/<run>/`.

```
loom/
  Cargo.toml              # workspace; rune + rune-kit pinned to rev 7f12372e…; the 8-entry [patch.crates-io] block copied from Rune's README
  rust-toolchain.toml     # channel = "1.99.1"
  crates/
    loom-core/            # no Rune dependency. model, store, hub, coordinator, memory, usage, git, schedule
      src/{model.rs, store.rs, hub.rs, thread_fsm.rs, coordinator/{prompt.rs,envelope.rs,exec.rs}, memory.rs, library.rs, usage.rs, git.rs, schedule.rs, report.rs}
    loom-engine/          # process + protocol layer
      src/{lib.rs, event.rs, jsonl.rs, proc.rs, claude.rs, pi.rs, probe.rs}
    loom-app/             # binary `loom`: Rune UI
      src/{main.rs, state.rs, bridge.rs, scenes.rs, theme.rs,
           view/{root.rs, sidebar.rs, conversation.rs, composer.rs, overview.rs, thread.rs, context.rs, review.rs, new_project.rs, settings/{general.rs,memory.rs,environment.rs,usage.rs,advanced.rs}}}
      tests/{ui_smoke.rs, ui_routing.rs, ui_thread.rs, ui_settings.rs}
    loom-fakeagent/       # binary `fakeagent`: deterministic stand-in for both CLIs
    loomctl/              # binary: drive the hub with no UI (doctor, project, send, status, record)
  fixtures/{claude/*.jsonl, pi/*.jsonl, scenarios/*.json, repos/}
  scripts/{verify.sh, snap_all.sh, check_tree.py, check_png.py, smoke_real.sh}
```

No async runtime: `std::process`, one reader thread per child stdout, one for stderr, `std::sync::mpsc`. Fewer dependencies, faster cold build. Deps: `serde`, `serde_json`, `toml`, `uuid`, `time`, `sha2`, `anyhow`.

### 2.2 Runtime shape

```
UI thread (Rune)                 Hub thread (loom-core)              children
view(&UiState) ── Command ──────▶ single owner of all project state ─▶ claude / pi processes
poll() ◀── UiEvent queue + Waker ─  persists to disk, runs FSMs      ◀─ AgentEvent via reader threads
```

- **Hub** is an actor: one thread, one `mpsc::Receiver<HubMsg>` where `HubMsg = Command(..) | Agent(SessionKey, AgentEvent) | Tick`. It is the only writer of project files, so memory and thread state never race.
- **Bridge** (`loom-app/src/bridge.rs`): the hub pushes `UiEvent`s into an `Arc<Mutex<VecDeque>>` and calls the `Waker` from `AppSpec::setup`; `poll` drains it into `UiState` and returns true only if something visible changed. This path works identically in a window and in `headless_runtime` tests.
- `Hub::step_blocking(timeout)` exists so tests and `loomctl` drive it synchronously.

### 2.3 Engine and provider abstraction (`loom-engine`)

```rust
pub struct Caps { pub structured_output: bool, pub permission_prompts: bool, pub steer_mid_turn: bool,
                  pub efforts: &'static [&'static str], pub cost_reported: bool }
pub trait Provider: Send + Sync {
    fn id(&self) -> &'static str;                       // "claude" | "pi"
    fn probe(&self) -> Probe;                           // path, version, signed_in, problems[]
    fn caps(&self) -> Caps;
    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent)) -> anyhow::Result<TurnEnd>;
    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>>;
}
pub trait Session: Send {
    fn send(&mut self, text: &str, mode: Delivery) -> anyhow::Result<()>;   // Now | Steer | FollowUp
    fn answer_permission(&mut self, req: &str, d: Decision) -> anyhow::Result<()>; // AllowOnce | AllowSession | Deny{msg}
    fn interrupt(&mut self) -> anyhow::Result<()>;
    fn close(&mut self);                                 // close stdin, wait 5 s, SIGTERM, 2 s, SIGKILL
}
pub struct SessionSpec { pub native_id: String, pub resume: bool, pub cwd: PathBuf, pub model: String, pub effort: String,
    pub permission_mode: String, pub brief_file: PathBuf, pub add_dirs: Vec<PathBuf>, pub env: Vec<(String,String)>, pub name: String }
```

Normalized stream, the only thing above the engine ever sees:

```rust
pub enum AgentEvent {
  SessionStarted { native_id: String, model: String },
  TurnStarted,
  TextDelta { block: u32, text: String },  ThinkingDelta { block: u32, text: String },
  StructuredDelta { partial_json: String },
  Message { blocks: Vec<Block> },                       // authoritative; Block = Text | Thinking | ToolUse{id,name,input}
  ToolStarted { id: String, name: String, input: serde_json::Value },
  ToolFinished { id: String, is_error: bool, excerpt: String },
  PermissionRequested { req: String, tool: String, input: serde_json::Value, description: String, session_rule: Option<serde_json::Value> },
  Usage { input: u64, output: u64, cache_read: u64, cache_write: u64, cost_usd: Option<f64>, context_window: Option<u64> },
  RateLimit { status: String, resets_at: Option<i64>, five_hour: Option<f32>, seven_day: Option<f32> },
  TurnEnded { reason: EndReason, final_text: String, structured: Option<serde_json::Value> }, // Completed|Interrupted|Error(String)|MaxTurns|UsageLimit
  Exited { code: Option<i32> },
  Raw { line: String },                                  // anything unrecognized: logged, never fatal
}
```

**Claude adapter** (verified shapes). Thread spawn:

```
claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages
       (--session-id <uuid> | --resume <uuid>) --model <m> --effort <e>
       --permission-mode <auto> --permission-prompt-tool stdio
       --append-system-prompt-file <thread>/brief.md --add-dir <project>/library --add-dir <project>/memory
       -n "<project>/<tid> <title>"            # cwd = worktree; env LOOM_ROLE=thread LOOM_THREAD_ID LOOM_OUTBOX
```

Mapping: `system/init`→SessionStarted+TurnStarted; `stream_event.content_block_delta` `text_delta`/`thinking_delta`/`input_json_delta`→deltas; `assistant`→Message (+ToolStarted per `tool_use`); `user.tool_result`→ToolFinished; `control_request/can_use_tool`→PermissionRequested (`session_rule` = the suggestion whose `destination=="session"`); `rate_limit_event`→RateLimit; `result`→Usage (tokens from `result.usage`, cost = `total_cost_usd` minus the last total seen in this process) then TurnEnded (`terminal_reason`: `completed`→Completed, `aborted_streaming`→Interrupted; `is_error`→Error; `subtype` containing `max_turns`→MaxTurns).

**pi adapter** (docs-derived, confirm in M8): `pi --mode rpc --session-id <tid> --session-dir <thread>/pi-sessions --model <provider/id> --thinking <lvl> --append-system-prompt <thread>/brief.md --no-approve`, cwd = worktree. `prompt` command per turn (`streamingBehavior:"steer"` when Working); `message_update.text_delta`→TextDelta; `tool_execution_start/end`→Tool events; `message_end` (assistant) `.usage`→Usage; `agent_settled`→TurnEnded (`aborted`→Interrupted); `abort` for interrupt. `Caps{structured_output:false, permission_prompts:false}`: UI shows an "unattended" badge on pi threads. Coordinator on pi: `pi --mode json --no-session --no-tools --system-prompt <file> "<prompt>"`, envelope taken from the last ```json fence, one repair retry.

**Process policy**: a thread's process lives for the turn plus a 120 s idle grace, then stdin is closed; the next message respawns with `--resume`. This keeps memory flat (many idle threads cost nothing) and makes crash recovery the same code path as normal operation.

Binary resolution: `config.toml` `providers.claude.bin` / `providers.pi.bin`, overridden by `LOOM_CLAUDE_BIN` / `LOOM_PI_BIN` (how tests inject `fakeagent`), default PATH lookup.

### 2.4 Coordinator

**Decision: stateless per turn, structured envelope, app executes.** Each coordinator turn is a fresh `claude -p` one-shot whose prompt the app assembles. Reasons: it is exactly what the docs describe ("works from recent messages, recent threads, and project memory rather than its full history"); "Restart Claude" becomes trivial; nothing depends on MCP, so pi can coordinate too; and every decision is a JSON object a fake CLI can return, which makes routing tests deterministic.

Invocation (cwd = project dir):

```
claude -p --output-format stream-json --verbose --include-partial-messages
       --system-prompt-file <app>/coordinator.md --json-schema <envelope schema>
       --model <coord model> --effort <coord effort> --tools "Read,Glob,Grep" --permission-mode dontAsk
       --setting-sources "" --strict-mcp-config --disable-slash-commands      # prompt on stdin; env LOOM_ROLE=coordinator
```

Prompt layout (static first so the one-hour prompt cache hits): system = coordinator rules + envelope contract. User message =

```
<project name=… goal=…/>
<instructions>…instructions.md…</instructions>
<memory_index>…MEMORY.md…</memory_index>
<preferences>…memory/preferences.md…</preferences>
<settings max_parallel=3 require_go_ahead=false default_provider=claude/>
<repos>name, path, base</repos>
<library>≤100 entries: path, origin, size</library>
<threads>id | title | state | repo:branch | age | last report (≤300 chars)</threads>   # non-resolved + 10 most recent resolved
<recent_conversation>last 20 entries, ≤8,000 chars</recent_conversation>
<event type="user_message|thread_reports|project_created|schedule_fired|thread_digest">…</event>
```

Envelope (flat objects, `say` first so it streams; this exact flat shape was accepted by `--json-schema` here):

```json
{ "say": "markdown for the user; empty string = stay silent",
  "actions": [
    {"type":"start_thread","title":"Fix flaky login test","prompt":"full self-contained brief","repo":"auth","base":null,"kind":"code","provider":null,"model":null,"effort":null},
    {"type":"send_to_thread","thread":"t-0003","message":"…"},
    {"type":"suggest_threads","items":[{"title":"…","prompt":"…","repo":"auth"}]},
    {"type":"remember","file":"decisions.md","title":"Release moved to Friday","hook":"one-line index entry","content":"…","kind":"decision"},
    {"type":"forget","file":"decisions.md","title":"Release moved to Friday"},
    {"type":"set_thread_state","thread":"t-0003","state":"waiting_on_you|idle|resolved","reason":"asked which DB to target"},
    {"type":"stop_thread","thread":"t-0003"},
    {"type":"read_thread","thread":"t-0003"},
    {"type":"propose_instructions","content":"full replacement text"},
    {"type":"schedule","title":"Weekly dep report","prompt":"…","cron":"0 9 * * 1"} ] }
```

Routing is therefore: **answered in place** = `say` only; **new thread** = `start_thread` (one per unrelated task); **existing thread** = `send_to_thread`. The system prompt tells it to prefer an existing non-resolved thread working in the same area and to say which thread took the work.

Executor (`coordinator/exec.rs`) validates before acting; an invalid action becomes a system note in the conversation, never a crash:

- `start_thread`: `repo` must be in `project.repos` (or null for `kind:"research"`); if `require_go_ahead`, it is converted to a suggestion; if running ≥ `max_parallel_threads`, the thread is created `Queued`.
- `send_to_thread`: unknown or resolved id → reopen if resolved, else note. Delivery `Steer` if Working, `Now` otherwise.
- `read_thread`: app builds a digest (last 3 reports + last 40 transcript events, ≤6,000 chars) and immediately runs a follow-up turn with `event type="thread_digest"`; at most 2 hops per user message.
- `propose_instructions`: rendered as a card with Apply / Dismiss. Never applied silently (section 6, R9).
- `remember` / `forget`: section 3.

Turn queue: one FIFO per project, one turn at a time. User messages jump ahead of thread reports; reports that arrive within 2 s or during a running turn are batched into one `thread_reports` event. Timeout 120 s → one retry → banner. Every turn is written to `coordinator/turns/<n>.json` (prompt, raw envelope, executed actions, usage) for audit and tests.

### 2.5 Threads

Start sequence: allocate `t-000N` → write `thread.json` → `git -C <repo> worktree add -b loom/<tid>-<slug> <worktree_root>/<repo>/<tid>-<slug> <base>` (base = `start_thread.base` or the repo's default branch; research threads get `threads/<tid>/work/`) → run `setup_cmd` if set → compose `brief.md` → spawn → send the prompt.

`brief.md` (snapshotted per thread) = project name and goal, `instructions.md`, `MEMORY.md` index plus the absolute memory path ("open other files when you need them; never write there"), the worktree/branch/base facts, "commit your work on this branch; never push, never touch other worktrees", the outbox path for deliverables, and the report contract:

````
End every turn with exactly one block:
```loom-report
{"status":"done|needs_input|blocked|in_progress","summary":"<=600 chars","question":null,
 "verify":"commands you ran and their result line","files":["names you wrote to $LOOM_OUTBOX"],
 "remember":[{"title":"…","kind":"decision|requirement|pitfall|preference|reference","content":"…","explicit":false}]}
```
````

On `TurnEnded` the hub: parses the block (`report.rs`; absent → `status:"in_progress"` heuristics: last 600 chars as summary), strips it from the displayed text, saves `reports/<turn>.md`, ingests the outbox into the library, appends a usage row, computes git facts (`commits_ahead`, `dirty`), steps the FSM, and enqueues a `thread_reports` coordinator event.

State machine (`thread_fsm.rs`, pure `step(state, event) -> (state, effects)`):

| Overview group | Local definition |
|---|---|
| Working | Process in a turn, or `Queued` behind the parallel cap (shown with a "queued" badge) |
| Waiting on you | Open permission request; report `needs_input` / `blocked`; turn error; usage limit; merge conflict; coordinator `set_thread_state` |
| Ready for review | Report `done` and (`commits_ahead > 0` or `dirty`) |
| Landing | User pressed Merge; merge running |
| Idle | Report `done` with no changes, or interrupted, or app restarted mid-turn |
| Resolved | Menu action, successful merge, coordinator `set_thread_state resolved`, or 7 days without activity. Reopen → Idle. |

Merge (never pushes, never forces): only enabled when the repo's main checkout is clean and on `<base>`; runs `git merge --no-ff loom/<tid>-…` there; on conflict `git merge --abort`, thread → Waiting on you with the conflicting paths and an "Ask thread to rebase" button that sends the thread a message. Otherwise the Review screen offers "Copy merge command".

### 2.6 On-disk layout

Root `LOOM_HOME`, default `~/Library/Application Support/Loom`. Plain files and JSONL only; no database.

```
config.toml                         # providers.{claude,pi}.bin, worktree_root, defaults, keep_awake
state.json                          # last project, pane widths, theme
logs/loom.log
projects/<slug>/
  project.json                      # {id,name,icon,goal,status:"active|paused|archived",created,
                                    #  coordinator:{provider,model,effort}, threads:{provider,model,effort,permission_mode},
                                    #  max_parallel_threads,require_go_ahead,auto_continue_on_limit,notifications:"default|every_turn|off",
                                    #  repos:[{name,path,base,use_worktree,setup_cmd}], env:{}, next_thread:7}
  instructions.md                   # ≤16,000 chars
  conversation.jsonl                # {n,ts,kind:"user|coordinator|thread_card|suggestions|proposal|system",text?,thread?,items?,turn?}
  coordinator/turns/<n>.json
  memory/{MEMORY.md, preferences.md, <topic>.md, inbox.jsonl, .history/<ts>-<file>}
  library/{index.json, files/…, artifacts/<tid>/…}   # index: [{id,path,origin:"user|thread",thread?,size,sha256,added}]
  schedules.json                    # [{id,title,prompt,cron,enabled,last_run,next_run}]
  usage.jsonl                       # {ts,scope:"coordinator|thread",thread?,provider,model,input,output,cache_read,cache_write,cost_usd?}
  threads/<tid>/
    thread.json                     # {id,title,state,reason?,provider,native_session_id,model,effort,kind,repo?,base?,branch?,worktree?,
                                    #  origin:"coordinator|user|schedule",created,updated,resolved_at?,turns,memory_rev,git:{ahead,dirty}}
    brief.md  prompt.md
    transcript.jsonl                # normalized AgentEvents + user messages; the UI's source of truth
    raw.jsonl                       # raw CLI stdout (debug; capped at 50 MB)
    reports/<turn>.md  outbox/  work/  pi-sessions/
```

Worktrees live at `config.worktree_root`, default `~/Developer/Worktrees` when that folder exists (it does here), else `LOOM_HOME/worktrees`. The CLIs keep their own native transcripts where they always do; Loom never parses those.

### 2.7 UI

One window, `rune_kit::shell::SplitView`: **sidebar** (projects, New project, Archived section, provider status footer) · **main** (toolbar with project name, pause banner, gear; conversation transcript on `ScrollSpec::stick_bottom()` + `virtual_rows`, coordinator text via `Markdown::streaming`; thread cards; suggestion cards; composer `TextArea.plain()` with Send/Stop) · **inspector** = Overview pane (`SegmentedControl.as_tabs()`: Threads | Context | Scheduled; a thread row opens the thread view in place with a back button). Full-window `shell::Page`s for Settings and Review. Theme from `Kit::from_palette` (own neutral palette + one accent; not the OpenCode brand theme), light and dark.

Stable keys are part of the contract with the tests: `sidebar/new`, `sidebar/project:<slug>`, `conv/list`, `conv/entry:<n>`, `conv/thread-card:<tid>`, `conv/suggest:<n>/start:<i>`, `conv/suggest:<n>/start-all`, `composer/input`, `composer/send`, `composer/stop`, `overview/toggle`, `overview/dot`, `overview/tab:<threads|context|scheduled>`, `overview/group:<state>`, `overview/thread:<tid>`, `thread/back`, `thread/entry:<n>`, `thread/perm:<req>/<allow|allow-session|deny>`, `thread/composer/input`, `thread/stop`, `thread/menu/<resolve|reopen|review|reveal>`, `context/add`, `context/item:<id>`, `review/merge`, `settings/tab:<name>`, `settings/instructions/input`, `settings/memory/file:<name>`, `settings/usage/row:<tid|coordinator>`, `banner/<paused|restart|cli-missing>`.

Scenes (`AppSpec::scenes`, fixture state, no processes): `empty`, `new-project`, `conversation`, `suggestions`, `overview-groups`, `thread-open`, `permission`, `context`, `review`, `settings-general`, `settings-memory`, `settings-usage`, `paused`, `cli-missing`.

## 3. Memory design

**Shape** (parity with the docs): `memory/MEMORY.md` is an index, one line per entry `- [Title](file.md#anchor) — hook`; topic files hold `## Title` sections with a `kind` line. Fixed files to start: `decisions.md`, `requirements.md`, `pitfalls.md`, `preferences.md`, `reference.md`; the coordinator may name new ones.

**Single writer.** Only the hub writes memory. Threads and the coordinator only propose. Every write first copies the old file to `.history/<ts>-<file>` (undo from Settings > Memory), then rewrites the section and regenerates the matching `MEMORY.md` line.

**Capture**, three inlets:

1. *Explicit, in the conversation* ("remember that…", "forget…"): coordinator emits `remember` / `forget`; applied immediately.
2. *From threads*: the `remember` array of `loom-report`. `explicit:true` (the user asked that thread to remember) is applied immediately. Others land in `memory/inbox.jsonl` and ride along in the next `thread_reports` coordinator event; the coordinator accepts (emits `remember`, possibly merged or reworded), or ignores. This is the curation gate that stops parallel threads from filling memory with noise.
3. *Coordination preferences* ("run at most two", "shorter updates", "propose first"): `remember` into `preferences.md`; when the text maps to an enforced setting the coordinator also says so and the app updates `max_parallel_threads` / `require_go_ahead`.

**Curation.** On write, `exec.rs` dedupes by normalized title within a file (same title = replace section). Budget: index ≤ 150 lines / 8,000 chars. Past it (or weekly), the hub runs a `curate` one-shot: input = all memory files; output = `{"files":[{"file","content"}],"index":"…"}` under `--json-schema`; applied automatically with history snapshots and a "Memory was tidied · Undo" toast. Users can read, edit and delete files directly in Settings > Memory ("Auto memory" list); edits go through the hub like any other write.

**Injection.**

- Coordinator: full `MEMORY.md` and full `preferences.md` in every turn; it can `Read` topic files on demand (cwd is the project dir).
- New thread: `brief.md` embeds the index and the memory directory path, and the directory is passed with `--add-dir`. `thread.json.memory_rev` records the index hash.
- Running thread: unchanged mid-turn (parity: changes reach new threads). When a thread is next messaged and the index hash differs from its `memory_rev`, the hub prepends `<memory_update>` with the added and removed index lines. Cheap, and better than the cloud behaviour.
- Kept separate from Claude Code's own auto-memory under `~/.claude/projects/…/memory`, which the CLI continues to manage for itself.

## 4. Verification harness

One entry point, `scripts/verify.sh [mN|all]`, writes `~/Developer/Results/loom/<run>/verify.json` (`{check_id: {pass, detail}}`) and `scorecard.md`. **Hillclimb rule**: the score is the count of passing checks; a milestone closes only when its checks pass and no earlier check regresses (`verify.baseline.json` ratchet, committed with each milestone tag).

**L0 Unit** (`cargo test -p loom-core -p loom-engine`): envelope parse/validate, executor guards, FSM table, report-block parser, memory writer + history, prompt assembly against golden files, cron next-fire, usage delta math, JSONL framing (LF-only split, U+2028 inside strings), adapter mapping against captured real streams in `fixtures/claude/`.

**L1 Fake CLI** (`fakeagent`): one binary that speaks claude stream-json when invoked with `-p` and pi RPC when invoked with `--mode rpc`. Selected through `LOOM_CLAUDE_BIN` / `LOOM_PI_BIN`. Scenario file (`FAKEAGENT_SCENARIO`):

```json
{"rules":[
  {"when":{"role":"coordinator","event":"user_message","contains":"2+2"},
   "envelope":{"say":"4","actions":[]}},
  {"when":{"role":"coordinator","contains":"flaky login"},
   "envelope":{"say":"Started t-0001.","actions":[{"type":"start_thread","title":"Fix flaky login","prompt":"…","repo":"demo","kind":"code"}]}},
  {"when":{"role":"thread","turn":1},
   "script":[{"text":"Working…","delay_ms":20},{"tool":"Bash","input":{"command":"touch fix.txt"},"ask_permission":true},
             {"fs":{"write":"fix.txt","content":"ok"}},{"git_commit":"fix"},{"outbox":{"name":"notes.md","content":"…"}},
             {"report":{"status":"done","summary":"Fixed","remember":[{"title":"Login test needs TZ=UTC","kind":"pitfall","content":"…"}]}}]},
  {"when":{"role":"thread","turn":2},"script":[{"text":"slow…","repeat":500,"delay_ms":10}]} ]}
```

It honours `--session-id` / `--resume`, emits `control_request` and waits for the response, obeys `interrupt`, reports fixed usage numbers, can exit with a code or emit a `rate_limit_event` with `status:"rejected"`, and logs every invocation (`argv`, env `LOOM_*`, stdin) to `FAKEAGENT_LOG/<n>.json` so tests assert what the app actually sent.

**L2 Routing and lifecycle, no UI** (`cargo test -p loom-core --test hub_*`, hub + fakeagent + a temp git repo): quick question → no thread, one coordinator entry; new work → thread dir, worktree, branch, card; follow-up → second invocation of the same thread carries `--resume <same id>`; three tasks → three threads; cap 2 → third is Queued then starts; `require_go_ahead` → suggestion, then "start all"; permission ask → Waiting on you → allow → Working; Stop → Interrupted → Idle; thread report → coordinator turn contains the summary; inbox memory accepted → file + index + history; pause kills children and refuses sends; hub restart mid-turn → thread Idle and resumable; merge clean → Resolved; merge conflict → Waiting on you; usage rows match fake numbers; limit event → waits and auto-continues at `resetsAt` (fake clock).

**L3 Rune headless.**

- *Driven tests* (`loom-app/tests/ui_*.rs`): `App::new(spec).headless_runtime((1280,800), Env::new(true, 2.0))` with a real hub and fakeagent. Helper `pump_until(&mut rt, |rt| pred, 5 s)` loops `rt.frame(1.0/60.0)` + 2 ms sleep (child processes run on wall time, the Rune clock is virtual). Flow tests: click `sidebar/new`, type name and goal, submit; type into `composer/input`, Enter; assert `conv/thread-card:t-0001` exists and `overview/group:working` contains `overview/thread:t-0001`; open it; click `thread/perm:…/allow`; assert it moves to `overview/group:ready_for_review`; open Settings, edit instructions past 16,000 chars and assert the counter blocks Save. Also assert `rt.accessibility_json()` names every control.
- *Static scenes* (`scripts/snap_all.sh`): for each scene × {light, dark}: `loom --scene <s> --snap <s>-<theme>.png --tree <s>.json --settle --size 1280x800 --scale 2`. `check_tree.py` asserts required keys per scene, no zero-area rects for keyed elements, no `text_cut` on labels, nothing outside the window. `check_png.py` asserts size, non-blank (luma variance), and compares to the previous milestone's image with a tolerance to flag unintended change.
- *Scripted strips*: `loom --scene conversation --script fixtures/scripts/open_thread.json --frames 90 --every 6 --strip open_thread.png` for interaction filmstrips (pane open, thread open, dialog).
- *Agent eyes*: at each UI milestone the agent opens the PNGs and scores a fixed rubric into `visual.json` (clipping, overlap, contrast in both themes, empty states, alignment to a 4 pt grid). Rubric failures are checks like any other.

**L4 Real CLI smoke** (`scripts/smoke_real.sh`, opt-in `LOOM_REAL=1`, `haiku` + low effort, `--max-budget-usd 0.25` per call, throwaway repo in the scratch folder, run through `loomctl` so no window is needed):

| Id | Check |
|---|---|
| R1 | `loomctl doctor`: claude found, version ≥ 2.1.280, signed in; pi reported present or absent without failing |
| R2 | "What is 2+2?" → answered in place, zero threads, usage row > 0 tokens |
| R3 | "Create hello.txt containing hi in the demo repo and commit it" → one thread; worktree on `loom/t-0001-*` has the commit; state Ready for review |
| R4 | Follow-up "also add a trailing newline test" → `send_to_thread` to t-0001, same native session id |
| R5 | "Remember the release moved to Friday" → `decisions.md` + index line; next new thread's `brief.md` contains it |
| R6 | Permission: thread in `manual` mode asked to write a file → PermissionRequested → allow → file exists |
| R7 | Interrupt a long turn → Interrupted within 5 s; next message resumes the same session |
| R8 | Kill `loomctl` mid-turn, restart → thread Idle, resume works |
| R9 | Two threads on one repo at once → distinct worktrees and branches, no cross-talk |
| R10 | pi thread streams text and records usage (skipped with a recorded reason if pi is absent) |

Plus one windowed launch at the end: start `loom`, capture the window with `screencapture`, confirm it presents.

## 5. Milestone ladder (one overnight run, ~8 h)

Each milestone ends with `scripts/verify.sh mN` green, a commit, and tag `mN`. Estimates are agent wall time including builds. While any cold cargo build runs, write the next crate.

| # | Time | Scope | Acceptance |
|---|---|---|---|
| **M0** Scaffold + Rune proof | 0:00–0:40 | Install rustup (toolchain 1.99.1). Workspace, pinned Rune + patch block. `loom-app` = SplitView with fake sidebar rows, a streaming-Markdown transcript, a composer. `fakeagent` skeleton started during the build. Spikes S1–S5. | `loom --snap` PNG non-blank and `--tree` contains `composer/input`; one `headless_runtime` test types "hi" + Enter and finds the echoed entry, delivered through the bridge queue from another thread |
| **M1** Engine | 0:40–1:30 | `loom-engine`: JSONL, proc, claude adapter, probe; `fakeagent` claude mode; `loomctl oneshot/session/doctor`. Spikes S6–S10. | L0 adapter tests green on captured fixtures; fake: multi-turn, permission, interrupt, resume; real: `loomctl oneshot --model haiku "Reply PONG"` shows deltas, usage > 0; real permission + interrupt round trips |
| **M2** Usable chat | 1:30–2:15 | Store, hub, bridge. Project create/list/open. Coordinator turns with envelope, `say` streaming, answer-in-place only. Sidebar + conversation + composer live. **First usable app.** | UI test: new project → ask → streamed reply persisted across restart; real R1, R2; scenes `empty`, `new-project`, `conversation` snap clean |
| **M3** Threads | 2:15–3:30 | Executor (`start_thread`, `send_to_thread`), worktrees, thread sessions, brief + report contract, thread cards, thread view (transcript, tool pills, permission card, composer, Stop). **Core product.** | L2 routing matrix green; UI test of the full flow incl. permission; real R3, R4, R6, R7 |
| **M4** Overview | 3:30–4:15 | FSM, six groups, report → coordinator loop, suggestions (+ start all), resolve/reopen, 7-day sweep, queue + parallel cap, dot + toasts, crash recovery | L2 lifecycle tests; scenes `overview-groups`, `suggestions`, `thread-open`, `permission`; real R8, R9 |
| **M5** Standing context | 4:15–5:00 | Instructions editor (16k limit, save/discard, proposal card), memory (three inlets, history, injection, `memory_update`), Settings General (models, effort, provider, toggles) and Memory | Memory L0/L2 tests; UI settings test; real R5; scenes `settings-general`, `settings-memory` |
| **M6** Library + review | 5:00–5:40 | Context tab: add files/folders (copy, skip dotfiles and `node_modules`, Replace prompt), outbox ingestion, open/reveal. Review page with kit Diff, local merge, conflict path | L2 library + merge tests; scenes `context`, `review`; UI test adds a file via scripted `file-dialog` |
| **M7** Usage + lifecycle | 5:40–6:20 | Usage ledger and Settings > Usage (per thread, coordinator, plan meters), limit wait + auto-continue, pause/resume, archive, delete, Restart Claude, `caffeinate`, CLI-missing banners | L2 limit/pause tests on fake clock; scenes `settings-usage`, `paused`, `cli-missing` |
| **M8** pi | 6:20–7:00 | pi install to `.tools/pi` (R2), probe, RPC adapter, `fakeagent` pi mode, provider pickers, pi coordinator fallback (fenced JSON) | Fake pi L2 pass; real R10 or a recorded skip with the exact failure |
| **M9** Schedules + polish | 7:00–7:40 | `schedule` action, Scheduled tab, timer; notifications; visual rubric hillclimb on all scenes in both themes | Cron L0; schedule fires a thread under fake clock; rubric ≥ 90% |
| **M10** Wrap | 7:40–8:00 | `verify.sh all`, full real smoke, release build with `tooling`, `.app` bundle to `/Volumes/Mini-External/Development/Builds/loom/`, `REPORT.md` with scorecard, screenshots, known gaps | Report exists; every failing check has a written cause |

Cut order if behind: M9 schedules → M8 pi (leave the adapter stubbed behind the trait) → M6 merge button (keep the diff) → M7 archive/delete. Never cut L2 tests for something already built.

Spikes (resolve in M0/M1, each ≤ 10 min, record the answer in `SPIKES.md`):

| # | Unknown | Fallback if it goes badly |
|---|---|---|
| S1 | Rune at the pinned rev builds on macOS 27.3 with 1.99.1; cold build time | `RUNE_GPU_BACKEND=wgpu`; then the README's measured rev `cce775da4`; if still dead, continue M1–M2 core + `loomctl` and report |
| S2 | `headless_runtime` + background thread → `poll` delivery works as documented; `Env` constructor shape | Drive the hub synchronously inside the test and inject `UiEvent`s directly |
| S3 | `TextArea` in tests: typing via `rt.key(Key::Text)`, Enter submits, Shift+Enter newline | Use `on_key` interception on the composer |
| S4 | `SplitView` + inspector + `Markdown::streaming` + `virtual_rows` + `stick_bottom` compose without layout traps (`min_h(0)`, growth stack) | Plain `col().scroll()` without virtualization for the first pass |
| S5 | `--script` against live processes (`--realtime`) | Keep scripts for fixture scenes only; dynamic flows stay in `headless_runtime` tests |
| S6 | `--permission-mode auto` really avoids prompts for the chosen thread model on this account | `acceptEdits` + stdio prompts surfaced in the UI |
| S7 | `AskUserQuestion` in stream-json: does it arrive as `can_use_tool`, and what answer shape does it want | `--disallowed-tools AskUserQuestion`; the brief already tells threads to ask in the report |
| S8 | Shape of a real usage-limit stop (`rate_limit_event.status`, `result` fields) | Treat any `is_error` result whose text mentions a limit plus the last `resetsAt` as UsageLimit; covered by fake fixture |
| S9 | Plugins and CLAUDE.md still load in the coordinator despite `--setting-sources ""` (init listed 4 plugins, 7 agents); any effect on envelope reliability | Add `--safe-mode`; confirm auth still works |
| S10 | "Allow for this thread" response shape (`updatedPermissions` from `permission_suggestions`) | Keep an in-app allowlist per thread and auto-answer matching requests |
| S11 | Notifications from an unbundled binary | Dot + toast only until M10's `.app` bundle |
| S12 | pi: install, `pi auth check --provider anthropic --json`, RPC round trip, resume by `--session-id` | Ship claude-only; pi shown as "not installed" |

## 6. Risks and open questions, with defaults

| # | Risk / question | Default so the build never blocks |
|---|---|---|
| R1 | **No Rust toolchain on this Mac.** | Install rustup non-interactively to the standard `~/.rustup` / `~/.cargo`; build output on the external drive. This is the one machine-level install the run cannot avoid. |
| R2 | **`pi` is not on PATH**, contrary to the brief. | Do not touch the global PATH. `npm i --prefix <repo>/.tools/pi @earendil-works/pi-coding-agent`, point `LOOM_PI_BIN` at it for tests, reuse the existing `~/.pi/agent` login. In the app, pi simply shows "not installed" until it is on PATH or configured. Derek installs globally if he wants it. |
| R3 | Rune is pre-release; APIs in the README may differ from the code at the pinned rev. | Pin one rev for the whole run. Copy patterns from `examples/` and `crates/rune-kit/examples/shell.rs` rather than from prose. If a kit component misbehaves, hand-build it from `el()/text()` and move on. |
| R4 | Cold build time is unknown and could eat M0. | Start the build first, write `loom-engine` and `fakeagent` (no Rune dep) meanwhile; `loom-core` and `loomctl` never depend on Rune, so M1–M2 logic proceeds regardless. |
| R5 | CLI protocol drift (2.1.326 today). | Tolerant adapter: unknown lines become `Raw`. Fixtures are version-tagged. `loomctl doctor` records versions. Minimum claude 2.1.280. |
| R6 | Permission default for unattended threads. | `auto` with prompts surfaced; fall back to `acceptEdits`. `bypassPermissions` is never a default, only a per-project opt-in with a warning. |
| R7 | Coordinator: stateless one-shot vs a resumed long session vs MCP tools. | Stateless + `--json-schema` envelope (reasons in 2.4). Cost: each turn re-sends context; mitigated by cache-friendly ordering and low effort. |
| R8 | Local merges touch the user's real repo. | Merge only into a clean checkout on the base branch, `--no-ff`, abort on conflict, never push, never force, never delete branches. Deleting worktrees needs an explicit confirm. |
| R9 | Prompt injection: library files and thread reports flow into coordinator prompts, whose output starts processes. | Executor allowlists (`repo` ∈ project repos; paths confined to project and worktree roots); instructions changes need a click; memory writes are versioned; coordinator tools are read-only; hard parallel cap and daily fuse. |
| R10 | Real smoke tests spend plan usage overnight. | `haiku`, low effort, `--max-budget-usd 0.25` per call, ~15 calls. The fake CLI carries all volume testing. |
| R11 | Schedules only fire while the app is open; Mac sleep stops threads. | Accept. `caffeinate -i` while threads work. No launchd agent in v1. |
| R12 | Threads inherit the user's local hooks, MCP servers, plugins and `CLAUDE.md`. | Intended (it is the doc's local-thread behaviour). The coordinator stays isolated. |
| R13 | Cost numbers are API-equivalent, not what a subscription pays. | Show tokens first, cost labelled "API-equivalent", plus the real five-hour / seven-day utilization from `rate_limit_event`. |
| R14 | Data location: internal disk has 61 GB free. | `LOOM_HOME` on the internal disk (small files), worktrees under `~/Developer/Worktrees` (external), builds external. All three configurable. |
| R15 | Multi-repo threads. | One writable worktree per thread (the repo named in `start_thread`); other project repos passed read-only with `--add-dir`. A thread needing two writable repos is split into two threads by the coordinator. |
| R16 | App name and icon. | "Loom", a letter-mark icon. One constant to rename. |
| R17 | First-project auto-turn spends usage without being asked. | Propose-only suggestions, and only when a repo was added; a checkbox in the dialog turns it off. |
| R18 | Enforcing `max_parallel_threads` deviates from the docs (there it is only a preference). | Enforce. A local machine has finite CPU and one plan; a hard cap is the honest local behaviour. Default 3. |
