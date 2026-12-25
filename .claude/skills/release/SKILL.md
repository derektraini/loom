---
name: release
description: "Cut, publish, and validate a Loom release end to end in one shot: docs, stale screenshots, CHANGELOG, release notes, and Rex-pane auto-driven host publish (signed tag, DMG, GitHub Release, Homebrew cask, local /Applications/Loom.app update, and update-path validation)."
---

# Release Loom

Orchestrate a full, one-shot Loom release on `github.com/derektraini/loom` in 7 steps. Accepts an optional version argument (for example `/release 0.13.0`). If omitted, read the current version from `Cargo.toml` and confirm the target semver with the user before editing files.

If the version-bump PR (`chore(release): prepare Loom X.Y.Z`) is already merged on `origin/main`, skip Steps 1–3, confirm release notes (Step 4), and go straight to **Phase B (Host publish via Rex pane)** in Step 5.

## Hard rules

- **Canonical repository only:** `github.com/derektraini/loom`. Pass `--repo derektraini/loom` to `gh` calls made outside the checkout.
- **Human gates:** Never run `gh release create`, `scripts/release.sh` (without `--dry-run`), or `git push origin vX.Y.Z` until the user explicitly approves the release notes and dry-run output. Never auto-merge a PR.
- **No Developer ID notarization:** `scripts/release.sh` signs through `scripts/sign.sh` and packages with `scripts/dist.sh --no-notarize`.
- **Auto-drive host steps via Rex pane:** Agent sandboxes can block commit signing, DMG packaging (`hdiutil`/`codesign`), host-side `gh release create`, and `/Applications/Loom.app` swaps. When running in a sandboxed worker with Rex pane tools (`pane_run` / `pane_wait` / `pane_read` / `pane_close`, or `mcp__rex_mcp__*` in Claude Code), **drive every host-only step automatically in a Rex pane** targeting `main_checkout`. Never stop and hand the user manual copy-paste host shell commands when Rex pane tools are available. Only print manual commands as a fallback if neither direct host execution nor Rex pane tools exist.
- **Handle `needs_human` in place:** When a Rex pane pauses with `result: "needs_human"` (for example, `git tag -s` or `git commit` waiting for Touch ID / a signing passphrase, or `codesign` waiting for Keychain access), tell the user what the pane needs and call `pane_wait` so the flow continues seamlessly.
- **Safe local swap:** Never quit or replace `/Applications/Loom.app` while any other thread is `Working`, `Queued`, or `Merging` (check `loomctl status` first).

## Execution routing (Prep vs. Host publish)

| Phase | Where it runs | Steps |
| --- | --- | --- |
| **Phase A — Prep** | Current worktree / branch (`chore/release-X.Y.Z`) | Steps 1–4 + Step 5a (docs, screenshots, `CHANGELOG.md`, version bump, release notes draft, `./bin/agent-cli gate`, prep PR). |
| **Phase B — Host publish** | Main host checkout (`main_checkout`) via **Rex pane** (`pane_run` / `mcp__rex_mcp__run`), or directly when already in a host/Rex shell | Steps 5b–7 (sync `main`, dry-run, approval gate, signed tag, `scripts/dist.sh --no-notarize`, GitHub Release, Homebrew cask bump + commit/push in both repos, local `/Applications/Loom.app` update, `postflight`). |

---

## Step 1 — Preflight & Docs check

1. Determine target version `X.Y.Z` and previous release tag `vPREV` (`git tag -l 'v*' --sort=-version:refname | head -n 1`).
2. Run the deterministic preflight checker and docs/CLI sync check:

```sh
python3 scripts/release_checks.py preflight --version X.Y.Z
python3 scripts/check_docs_and_cli.py
```

3. Fix any docs drift or stale version references:
   - `README.md` header version badge (`vX.Y.Z`) and manual DMG install example (`Loom-X.Y.Z.dmg`).
   - `docs/install.md` example release tag (`vX.Y.Z`).
   - `crates/loom-app/src/view/whats_new.rs` — confirm `RELEASES` contains a `major.minor` entry for `X.Y.Z` if this is a minor or major release.
   - `STATUS.md` — confirm known gaps and latest gate verdict are current.

---

## Step 2 — Stale photos & screenshots check

Review the `photos` section of `scripts/release_checks.py preflight --version X.Y.Z`:

1. Fix every **broken image reference** (`photo_broken_ref`) and **missing dark/light pair** (`photo_missing_pair`).
2. Remove or link any **unreferenced image** in `docs/images/` (`photo_unreferenced`).
3. If `photos_potentially_stale` warns that UI views or theme files changed since `vPREV` after the last `docs/images/` commit, inspect the changed views and decide with the user whether to refresh screenshots. To regenerate them from fixture scenes (see `docs/README.md#images`):

```sh
./bin/agent-cli build -p loom-app
for s in queue thread-open review-checks-done overview-plan terminal-split; do
  ./bin/agent-cli scene "$s" --theme dark --out .scratch/s
  ./bin/agent-cli scene "$s" --theme light --out .scratch/s
  sips -Z 1600 ".scratch/s/$s-dark.png" --out "docs/images/$s-dark.png"
  sips -Z 1600 ".scratch/s/$s-light.png" --out "docs/images/$s-light.png"
done
```

---

## Step 3 — CHANGELOG.md & workspace version bump

On a release prep branch (`chore/release-X.Y.Z` forked from `origin/main`):

1. Inspect commits and PRs since `vPREV`:

```sh
git log vPREV..HEAD --oneline --no-merges
```

2. Review the `changelog` output from `scripts/release_checks.py preflight --version X.Y.Z` for any PRs since `vPREV` not yet covered in `CHANGELOG.md`.
3. Finalize `CHANGELOG.md`:
   - Rename `## Unreleased (on \`main\`)` to `## X.Y.Z (YYYY-MM-DD)`.
   - Add a one-line summary and `Built from \`main\` after #NNN`.
   - Open a new empty `## Unreleased (on \`main\`)` heading above it.
4. Bump `version` in `Cargo.toml` (`[workspace.package]`), then refresh both lockfiles so all 8 workspace crates and `tools/tear-hub-host` match `X.Y.Z`:

```sh
cargo update --workspace --offline
cargo update --manifest-path tools/tear-hub-host/Cargo.toml --offline -p loom-core -p loom-engine -p loom-fakeagent
```

5. Re-run `python3 scripts/release_checks.py preflight --version X.Y.Z` and confirm `docs`, `changelog`, and `photos` have 0 errors.

---

## Step 4 — GitHub Release notes check

1. Scaffold the release notes from `docs/release-notes-template.md`:

```sh
scripts/release-notes.sh vX.Y.Z --out .scratch/release-notes-vX.Y.Z.md
```

2. Edit `.scratch/release-notes-vX.Y.Z.md`:
   - Write 3–5 numbered **Highlights** (user-facing, matching What's New; never paste `CHANGELOG.md` verbatim).
   - Group user-facing bullets under **What changed** and place engineering/infra items inside `<details>`.
   - Update **Known issues** and keep the `<sha256>  Loom-X.Y.Z.dmg` line in **Assets and checksums** intact (`scripts/release.sh` refreshes the SHA-256 automatically when building the DMG).
3. Validate completeness (no leftover placeholders, all required sections present):

```sh
python3 scripts/release_checks.py notes --version X.Y.Z --notes-file .scratch/release-notes-vX.Y.Z.md --allow-sha-placeholder
```

---

## Step 5 — Gate, prep PR, and Rex-driven host publish

### Phase A (Prep PR — in the worktree / release branch)

1. Run the full gate on the release prep branch:

```sh
./bin/agent-cli gate
```

2. Commit `chore(release): prepare Loom X.Y.Z`.
   - In a Loom worker thread, let Loom's Land/PR flow push and open the PR on `github.com/derektraini/loom`. In a host shell, push and open the PR directly.
   - Wait for the user to merge the prep PR to `origin/main` (do not auto-merge). Once merged—or if the prep PR was already merged before `/release` started—proceed immediately to Phase B below.

### Phase B (One-shot host publish — auto-driven via Rex pane)

1. Resolve the main host checkout, absolute release-notes path (`.scratch/` is gitignored, so a worktree's `.scratch/release-notes-vX.Y.Z.md` must be passed by absolute path), Homebrew tap clone, and exact zero-placeholder host commands:

```sh
python3 scripts/release_checks.py publish-plan --version X.Y.Z --json
```

   Read `plan.main_checkout` and `plan.commands.*` from the JSON output.

2. **Sync `main` and run dry-run in a Rex pane** (or directly if already in a host/Rex shell):
   - Call `pane_run` (or `mcp__rex_mcp__run`) with:
     - `cwd`: `plan.main_checkout`
     - `label`: `"release vX.Y.Z dry-run"`
     - `timeout_s`: `300`
     - `command`: `plan.commands.sync_main + " && " + plan.commands.dry_run`
   - If `pane_run` returns `result: "running"`, poll with `pane_wait(block=..., since="last", timeout_s=300)` until `result: "done"`.
   - If `sync_main` fails because `main_checkout` has uncommitted local edits, stop and ask the user before touching their tree. If `Cargo.toml` on `origin/main` does not yet match `X.Y.Z`, pause with `needs_input` until the prep PR is merged, then re-run this step.

3. **Approval gate (STOP HERE):** Show the user:
   - The dry-run summary (target tag `vX.Y.Z`, commit SHA, DMG path & SHA-256).
   - The drafted release notes (`plan.notes_file`).
   - Ask for explicit confirmation before running the live publish (`AskUserQuestion` when mid-turn, or `needs_input`).

4. **Run the live publish in a Rex pane** (after approval):
   - Call `pane_run` with:
     - `cwd`: `plan.main_checkout`
     - `label`: `"publish Loom vX.Y.Z"`
     - `timeout_s`: `300`
     - `command`: `plan.commands.publish` (uses `--skip-gate --no-build` to reuse the `Loom.app` just built from the exact same `HEAD` during dry-run; drop `--no-build` if dry-run did not just build `HEAD`).
   - **Touch ID / signing / Keychain prompts:** If `pane_run` or `pane_wait` returns `result: "needs_human"`, tell the user what the Rex pane is waiting for (for example, Touch ID for `git tag -s`) and call `pane_wait(block=..., since="last", timeout_s=180)` until `done`.
   - **Transient failure recovery:** If a transient network or `gh` error interrupts publishing after the tag is pushed, re-run `plan.commands.resume` in a Rex pane on the same `HEAD`.

5. **Review, commit, and push the Homebrew cask bump in both repos via Rex pane:**
   - Inspect `git diff Casks/loom-studio.rb` in `plan.main_checkout` (and in `plan.tap_path` if set) via `pane_run`.
   - Commit and push `Casks/loom-studio.rb` in `plan.main_checkout` with `plan.commands.commit_cask_loom`, and in `plan.tap_path` with `plan.commands.commit_cask_tap` (handling `needs_human` for signing Touch ID with `pane_wait`).

---

## Step 6 — Update local `/Applications/Loom.app` via Rex pane

1. Check active threads in the Rex pane (`cwd: plan.main_checkout`):

```sh
loomctl status
```

2. Choose the safe swap path based on where `/release` is running:
   - **Running outside Loom (host/Rex terminal, 0 `Working`/`Queued`/`Merging` threads):** Run `plan.commands.update_local` (`loomctl update vX.Y.Z`) directly in the Rex pane and wait for `done`.
   - **Running inside a Loom worker thread (this thread itself is `Working`):**
     1. Confirm no *other* thread is `Working`, `Queued`, or `Merging`.
     2. Run `plan.commands.postflight` in a Rex pane immediately to verify `github_release`, `cask`, and `update_path` right now (`local_app` will still report the previous version until Loom finishes this turn).
     3. Launch a persistent Rex pane (`pane_run` with `cwd: plan.main_checkout`, `label: "swap Loom vX.Y.Z + postflight"`, `keep: true`, `timeout_s: 5`, `command: plan.commands.deferred_update_local`). As soon as this worker turn ends and Loom reports 0 active threads, the Rex pane automatically runs `loomctl update vX.Y.Z` (quitting and relaunching Loom) followed by `scripts/release_checks.py postflight`.
   - (Fallback if installing from the local DMG instead of GitHub Release: `LOOM_INSTALL_DMG="$LOOM_BUILD_ROOT/dist/Loom-X.Y.Z.dmg" scripts/install.sh --no-pi`.)

---

## Step 7 — Validate the update path for other users via Rex pane

Run `plan.commands.postflight` in the Rex pane (`cwd: plan.main_checkout`) so `gh release view` and `loomctl update --check` have full host network and auth access:

```sh
python3 scripts/release_checks.py postflight --version X.Y.Z --tap ~/Developer/homebrew-tap
```

Verify all four checks report `OK`:
- `local_app`: `/Applications/Loom.app` (`dev.loom.app`) and `loomctl --version` report `X.Y.Z`.
- `github_release`: `vX.Y.Z` is published (not draft), has `Loom-X.Y.Z.dmg` + `Loom-X.Y.Z.dmg.sha256`, and checksums match the release body.
- `cask`: `Casks/loom-studio.rb` (and the tap clone) matches the release `version`, `sha256`, and DMG asset ID.
- `update_path`: `loomctl update --check --json` resolves `X.Y.Z` cleanly and `scripts/install.sh` passes syntax and repo checks.

Close any finished temporary Rex panes (`pane_close`) once postflight is green (leave the deferred self-swap pane open if it is waiting for this turn to end).
