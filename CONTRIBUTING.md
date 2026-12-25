# Contributing to Loom

Thank you for helping. This guide tells you how to set up, make a change, prove it works, and
send it for review. To find out what Loom is, read the [README](README.md) first.

## Ground rules

- **The repository is `github.com/derektraini/loom`.** When you use `gh` outside the checkout,
  add `--repo derektraini/loom`.
- **Never point a build from source at your real Loom data.** Use `scripts/dev.sh` (Loom Dev,
  with its own `LOOM_HOME`) or the headless scenes.
- **Never run a real CLI to provoke a usage limit**, and do not write tests that need a real
  CLI. Tests run against `fakeagent`.

## Set up

You need macOS on Apple silicon, Rust (any toolchain at or above the 1.99.1 in
`rust-toolchain.toml`), and Python 3. The app is macOS only, but most tests also run on Linux.
`./bin/agent-cli` and `scripts/*.py` use only the Python standard library. To run real threads, you also need a signed-in `pi`
CLI: `brew install pi-coding-agent` (see
[Install pi](docs/install.md#install-pi)). `gh` is optional.

```sh
git clone https://github.com/derektraini/loom.git
cd loom
./bin/agent-cli state      # check: toolchain, target folder, Rune pin
./bin/agent-cli build      # first build takes about a minute: loom, loomctl, fakeagent
./target/debug/loomctl doctor   # is pi found and signed in?
scripts/dev.sh             # build and open "Loom Dev.app" with its own data folder
```

`scripts/dev.sh` is the safe way to run a build from source. It uses
`~/Library/Application Support/Loom Dev` and never touches the data of an installed Loom. See
[docs/loom-dev.md](docs/loom-dev.md).

### Build environment

`scripts/env.sh` (sourced by `agent-cli` and the scripts) chooses the build folder. It never
touches `~/.cargo`, `~/.rustup`, or a shell profile, and it never installs a toolchain.

- **One toolchain:** it always uses the `cargo` on your `PATH`. Plain `cargo`, thread
  worktrees, and build reuse all share the same compiler. With rustup's `cargo`,
  `rust-toolchain.toml` picks the same version everywhere.
- **Build folder:** `<checkout>/target`. To build elsewhere, set `LOOM_TARGET_DIR` or put the path
  in an untracked `.loom-target` file. `LOOM_BUILD_ROOT` is where the scripts put bundles, disk
  images and scratch output (`<checkout>/target` unless set).
- **Direct git on macOS:** `/usr/bin/git` is a shim that takes about 10 ms to find the real git, which
  takes 3 ms. When it is the `git` on your `PATH`, `scripts/env.sh` puts the real one first. The
  tests start git thousands of times. Set `LOOM_GIT_SHIM=1` to opt out.
- **Shared compile cache + incremental builds:** when [sccache](https://github.com/mozilla/sccache)
  is installed (`brew install sccache`), `scripts/env.sh` sets `RUSTC_WRAPPER=sccache` and
  `SCCACHE_ALLOW_INCREMENTAL=1` (when unset). External dependencies stay shared in `sccache`
  across checkouts and worktrees while workspace crates keep Rust incremental compilation (about
  4× faster 1-line edits in `loom-core` and `loom-app`). Set `RUSTC_WRAPPER=`
  or `CARGO_INCREMENTAL=0` to opt out.
- **Blaze fast edit loop & semantic queries:** run `./bin/agent-cli blaze install` to install
  SHA-256-checked [Blaze](docs/blaze.md) binaries under `~/.blaze/loom/` with a shared store.
  Run `./bin/agent-cli blaze check` (~90–330 ms on 1-function edits in `loom-core`) and
  `./bin/agent-cli blaze test`. Run `./bin/agent-cli query` for `sigs`, `fields`, `callers`, and
  `rdeps` across all 8 crates. Cargo stays canonical for `loom-app`, `loom-playground`, and
  `./bin/agent-cli gate`.
- **Worktree target seed:** when a linked worktree has no `target/debug` yet, `scripts/env.sh`
  clones a matching, unlocked `target/debug` (main checkout, newest sibling worktree, or Loom Dev
  seed) with APFS `clonefile(2)` (`LOOM_SEED_TARGET=0` opts out).

### Worktrees

Keep extra checkouts inside the main one, under `.worktrees/` (gitignored), not beside it:

```sh
git worktree add -b fix/my-change .worktrees/my-change origin/main
cd .worktrees/my-change
```

Each worktree builds into its own `target/`, so two checkouts never overwrite each other's
binaries. To share or move a target folder, put its path in an untracked `.loom-target` file.
Remove the worktree when its branch is merged:
`git worktree remove .worktrees/my-change`. Put local scratch files in `.scratch/`, which is
also gitignored.

## The dev loop

Use `./bin/agent-cli` for every step. It wraps the right environment and flags, prints terse
`key=value` lines (or one JSON object with `--json`), and adds `why=` and `fix=` when something
fails. Exit codes: 0 ok, 1 a check failed, 2 usage.

| Step | Command |
|---|---|
| What state is the checkout in? | `./bin/agent-cli state` |
| Build (or fast Blaze check on non-GUI crates) | `./bin/agent-cli build` / `./bin/agent-cli build --check --blaze` |
| Run tests for one crate or one test target | `./bin/agent-cli test -p loom-core --test hub_routing` |
| Fast Blaze edit loop (`install`, `status`, `check`, `test`, `run`, `inspect`, `why`, `codemod`, `gc`) | `./bin/agent-cli blaze check` / `./bin/agent-cli blaze test -p loom-core --filter readiness` |
| Semantic workspace query across all 8 crates (`sigs`, `fields`, `callers`, `deps`, `rdeps`) | `./bin/agent-cli query 'fields(UiState)' -p loom-app` |
| Static checks and clippy (the Python checks take under a second) | `./bin/agent-cli checks` |
| Rules governing paths or a diff | `./bin/agent-cli rules --diff origin/main` |
| Fast gate for what you changed | `./bin/agent-cli gate --changed` |
| Gate after a rebase (compile only if your code did not change) | `./bin/agent-cli gate --rebase` |
| Re-run only what failed, or named checks | `./bin/agent-cli gate --failed` / `gate --only '^T2\.4'` |
| Full gate, before a PR | `./bin/agent-cli gate` |
| Run test executables one at a time (default 2 per slot when 2 slots, 3 when 1 slot) | `./bin/agent-cli gate --jobs 1` |
| Render a UI scene | `./bin/agent-cli scene queue --out .scratch/scenes` |
| Launch or snapshot UI playground | `scripts/playground.sh` or `./bin/agent-cli playground [story]` |
| Run Loom Dev | `scripts/dev.sh` or `./bin/agent-cli dev launch` |
| See the workspace | `./bin/agent-cli map` |
| See the open PRs | `./bin/agent-cli pr` |
| Summarize or run milestone verification | `./bin/agent-cli verify` |

`agent-cli test` runs `cargo test` with `GIT_CONFIG_GLOBAL=/dev/null`, so your own git config
(commit signing, hooks, aliases) does not leak into the git repositories that tests create. Use
it instead of plain `cargo test`.

## Where code goes

| Change | Crate | Notes |
|---|---|---|
| A CLI flag, wire format, or process handling | `loom-engine` | Add a fixture under `fixtures/pi/` from a real capture. |
| State, persistence, coordinator, threads, git | `loom-core` | The hub actor owns all state. The UI only sends commands and reads snapshots. |
| Anything you see | `loom-app` | Read [DESIGN.md](DESIGN.md) first. |
| Standalone UI playground | `loom-playground` | Tier 1 `Story<P>` component labs and Tier 2 categorized `SCENES`. |
| A headless command | `loomctl` | One module per subcommand under `src/cmd/`. |
| Bottom terminal PTY engine | `loom-term` | Headless PTY and `alacritty_terminal` screen model. |
| Generative UI (`openui`) | `loom-genui` | Pure parser, evaluator, and catalog (no `loom-core`/`loom-app` imports). |
| A prompt, skill or hook for agents | see [evals/agent-failures](evals/agent-failures/README.md) | Score it before and after. Real model calls, never in the gate. |
| A new behaviour of the fake CLI | `loom-fakeagent` | Scenario files in `fixtures/scenarios/`. |

Each crate has a README with its main modules and tests.

### Hub protocol changes

Changes to `crates/loom-core/src/hub/{threads,maint,mod,checkpoints,pr}.rs` or `thread_fsm.rs`
touch the thread lifecycle, worker-slot accounting, checkpoints, guarded merge, and crash recovery. Before you merge one,
run the `verify-hub-protocol` skill (`.claude/skills/verify-hub-protocol/`), which model-checks
the protocol with TLA+. `scripts/check_tla_sync.py` enforces sync via a content digest (and
matching `Sync commit`) in `STATIC_CHECKS`, and `./bin/agent-cli gate` runs TLC automatically
when any covered Hub file or `.tla`/`.cfg` changes.

Conditional TLC requires the pstack `statechart` runner. `gate` finds it under
`~/.claude/plugins/cache/*/pstack/*/skills/statechart/scripts/statechart` or
`LOOM_STATECHART_BIN`. If the runner is missing, `gate` fails closed when covered files or specs
change. On machines without pstack or Java, set `LOOM_ALLOW_MISSING_TLC=1` to skip TLC visibly
(it never skips when the runner is present).

## UI changes

1. Read [DESIGN.md](DESIGN.md) and [PRODUCT.md](PRODUCT.md) (principles, voice, and the brand
   rules).
2. Use the tokens in `crates/loom-app/src/theme.rs`. Do not hard-code colours, sizes, or motion.
   `check_design_drift.py` keeps `DESIGN.md` and `theme.rs` in step. If you change a token,
   change both.
3. Give every element that a test or script touches a stable, flat key, and add it to
   [docs/keys.md](docs/keys.md).
4. Add or update a headless scene in `crates/loom-app/src/scenes.rs` (or `scenes/`) for the
   state you changed, and look at it: `./bin/agent-cli scene <name> --theme light` and
   `--theme dark`.
5. Prove behaviour with a driven test in `crates/loom-app/tests/` (a `headless_runtime` that
   presses keys and reads the tree). A rendering alone never counts as proof that a feature
   works.

The static checks enforce these rules:

| Check | Rule |
|---|---|
| `no_glyph_visuals` | No ASCII or text glyphs as visuals, and no spinners or loaders. The dither field is the one "something is happening" signal. |
| `state_names` | Users see the nine state names only. Never "Landing" or "Idle". |
| `tooltips` | Every icon-only button comes from `theme::icon_button`, with a label and a tooltip. |
| `truncation` | All cut-short text goes through `trunc.rs` (middle, end, or wrap). |
| `design_drift` | `DESIGN.md` values match `theme.rs`. |
| `design_rules` | Enforces `DESIGN.md` rules for Loom Indigo pills and code links, 24 pt row icon buttons, and one Contrast button per region. |
| `design_lints` | Blocks raw `Color::rgb`/`rgba`/`hex`, `ease_in`, >300 ms durations outside `theme.rs`/allowlist, raw `t-NNNN` in `view/` `text()`, and direct `localtime_r`/`strftime` in `crates/loom-app/src/`. |
| `script_tests` | Unit tests for the static check scripts, `agent-cli` helpers, and `scripts/env.sh`. The tests run in six processes at the same time. |
| `boundaries` | Enforces import boundaries. `loom-app/src/model` never imports Rune. Pure `loom-core` modules never import `crate::hub`, `std::fs`, or `std::process`. `view/` never imports `loom_core::store`, `std::fs`, `std::process`, or `rune_kit::{Dialog,Toast}` outside `view/dialog.rs`. |
| `rune_pins` | Every Rune dependency uses the same pinned revision. |
| `clippy` | `cargo clippy --workspace --all-targets -- -D warnings` with the lints in `Cargo.toml` `[workspace.lints]` and `clippy.toml`. A new `#[allow]` fails: use `#[expect(lint, reason = "...")]`. Every `unsafe` block carries a `// SAFETY:` comment. No `todo!`, `unimplemented!`, `dbg!`, `Option<Option<_>>`, enum glob imports, `process::exit` outside `main`, or function with two bool parameters. |
| `docs_and_cli` | Checks crate README module/test lists, `check_*.py` wiring, `docs/README.md` links, Rune pin sync in `docs/rune-cheatsheet.md`, `CONTRIBUTING.md` subcommands, `docs/keys.md` `SCENE_KEYS`, `.key()` `/` bans, `README.md` local links, and byte budgets for `AGENTS.md`, `CONTRIBUTING.md`, `PRODUCT.md`, and `STATUS.md` (`DOC_BYTE_BUDGETS`). |
| `repo_hygiene` | Enforces test `git` config isolation (`GIT_CONFIG_GLOBAL=/dev/null` + `GIT_CONFIG_NOSYSTEM=1`), single HTTP-status reader (`loom_engine::event::http_status(es)`), `.scrolls(false)` on `SegmentedControl::as_tabs().fit()`, fails on expired `hygiene-allow` dates, and requires an unexpired `expires` date on every `scripts/flaky.json` entry. |
| `dep_budget` | Ratchets `Cargo.lock` crate count and duplicate versions against `scripts/dep_budget.baseline.json`. |
| `surface_budget` | Enforces hard ceilings on `Command` enum variants, `Config` fields, Settings tabs (Project ≤ 4, Loom ≤ 3), and production Rust LOC per crate (`scripts/check_surface_budget.py`). |
| `tla_sync` | Checks that `LoomHubProtocol.tla` / `SKILL.md` share a matching `Sync commit` and SHA-256 `Sync digest` for `HUB_PROTOCOL_FILES` and that `LoomHubProtocol.cfg` keeps every expected invariant. Prints a `WARN` on digest drift by default (pass `--strict` to fail closed for releases/nightly). `gate` runs TLC (`--run-tlc`) whenever `HUB_PROTOCOL_FILES` or `.tla`/`.cfg` change (fails closed if the `statechart` runner is absent unless `LOOM_ALLOW_MISSING_TLC=1`). |

`./bin/agent-cli checks --binary-size` runs `scripts/check_binary_size.py` against
`scripts/size.baseline.json` to ensure release `loom` and `loomctl` binaries (built with
`[profile.release]` `strip = "symbols"` + `lto = "thin"`) do not grow more than +2% or +512 KiB
without an explicit `python3 scripts/check_binary_size.py --update-baseline`. Pass `--build` to
build the release binaries first.

`./bin/agent-cli checks --mbt-corpus` (and `M0.mbt-corpus` in `./bin/agent-cli gate` and
`gate --changed` for `loom-core` / `tools/tear-hub-host/` / `fixtures/mbt-corpus.json`) runs
`scripts/check_mbt_corpus.py --build`, replaying every shrunk `tpbt1_` token in
`fixtures/mbt-corpus.json` twice (`--replay <token> --twice`) against `tools/tear-hub-host`.
Every op in the corpus `must_reach` list must have an effect in at least one replay. This guards
the saved tokens only, not random campaigns.
In gate (`--allow-missing-tear`), it never hits the network and records `DEFERRED` (exit 77)
if no local `tear` binary is installed (`PATH`, `LOOM_TEAR_BIN`, or `~/.npm/_npx`).

To bump Rune, follow [docs/rune-ingestion.md](docs/rune-ingestion.md).

## Writing

User-facing text and docs use ASD-STE100 (Simplified Technical English): short sentences, one
instruction per sentence, plain words. Say the state in words. Controls say what they will do.
A disabled control gives its reason. Do not claim what is not proved (see "Evidence on Hand" in
[PRODUCT.md](PRODUCT.md)).

When you add or change a feature that a user can see, add a line to
[CHANGELOG.md](CHANGELOG.md) under "Unreleased". When you change a decision in force or close a
known gap, update [STATUS.md](STATUS.md).

## Commits and pull requests

- Work on a branch. Never commit to `main` directly.
- Write commit subjects as `type(scope): what changed`, for example
  `feat(queue): hold new cards while the pointer is in the queue` or
  `fix(engine): pass --no-session to pi one-shots`. Types in use: `feat`, `fix`, `polish`,
  `perf`, `infra`, `docs`, `chore`, `test`.
- Keep each commit to one change that builds and passes the tests.
- Before you open the PR, run `./bin/agent-cli gate`. It must pass.
- Open the PR on the repository:

  ```sh
  git push -u origin <branch>
  gh pr create --repo derektraini/loom --fill
  ```

- Fill in the PR template: what changed, why, how you proved it, and screenshots for UI.
  `./bin/agent-cli pr` shows the state of open PRs.

## Driving Loom Dev from an agent

- **agent-desktop / cua-driver:** `list_windows({app: "Loom Dev"})` returns only the dev window,
  with its `pid` and `window_id`. Do not use `app: "Loom"`, because that matches both apps.
- **Quitting from an agent:** inside a Loom worker, macOS refuses Apple Events to Loom Dev
  (error -10004). `--quit` and `--restart` stop and say so. Use cua-driver
  `hotkey({keys: ["cmd", "q"], pid: <dev pid>})` to quit through accessibility in about a second.
  Do not kill by process name, and never send anything to `Loom`.
- **From a shell:** `scripts/dev.sh --status` prints the pid, which is also the first field of
  `~/Library/Application Support/Loom Dev/hub.lock`. `lsof -p <pid>` shows that the dev app
  opens no data files under `Application Support/Loom/`.

## Milestone verification

`scripts/verify.sh` runs the milestone checks from the original build (phases 1 to 4), and
`./bin/agent-cli verify` summarizes their results. Each check ends PASS, FAIL, BLOCKED (a
precondition outside the repo is missing), or DEFERRED (deliberately not run), with the cause.
Results go to `evidence/<milestone>/`, which is gitignored.

```sh
scripts/verify.sh all              # every milestone check, fake CLI only
LOOM_REAL=1 scripts/verify.sh all  # also the real-CLI checks (haiku, low effort, capped budget)
scripts/smoke_real.sh r22          # one real-CLI check, R2 to R30
```

`./bin/agent-cli gate` already runs the same checks in one pass, so you seldom need
`verify.sh` directly. It also runs every test in the workspace, found from `crates/*`: a new
`tests/*.rs` file is in the gate without an entry. A target leaves the gate only through
`UNGATED_TARGETS` in `scripts/verify.py`, with its reason.

Up to `LOOM_GATE_SLOTS` gates run concurrently on the Mac (default `2` when logical CPUs >= 12
and RAM >= 32 GB, else `1`). Pure-Python static checks (`STATIC_CHECKS`) run outside the lock
for fast fail. Before `cargo clippy`, TLC, and tests, `gate` and `verify --run` take a
`loom-gate-slot-{0..N-1}.lock` file in `CS_DARWIN_USER_TEMP_DIR`. They print
`waiting for gate slot` when all slots are busy. Each slot exports per-slot defaults unless the caller sets them:
`CARGO_BUILD_JOBS` (`max(2, (ncpu - 2) // slots)`), `LOOM_JOBS` (`2`, or `3` when `slots == 1`),
and `LOOM_TEST_THREADS` (`max(2, (ncpu - 2) // (slots * loom_jobs))`, forwarded to libtest
binaries as `--test-threads`). Timing- and GPU-sensitive steps (`ui_perf` and `--scene-batch`)
take the brief exclusive `loom-gate-solo.lock` in the same folder. Set `LOOM_GATE_SLOTS=1` to
serialize gates, or set `LOOM_GATE_LOCK` to another path/directory, or to `off` to skip both
the slot and solo locks.

A full pass on a clean tree also counts for every other checkout of the same tree and compiler on
this Mac (`loom-gate-pass/` in the same folder). `gate --no-cache` runs everything again.

A test listed in `scripts/flaky.json` that fails is run again once, alone. If it then passes,
its check reports `FLAKY` (counted as `flaky=` and listed in `flaky_ids=`), not `PASS`, and the
gate still passes. An unlisted test never receives a second run. Add a test to the list only with
a known load race and an `expires` date (`YYYY-MM-DD`), and remove it once the race is fixed.
`checks` fails after that date until you fix the race or renew the entry with a reason.
