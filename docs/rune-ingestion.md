# Moving Loom to a newer Rune

Loom pins Rune (`rune`, `rune-kit`, `rune-notify`) and Rune's patched forks of `wgpu-hal`, `naga`,
`winit`, `sctk-adwaita`, `parley_engine` and the `accesskit_*` crates to one git commit.

## Why three files move together

Cargo does not inherit `[patch.crates-io]` from a git dependency. Rune patches several published
crates, so Loom must repeat that patch table itself, pointing at the same commit. Three files have
to agree:

1. `Cargo.toml`: `[workspace.dependencies]` and `[patch.crates-io]`, one URL and one rev.
2. `scripts/rune-Cargo.toml`: an offline snapshot of upstream Rune's own `[patch.crates-io]` at
   that rev, with a `# rune-rev:` header. When Rune starts or stops patching a crate, the
   snapshot shows it and the checker fails until `Cargo.toml` follows.
3. `Cargo.lock`: every package from the Rune repo resolved to that rev.

`scripts/check_rune_pins.py` checks all three (it runs in `./bin/agent-cli lint`).

## The routine

```sh
scripts/ingest_rune.py status --fetch          # how far behind are we?
scripts/ingest_rune.py audit <rev>             # commits, patch-table delta, API files Loom uses
scripts/ingest_rune.py baseline --name before  # every scene, light + dark, PNG + tree
scripts/ingest_rune.py bump <rev>              # Cargo.toml, rune-Cargo.toml, Cargo.lock
scripts/ingest_rune.py verify                  # pin check + workspace tests
scripts/ingest_rune.py baseline --name after
scripts/ingest_rune.py diff-scenes before after
```

`diff-scenes` writes `.scratch/rune/diff/before-after/`: `report.json` (the changed-pixel ratio per
scene, element keys added, removed or moved) and a `<scene>-<theme>-heat.png` for every scene that
moved, with changed pixels in red over a dimmed copy of the new render. Look at every heatmap
before opening the PR, and say in it which visual changes are expected.

Then run `./bin/agent-cli gate` (static checks, tests, scenes, motion budget). A Rune bump that
changes layout or text shaping may move the motion budget's allocation counts; re-record it with
`LOOM_BUDGET_WRITE=1` only after reading why.
