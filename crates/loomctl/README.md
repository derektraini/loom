# loomctl

`loomctl` is the command-line tool that drives Loom without a window.

It has an engine-level probe (`doctor`), read-only store and transcript inspection (`status`, `inspect`), the policy script setting (`pre-tool`), a CLI self-updater (`update`), a detached bundle swapper (`swap`), and real-CLI product checks (`smoke`). It prints events as JSON lines on stdout. Every command runs on pi.

## Modules

| Module | Responsibility |
|---|---|
| `main.rs` | The subcommand dispatch table (`COMMANDS`) and the usage text. |
| `args.rs` | A small flag parser for `--flag`, `--key value`, `--key=value`, and positionals. |
| `cmd/mod.rs` | The list of subcommand modules. |
| `cmd/doctor.rs` | `loomctl doctor [--json]`: probes `pi` for presence, version, and sign-in state. |
| `cmd/status.rs` | `loomctl status [--home dir] [--json]`: reads projects and threads from disk without a hub. |
| `cmd/inspect.rs` | `loomctl inspect <project> [--home dir] [--json]`: prints one project's effective settings and says for each one whether the project sets it or it uses the Loom default. It also prints the scope grants, the extra folders a thread gets, the repositories, the watchers, the skills pi loads, and the app settings. It is read-only and takes no hub lock. An unknown slug exits 1 and names the nearest slug. |
| `cmd/pre_tool.rs` | `loomctl pre-tool <project> [get \| set <path> \| clear] [--home dir] [--json]`: shows, sets or turns off the project's `pre_tool` policy script. `set` checks the path as the hub does (`check_pre_tool`) and exits 1 on a bad one. `set` and `clear` take the hub lock first and exit 1 while Loom or a background run holds it. |
| `cmd/smoke.rs` | `loomctl smoke <check>`: real-CLI product checks through the real hub, in a throwaway home and repository. The checks are `r2` to `r7`, `r8a`, `r8b`, `r9` to `r11`, `r13` to `r16`, and `r22` to `r32`, all on pi (`r12`, `r17`, `r18` and `r20` checked claude and are gone). `r4` continues the home of `r3`, and `r8b` continues the home of `r8a`. `r26` makes one fresh home for each of its prompts. The last line is the verdict `PASS`, `FAIL`, or `BLOCKED`. |
| `cmd/swap.rs` | `loomctl swap --wait-pid <pid> --staged <path> [--app path] [--home dir] [--json]`: detached Phase 2 APFS bundle swapper. Enforces `dev.loom.app`, checks `hub.lock` for 15 s, archives `$LOOM_HOME/backups/Loom.app.prev`, and rolls back on startup crash. |
| `cmd/update.rs` | `loomctl update [version] [--check] [--force] [--no-relaunch] [--stage-to path] [--app path] [--home dir] [--json]`: resolves the release on `github.com/derektraini/loom` and compares against `/Applications/Loom.app`. Downloads the DMG, checks SHA-256, optionally stages via `--stage-to`, swaps atomically, and relaunches Loom. |

The newest smoke checks are these:

- `r22`: a real `pi` thread asks a question mid-turn with `AskUserQuestion`. The answer goes back, and the same turn acts on it.
- `r23`: a real `pi` thread ends its turn with a `needs_input` report. Its decision card has the model's question, 2 to 4 options, and a recommendation. A pick starts the next turn.
- `r24`: a real coordinator plans and starts two pieces of work. It writes the plan with `update_plan`, one step for each piece of work, and each step names its thread.
- `r25` / `r25b`: `r25` tests whether a real `pi` thread keeps a task list from its brief alone (`BLOCKED` if haiku skips spontaneous steps, `FAIL` on plumbing regressions). `r25b` runs the deterministic `TodoWrite` plumbing check standalone.
- `r27`, `r28` and `r30`: the Pi-only gate: the tool gate in `acceptEdits` (`r27`), a question card (`r28`), and an outbox deliverable (`r30`).
- `r31`: real-model thread-to-thread `loom-report` `messages` delivery between two live `pi` threads. Checks that Hub delivery wakes the receiver for turn 2 and it acts on the payload.
- `r32`: opt-in multi-turn soak check (`LOOM_SOAK_TURNS`, default 4) driving one `pi` code thread across consecutive turns, checking session continuity, incremental commits, checkpoints, usage, and final-turn recall.
- `r26`: a real coordinator gets eight generative UI requests (`status`, `choice`, `budget`, `confirm`, `trend`, `endpoints`, `deploy`, `prosaic`), each in a fresh home. The prompts never name a component. Expected components, `@Sum`, restraint, and `confirm:` rules stay in `cmd/smoke_openui.rs`, hidden from the model. A block that does not parse or a delete button without `confirm:` is a FAIL. No view at all is BLOCKED. The rest is a score, to compare a change to `openui::prompt_section()` before and after. The idea comes from the vibe tests of `meta/astryx`.

## Testing

To run all `loomctl` tests, run this command. The tests use `fakeagent` and make no real CLI calls.

```sh
./bin/agent-cli test -p loomctl
```

To read the CLI help or probe the local CLIs:

```sh
. scripts/env.sh && cargo run -p loomctl -- --help
. scripts/env.sh && cargo run -p loomctl -- doctor
```

## Test coverage

| Target | What it covers |
|---|---|
| Unit tests in `src/` (the `loomctl` binary target) | `args` parsing, `doctor` probes, and `inspect` "Did you mean" hints. Also covers `update` version checks, checksum parsing, progress rendering, bundle ID guard, and swap rollback. |
| `tests/cli.rs` | `doctor`, `status`, `inspect`, `pre-tool`, and `update` end to end against `fakeagent` and local shims. `inspect` is checked against a temporary `LOOM_HOME`, and the test proves that it changes no file there. |
