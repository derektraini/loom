# Cross-review: "Local Projects" plan vs my "Loom" plan

Reviewed: `/Users/dtrain/.t3/scratch/2026-11-29-research-and-plan-only-do-2198c66d/PLAN.md` (129 lines). No `fixtures/` folder exists beside it, so its probe evidence is prose only; mine has two capture files.

## The one finding that decides the base

**Its opening premise overrides a product decision in the brief.** Its second paragraph reads "local means local inference as well", then disables Claude inference ("disable inference with its current first-party configuration") and allows pi only with "a verified on-machine model". The brief says the opposite in three places: the app "drives the `claude` and `pi` CLIs already installed and signed in on the user's PATH, inheriting their auth"; the environment section asks how each CLI "reports token usage"; the deliverable requires "real-CLI smoke tests". Inheriting a sign-in is meaningless if inference is off. "Local-only, no cloud" in the brief means no cloud *product* features (cloud sessions, sharing, GitHub App), which the brief itself lists as the OUT examples.

Consequences inside its own plan:

- §2 "Workspace and safety" requires OS confinement with "no external network" and says "if confinement, effective tool gating, or model locality cannot be proven, do not spawn the risky run". On this Mac (no local model, Claude signed in to claude.ai) that means **no coordinator turn and no thread ever runs**.
- Its own fallback is "working manual project/thread management and a clearly labeled fixture demo". That is not a recreation of Projects; it is a shell.
- Verification lane 3(c) and the §6 row "genuine offline model generation remains an explicit release gate" guarantee the morning report says "blocked" for the core feature.

There is a valid kernel: the app should say plainly that prompts and project text go to the model provider through the user's own CLI. My plan never states that. The merged plan should add a one-line disclosure in the New project dialog and in Settings, and list "hosted inference via the signed-in CLI" as a confirmed assumption for Derek, not re-decide it.

## 1. What it got right that I missed or got wrong

| Their section | Point | My plan's gap |
|---|---|---|
| §2 provider table, "Model / usage" | `modelUsage` and `total_cost_usd` are cumulative **across resume**, not just per process; keep checkpoints and compute non-negative deltas | **I was wrong.** My §0 and §2.3 say "cumulative per process" and subtract "the last total seen in this process". My own probe shows it: the same session returned 0.00072 → 0.00093 → 0.00111 over three separate processes. My delta would double-count after every respawn. Fix: persist the last total per native session in `thread.json`. |
| Evidence table, Claude row | `result.subtype=success` can arrive with `is_error=true` and exit 1 | I map `is_error` to Error but never say it outranks `subtype`. State the order: exit code and `is_error` first. |
| §2 "Provider boundary" | Resolve the executable once; "Finder PATH is not assumed to match T3" | **Missed entirely.** `claude` lives in `~/.local/bin`, which a Finder-launched `.app` does not have on PATH. My M10 bundle would launch and report "CLI not found". Need login-shell resolution cached as an absolute path, plus a minimal-PATH launch test. |
| §2 "Provider boundary" | Kill process groups; parent-liveness pipe; fence late events by run ID | My `close()` handles the happy path only. A crashed app leaves children mid-turn, and a late event from a stopped run could mutate a newer one. |
| §2 "Coordinator" | Persist the user message first; unique `(message_id, action_index)` so a batch never launches twice; "never automatically replay a side-effecting task" after an ambiguous crash | I write `coordinator/turns/<n>.json` but define no idempotency key or recovery rule. |
| §2 "Coordinator" | After one failed repair, show a manual **Answer here / New / Existing** choice with the text intact | My fallback is a banner. Theirs keeps the product usable when the envelope fails. |
| §2 "Coordinator" | "don't recursively spawn work from reports without a pending approved plan" | My `thread_reports` turns may emit `start_thread` with no depth limit: a runaway loop on the user's plan. |
| §2 "Workspace and safety" | `-c core.hooksPath=/dev/null` on `worktree add`; resolve base to a commit OID once; no fetch; serialize per repo; unborn-HEAD handling | Mine names the command and nothing else. |
| §2 architecture paragraph | Coalesce text deltas about every 32 ms; never coalesce final, permission or error events | I push every delta through the bridge. |
| §3 memory | Tombstone on forget so the same event cannot be re-extracted; per-project memory off switch (the docs have one); snapshot hash for "what did this thread know?" | I have `brief.md` snapshots but no tombstones and no off switch. |
| §4 | Result states `pass / fail / blocked:<reason> / deferred`; "a fixture cannot turn a blocked live test green"; acceptance IDs F1–F10 | My `verify.json` is pass/fail only, so a skipped pi test and a failed one look alike. |
| §5 M0 | Toolchain under a private build prefix, no shell-profile edits; 65 minutes | I install to `~/.rustup` and budget 40 minutes for an unmeasured cold build. Theirs is lighter on Derek's machine and more honest on time. |
| Evidence table | `claude auth status --json`; they ran pi 1.7.0 RPC live (`get_state`, `get_session_stats`) | My `probe()` does not say how it detects sign-in, and my pi section is docs-only. |
| OUT list, GitHub row | Landing by observation: refresh detects the branch is reachable from base | Safer default than my in-app merge and cheaper to build. |

## 2. What is wrong, risky, or unbuildable overnight

1. **Inference disabled by design** (above). Fatal against the brief.
2. **Confinement is self-defeating** (§2 "Workspace and safety"). Workers are denied "shared Git metadata writes", but a linked worktree commits by writing objects and refs into the main repo's `.git`. A confined worker cannot commit. Tuning a `sandbox-exec` profile so `claude` still reaches its keychain and session storage is a multi-hour task of its own.
3. **"No arbitrary shell by default"** means a coding thread cannot run tests. `--safe-mode` on workers drops `CLAUDE.md` and skills, which the docs say threads load; the plan then re-implements repo guidance by hand in a "prompt packet". More work for less fidelity. Banning provider subagents contradicts the launch article.
4. **Lane 3(b), "local scripted model transport"**: a fake Anthropic Messages SSE server plus the equivalent for pi, in a disposable HOME. That is a second fake at the wrong layer. It costs hours and proves less than a fake CLI plus a real smoke.
5. **SQLite as the authoritative store** (two schemas, WAL, migrations, JSONL as "rebuildable projections", revision reconciliation of external edits). Sound engineering, wrong budget: a C build and a migration layer on a night where the Rune build is already the unknown. The brief asks for an inspectable on-disk layout.
6. **Content-addressed library blobs with names only in the DB.** A thread cannot `Read library/spec.md`; every thread needs a materialized copy. Mine passes a real folder with `--add-dir`.
7. **User approval for every inferred memory.** The docs say Claude saves these on its own. An Accept queue also means nothing accumulates during an unattended run.
8. **Under-specified where the brief demands concreteness.** No element-key scheme, no scene list, no fake-CLI scenario format, no thread brief or report contract, no file names below crate level, no schema for its SQLite tables. "Dedicated engine runtime" is not named.
9. **UI wake through `AppHandle::update`.** Rune's `headless_runtime` wires `poll` and `setup`, so that path is not exercised by the tests the plan relies on. It sidesteps by moving async flows to "a separate lane", leaving the UI-plus-process path untested.
10. **M1 carries seven spikes** (dedup, resume, schema, process-group stop, permissions, text entry, wakeup) and a usable slice in 60 minutes. Several of those I already ran and can retire.
11. **Scope creep in core**: transcript import (F1), action dependency graphs, narrow-width layout, per-thread context revisions. Each is reasonable; together they displace threads actually working.

## 3. Decisions the merged plan should adopt from theirs

- Usage accounting by persisted per-session checkpoints with non-negative deltas; `is_error` and exit code outrank `subtype`.
- Executable resolution independent of launch PATH, cached absolute path, Recheck button, and a minimal-PATH `.app` launch as a release check.
- Process hygiene: own process group per child, parent-liveness pipe, protocol abort → grace → TERM → KILL, run-ID fencing.
- Dispatch safety: user message persisted before the turn, `(message_id, action_index)` idempotency in the turn journal, no auto-replay after uncertain dispatch (thread shows "interrupted, retry?").
- Routing fallback chooser (Answer here / New / Existing) after one repair.
- Report-turn guard: on `thread_reports` events, `start_thread` is downgraded to a suggestion unless the user's original message asked for the follow-on work; cap of four actions per turn.
- Worktree creation details: hooks disabled, base pinned to an OID, per-repo serialization, no fetch.
- Delta coalescing at about 32 ms.
- Memory: forget tombstones, per-project memory switch, context hash on each thread.
- Verification vocabulary: `blocked:<reason>` and `deferred` beside pass/fail, checks keyed to feature IDs.
- Toolchain in a private prefix on the external drive; M0 budget raised to about 60 minutes.
- Landing detected by reachability; in-app merge becomes a guarded stretch item, default is "Copy merge command".
- `claude auth status --json` in the probe; pi `sessionFile` stored alongside `--session-id`.

## 4. Decisions in my plan that should survive unchanged

- **Hosted inference through the signed-in CLIs.** It is the brief.
- **Threads run with the user's real CLI configuration** (`auto` permission mode, stdio prompts surfaced in the thread, `CLAUDE.md`, skills, hooks, MCP). This matches the docs' "thread on your computer" and was verified live, including the `can_use_tool` round trip and interrupt.
- **Stateless coordinator with a `--json-schema` envelope, `say` first.** Verified: `structured_output` returns, and `input_json_delta` streams the reply. Read-only tools (`Read,Glob,Grep`) stay, so quick questions about library files are answerable in place; theirs is tool-free and cannot do that.
- **Plain files and JSONL, single-writer hub.** Inspectable, diffable, no schema work, and the library is a real folder threads can read.
- **Coordinator-curated memory with history snapshots**, not a human approval queue. Matches the product and works unattended.
- **Bridge via `poll` + `Waker`**, because it is the path `headless_runtime` exercises, so UI tests cover live process events.
- **`fakeagent` as one binary speaking both CLI protocols**, with a declarative scenario file and an invocation log. Deterministic routing tests at the layer the brief asked for.
- **Real-CLI smoke on `haiku` with `--max-budget-usd`**, ten named checks. Required by the brief; theirs forbids it.
- **Concreteness**: stable key scheme, 14 scenes, envelope and report JSON, `thread.json` / `project.json` shapes, spike table with fallbacks, cut order.
- **Process-per-turn with 120 s grace and `--resume`**, so idle threads cost no memory and crash recovery is the normal path.

## Verdict

Base the merged plan on **Loom (mine)**. The other plan's engineering instincts are often sharper than mine on failure handling, but it rests on a reading of "local" that the brief contradicts, and its own safety gates would stop every model call on this machine, so the overnight run would deliver a project manager with a demo fixture instead of working Projects. The three highest-value merges into Loom are: (1) its **dispatch and process safety contracts** (persist-first, `(message_id, action_index)` idempotency, no auto-replay, process groups with a liveness pipe, run-ID fencing, and the report-turn spawn guard); (2) its **usage and environment corrections** (cumulative-across-resume cost deltas, `is_error` over `subtype`, executable resolution that survives a Finder launch, private toolchain prefix); and (3) its **verification honesty** (`blocked` and `deferred` as first-class results keyed to feature IDs, plus the manual routing chooser so a failed envelope degrades instead of stalling).
