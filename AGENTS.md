# Loom

## Canonical repository

- The repository is `https://github.com/derektraini/loom`. Keep `origin` pointed at it.
- Pass `--repo derektraini/loom` for `gh` calls made outside the checkout.

## Workflow and rules

- Read `DESIGN.md` before changing UI. Follow `CONTRIBUTING.md` for crate layout, tests, commits, and PRs.
- Use `./bin/agent-cli` first for repo state, builds, tests, static checks, gates, scenes, playground, PRs, rules, maps, Blaze checks/tests (`blaze`), and queries (`query`). Pass `--json` for machine output.
- Run tests through `./bin/agent-cli test` (fake CLI, isolated git config). Never run a real CLI to provoke a usage limit.
- Run `./bin/agent-cli gate --changed` while working and `./bin/agent-cli gate` before opening a PR. Every enforced rule (repo hygiene, design drift/lints, import boundaries, dep and surface budgets, docs/CLI sync, TLA+ sync, clippy) lives in `./bin/agent-cli checks`.
- Quote every glob you pass to a command (`--include='*.rs'`). For files that may not exist, use `git ls-files` or `find`. zsh drops the whole command when a bare glob matches nothing.
- Do not pipe a build, test or gate into `tail`, `head` or `grep`: the pipe hides its exit code. Write the output to a file in `.scratch/`, print `$?`, then read the file.
- Before merging changes to `crates/loom-core/src/hub/{threads,maint,mod,checkpoints,pr}.rs` or `thread_fsm.rs`, run the `verify-hub-protocol` skill.
- Update `CHANGELOG.md` for user-visible changes and `STATUS.md` for decisions and known gaps.

## Worktrees, scratch, and installed app

- Put worktrees in `.worktrees/<name>` inside this checkout (`git worktree add -b <branch> .worktrees/<name> origin/main`), never beside it in `~/Developer`. Remove each worktree when merged.
- Put scratch files, logs, and renders in `.scratch/` (gitignored). Remove large artifacts when finished.
- Use headless scenes (`./bin/agent-cli scene`) or `loom-playground` while developing. Never point a source build at `~/Library/Application Support/Loom`.
- To update `/Applications/Loom.app`: build with `scripts/bundle.sh`, check that no thread is Working, Queued, or Merging via `target/debug/loomctl status`, quit Loom, run `ditto target/Loom.app /Applications/Loom.app`, and reopen Loom.
- Bundles sign through `scripts/sign.sh` (Apple Development identity so macOS keeps permissions across rebuilds). `scripts/dist.sh` creates the disk image (see `docs/releasing.md`).
