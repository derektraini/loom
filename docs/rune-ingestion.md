# Ingesting upstream Rune changes

Loom pins [Rune](https://github.com/anomalyco/rune) to an explicit commit on Rune's fast-forward
`dev` branch (currently `58a7e243`, in full `58a7e2436740f2a9f07d8ba8cce3da988f0f83aa`, in `Cargo.toml`). Cargo does not inherit `[patch.crates-io]` from a git dependency, so every bump
must keep three files in sync:

1. `Cargo.toml` (`[workspace.dependencies]` and `[patch.crates-io]`)
2. `scripts/rune-Cargo.toml` (offline snapshot of upstream Rune's `[patch.crates-io]`)
3. `Cargo.lock` (one git URL and one commit across every Rune crate and patched fork)

Use `scripts/ingest_rune.py` for every Rune bump.

## Workflow

Run every step in a clean branch or worktree.

### 1. Check current pins and inspect upstream

```sh
python3 scripts/ingest_rune.py status --fetch
python3 scripts/ingest_rune.py audit                 # compares pinned rev -> upstream dev
python3 scripts/ingest_rune.py audit --rev <sha>     # or target a specific commit
```

Review the audit output before you change any file:

- **Patch / Toolchain / Build**: check whether upstream added or removed a `[patch.crates-io]`
  crate, changed `rust-toolchain.toml`, or changed test profile settings.
- **Public API & Exports**: check breaking signature or enum changes in `rune`, `rune-kit`,
  and `rune-notify`.
- **Opt-ins, Focus, A11y, Kit & Layout**: check behavioral defaults (`Kit` flags, `Cx`
  options, `El::checked`, `Dialog`, `Toast`, `SegmentedControl`, `Popover`, `Markdown`,
  `DiffView`, `ScrollSpec`, `LoopSpec`).
- **Headless Tooling & Runtime**: check changes to `--snap`, `--tree`, `--script`,
  `Runtime`, and `tooling`.
- **Loom Workaround / Gap Candidates**: check whether upstream fixed a gap listed in `STATUS.md`
  (for example `Dialog` / `Toast` close-button tooltips or notification permission queries).

### 2. Capture the pre-bump scene baseline

Render every fixture scene (light and dark PNG plus element tree JSON) before you bump:

```sh
python3 scripts/ingest_rune.py baseline --out target/rune-ingest/before
```

### 3. Bump the pins and lockfile

Preview the manifest diff first, then apply the bump:

```sh
python3 scripts/ingest_rune.py bump dev --dry-run
python3 scripts/ingest_rune.py bump dev              # or an explicit 40-char SHA
```

`bump` updates `Cargo.toml`, updates `scripts/rune-Cargo.toml`, runs a targeted `cargo update`
on Rune and patched crates, and verifies parity with `scripts/check_rune_pins.py`. If
`rust-toolchain.toml` changed upstream, review it and pass `--sync-toolchain` if needed.

### 4. Fix compile or behavioral drift

Build and run the self-contained Rune verification gate:

```sh
python3 scripts/ingest_rune.py verify --app-only   # fast loop: pins, lints, workspace build, loom-app tests, scenes
python3 scripts/ingest_rune.py verify --release    # full gate: all 5 crates, release+tooling build, scenes, scene_assert
```

This runs, on any clean checkout without historical `evidence/` files:

- `scripts/check_rune_pins.py --rune-manifest scripts/rune-Cargo.toml`
- All lints (`check_no_glyph_visuals.py`, `check_truncation.py`, `check_tooltips.py`,
  `check_state_names.py`)
- `cargo build --workspace --locked` and `cargo build --release --locked -p loom-app --features tooling -p loomctl`
- `cargo test -p <crate> --locked --no-fail-fast` for each of the 5 crates, or only `loom-app` with `--app-only` (with `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`)
- Every fixture `--scene` render in `scripts/verify.py` (light + dark, zero Rune warnings)
- Every `scripts/scene_assert.py` check and the `--script` strip render (`M9.strip`)

### 5. Diff scenes against the baseline

Capture the post-bump baseline and diff both element trees and PNG pixels:

```sh
python3 scripts/ingest_rune.py baseline --out target/rune-ingest/after
python3 scripts/ingest_rune.py diff-scenes \
  --before target/rune-ingest/before \
  --after target/rune-ingest/after \
  --out target/rune-ingest/diff
```

Inspect `target/rune-ingest/diff/diff-report.md`, any moved element rects, any property deltas,
and the generated `diffs/*-diff.png` heatmaps for changed scenes.

### 6. Sync docs and Loom Dev smoke

1. Update `docs/rune-cheatsheet.md` (rev header and any changed Rune APIs Loom uses).
2. Remove obsolete workarounds or update `STATUS.md` if upstream closed a tracked gap.
3. For visible UI or interaction changes, build and inspect `Loom Dev.app` (`./bin/agent-cli dev launch`
   or `scripts/dev.sh`).
4. Commit `Cargo.toml`, `Cargo.lock`, `scripts/rune-Cargo.toml`, and any Loom fixes together.
