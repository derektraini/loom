# Blaze fast edit loop and workspace queries

Loom integrates [Blaze](https://github.com/indexable-inc/blaze) through `./bin/agent-cli` and `scripts/blaze.sh` to speed up incremental Rust checks, focused unit tests, binary runs, and semantic workspace queries across worktrees. Cargo remains the canonical build and release-gate toolchain (`./bin/agent-cli gate`).

## Set up

Install the SHA-256-verified Blaze binaries into `~/.blaze/loom/` (no changes to `~/.zshrc` or system folders):

```sh
./bin/agent-cli blaze install
./bin/agent-cli blaze status
```

All Loom checkouts and linked worktrees share Blaze's content-addressed cache under `~/.blaze/store`. Each checkout keeps only a small `.blaze/` pointer folder (gitignored and included in `loom_core::builds::BUILD_DIRS` cleanup).

## Measured speedups (Apple M4 Max, macOS 27.3)

| Step | Previous `env.sh` (`sccache` + `CARGO_INCREMENTAL=0`) | Updated `env.sh` (`sccache` + `SCCACHE_ALLOW_INCREMENTAL=1`) | Blaze (`./bin/agent-cli blaze`) |
|---|---|---|---|
| 1-function edit check (`loom-core`, 55k LOC) | 5.48 s | ~1.1 s | **0.09–0.33 s** (16–60× faster) |
| Warm no-op check | 0.26 s | 0.26 s | **0.04 s** (6.6× faster) |
| 1-function edit unit test (`loom-core` `readiness`) | 13.20 s | 2.93 s (4.5× faster) | **1.62–2.21 s** (6–8× faster, **0.72 s** warm) |
| 1-function edit build (`loom-app`, 50k LOC) | 10.13 s | **2.38 s** (4.3× faster) | Cargo only (see matrix) |
| Run `loomctl --help` (warm) | — | — | **0.04 s** |
| Semantic query (`rdeps`, `fields`, `sigs`) | — | — | **0.03–0.09 s** (all 8 crates) |

## Daily commands

```sh
# Fast incremental checks and focused unit tests (non-GUI crates)
./bin/agent-cli blaze check
./bin/agent-cli build --check --blaze -p loom-core
./bin/agent-cli blaze test -p loom-core --filter readiness
./bin/agent-cli test --blaze -p loom-core --filter land_queue
./bin/agent-cli blaze run -p loomctl -- --help

# Semantic workspace queries and type/doc inspection (all 8 crates)
./bin/agent-cli query 'rdeps(loom-core)' --names
./bin/agent-cli query 'sigs(Hub)' -p loom-core --limit 20
./bin/agent-cli query 'fields(UiState)' -p loom-app --limit 20
./bin/agent-cli query 'callers(board_ready_ids)'
./bin/agent-cli blaze inspect crates/loom-core/src/readiness.rs --lines 45-95 --no-docs
./bin/agent-cli blaze why crates/loom-core/src/readiness.rs

# Syntax-aware, comment- and string-safe codemods (dry-run by default)
./bin/agent-cli blaze codemod --rename-path foo::Bar --to foo::Baz --in crates/

# Compact the shared store
./bin/agent-cli blaze gc
```

## Crate compatibility matrix

| Crate / target | `agent-cli query` & `codemod` | `agent-cli blaze check` | `agent-cli blaze test` / `run` | Notes |
|---|---|---|---|---|
| `loom-core` (`src/**`, unit tests) | Yes | Yes | Yes (focused tests) | Full `pbt_pure` uses `tear-pbt-macros` (Cargo only). |
| `loom-engine` | Yes | Yes | Unit tests (non-fork) | `fake_pi` and `login_shell_query` use `pre_exec` fork (Cargo only). |
| `loom-fakeagent` | Yes | Yes | Yes | Runs cleanly under Blaze JIT. |
| `loom-genui` | Yes | Yes | Yes | Pure crate. Checks and tests cleanly under Blaze. |
| `loom-term` | Yes | Yes | Lib unit tests | `tests/pty.rs` needs `openpty` outside Blaze's sandbox (Cargo only). |
| `loomctl` | Yes | Yes | Lib + non-fork CLI tests | `loomctl --help` runs in 40 ms warm. |
| `loom-app`, `loom-playground` | Yes | Cargo only | Cargo only | Upstream Blaze panics in `objc2_app_kit` `CrateScope` and blocks `rune-paint`'s sibling shader `build.rs`. |

`./bin/agent-cli blaze check` fails closed on every error in Loom's code and lists known upstream Blaze gaps explicitly in `known_blaze_gaps=`. Pass `--strict` to fail on upstream gaps too. Always run `./bin/agent-cli gate` (Cargo + Clippy + full tests + headless scenes) before opening a PR.

## Why `scripts/blaze.sh` pins two releases on macOS today

- `v0.20261203.1` (upstream `stable`) emits `FEAT_CSSC` (`umin`) instructions that crash with `SIGILL` on Apple M1–M4 Macs (`hw.optional.arm.FEAT_CSSC = 0`, upstream `#3167`).
- `v0.20261202.1` runs `blaze query` and `blaze codemod` across all 8 Loom crates without invoking `build.rs`, but its native build-script runner (`script.bin`) deadlocks on `Command::output()` pipes on macOS 27.3.
- `v0.20261127.1` uses Blaze's WASM build-script runner and checks, tests, and runs Loom's non-GUI crates without deadlocks.

`scripts/blaze.sh` self-probes `blaze` on `PATH` and `~/.blaze/bin/blaze` first. When upstream publishes a fixed macOS release that passes both the ISA/compiler probe and `query --help`, Loom automatically switches to that single unified binary.
