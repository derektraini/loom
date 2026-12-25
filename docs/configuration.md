# Configure Loom

This page lists where Loom keeps its data and the settings that change its behavior.

## Data and folders

- **Data:** `~/Library/Application Support/Loom` (override it with `LOOM_HOME`). Plain files and
  JSONL. Each thread keeps the raw stdout of its CLI in
  `projects/<slug>/threads/<tid>/raw.jsonl` (2 MiB, then one rotated copy).
- **Worktrees:** a project's own `worktree_root` in its `project.json` (Project Settings >
  Environment > Worktree location) when set. Otherwise `worktree_root` in `config.json`.
  Otherwise `~/Developer/Worktrees/loom/<project>/<repo>/<thread>` when `~/Developer/Worktrees`
  exists and `LOOM_HOME` is not set. Otherwise `LOOM_HOME/worktrees`. Under any root the path is
  `<root>/<project>/<repo>/<thread>`.
- **The pi CLI:** found through `LOOM_PI_BIN`, then `pi_bin` in `config.json`, your `PATH`, your
  login shell's `PATH`, then the usual install folders. So Loom also finds it when you open it
  from Finder. `loomctl doctor` shows what it found.

## Settings

Settings that change behavior (per project in Settings, app-wide in `LOOM_HOME/config.json`):

| Setting | Default | What it does |
|---|---|---|
| Permission mode (project) | `acceptEdits` | Edits go ahead, commands ask. `manual` asks for both. `auto` lets the CLI decide and can run destructive commands without asking. |
| Workers (project) | 2 | Threads that run at once in the project, 1 to 8. At most 8 run app-wide. |
| Pull requests (project) | off | Adds Open PR to Review. Needs `gh` signed in. |
| `away_after_secs` | 1800 | Idle seconds before Loom holds results for a catch-up. 0 turns it off. |
| `report_batch_secs` | 90 | How long a finished report waits for other working threads to share one coordinator turn. |
| `stall_after_secs` | 1200 | Seconds with no progress before a working thread shows as stalled. The least value Loom uses is 60. |
| `instructions` | empty | Instructions for every project (Loom Settings > General). The coordinator and each new thread read them before the project's own instructions. Up to 16,000 characters. |
| `env` | empty | Environment variables for every project (Loom Settings > Advanced), given to the coordinator, threads, and setup commands. A project's own variable with the same name wins. |
| `appearance` | `system` | `system`, `light`, or `dark` (Loom Settings > General). The change shows at once. |
| `build_cleanup` | `after_day` | When Loom removes a done thread's build output: `after_day`, `after_week`, or `never` (Loom Settings > General > Build cleanup). See [Build folders](#build-folders). |
| `reuse_builds` | true | Start a new Rust worktree's `target` as an APFS clone of a recent done build. |
| `hidden_models` | empty | Model ids the pickers hide (Loom Settings > Agents > Models). Empty shows every model. A thread or default that uses a hidden model keeps it. |
| `default_advisor` / `default_advisor_review` | Opus 5.5 (`high`), `cross_model` | Async pre-land Advisor model/effort and policy stored as `cross_model` (UI: Different model), `always` (Always), or `off` (On demand) in Loom Settings > Agents, with per-project overrides. |
| `default_safeguard_nudge` | true | Sends one automatic follow-up per commit when a thread reports done with Open or Stale safeguards (Loom Settings > Agents, overridable in Project Settings > Workflow). |
| `default_autopilot` | off | Opt-in Auto-pilot loop (enabled, Advisor threshold `Blockers` / `Major+` / `All notes`, max retry loops `1..=5`) in Loom Settings > Agents and Project Settings > Workflow. Always stops before human Sign & Merge. |
| `teardown_cmd` (repo) | unset | Optional per-repository command run with a timeout when Loom removes a code thread's worktree. Code threads also receive a host-wide deterministic `LOOM_PORT_OFFSET` slot. |
| `freeze_new_threads` (project) | false | Release-freeze WIP brake in Project Settings > Workflow that pauses starting new threads and one-click Start cards until lifted. |

To see the settings that one project uses, run `loomctl inspect <project>` (add `--json` for a
script). For each project setting, it tells you if the project sets it or if it uses the Loom
default. It also shows the grants, watchers, and skills. It reads files only and
changes nothing.

## Build folders

A day after a thread lands or finishes (or a week, or never, per `build_cleanup`), the hourly
sweep removes its build output. The sweep cleans `target`, `node_modules`, `.build`, `.next`,
Gradle's `build` and `.gradle`, and Zig's `zig-out` and `.zig-cache`. The worktree, the branch,
and every tracked file stay, and a rebuild makes the folder again.

The sweep removes a folder only inside a linked worktree that Loom made, and only when git ignores
it and tracks nothing in it. It skips any folder while a build holds Cargo's locks or a program
runs from it. Each sweep appends what it removed, kept, and why to `LOOM_HOME/run/builds.jsonl`.

With `reuse_builds` on, Loom keeps the newest done Rust build of each repository as a seed in
`<worktree folder>/.loom/seeds`. A new worktree's `target` starts as an APFS clone of it when
both use the same Rust compiler.

## Policy script before each tool call

A project can name a policy script that each thread runs before every gated tool call. The idea
comes from egin's `pre_tool` hook. Set it in Project Settings > Workflow > Policy script: type
the path or press Choose, and press Clear to turn it off. A path that cannot be a policy script is
refused under the field and is not saved. Without a window, quit Loom and use `loomctl`:

```sh
loomctl pre-tool <project>                       # show it (add --json for scripts)
loomctl pre-tool <project> set /Users/you/bin/loom-policy
loomctl pre-tool <project> clear
```

`set` and `clear` refuse while Loom or a background run holds the Loom home. Both store
`"pre_tool"` in `LOOM_HOME/projects/<slug>/project.json`.

- The path must be absolute, and the file must be executable. Loom never looks for a script in
  a repository or a worktree.
- The script gets `{"tool": "...", "args": {...}, "cwd": "..."}` as JSON on stdin. It runs in
  the thread's working folder, with no shell.
- Exit 0 lets the call go on to Loom's own permission check. The script cannot skip that check.
- Any other exit blocks the call. The script's stdout (up to 16 KiB) goes back to the model as
  the reason.
- If the script does not finish in 15 seconds, or cannot start, Loom blocks the call and says why.
- Clear it to turn it off. The change applies when a thread starts its worker.
