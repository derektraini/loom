# Sign, package, and release Loom

This page explains how Loom signs its bundle, how to make a disk image for other Macs, and how to cut a release.
To build the release bundle, run `scripts/bundle.sh`. It builds the release binaries and creates `Loom.app` (not notarized).

## Code signing

`scripts/bundle.sh` and `scripts/dev.sh` sign the bundle through `scripts/sign.sh`. It uses
the first valid Apple Development identity in your keychain
(`security find-identity -v -p codesigning`). Set `LOOM_SIGN_IDENTITY` to pick another identity
by SHA-1 or name. Set it to `-` to force ad-hoc signing. The first build may ask for keychain
access. Choose **Always Allow**.

With a certificate, macOS keeps Loom's permissions (removable volumes, notifications, and
Automation) across rebuilds. With no identity, `sign.sh` signs the bundle ad-hoc. macOS then
sees each rebuild as a new app and asks for the permissions again.

## Make a disk image

`scripts/dist.sh` builds the release bundle and packages it as
`$LOOM_BUILD_ROOT/dist/Loom-<version>.dmg`, with a link to Applications and a `.sha256` beside it.
It never installs or uploads anything. `--no-build` packages the `Loom.app` that `bundle.sh` last
made.

The script notarizes the image only when two things exist. First, your keychain needs a
**Developer ID Application** certificate (Apple Development certificates cannot be notarized).
Second, you need a notarytool profile, created once with
`xcrun notarytool store-credentials loom --apple-id <you> --team-id <TEAMID>`. Then the script
signs with the hardened runtime and a secure timestamp, submits the image, staples it, and checks
it with Gatekeeper. Without those two items, it prints the reason on its `why=` line. Users then approve the app
once in **System Settings › Privacy & Security › Open Anyway** (macOS 15+) or right-click ›
**Open** (macOS 13–14). `--no-notarize` skips notarization explicitly
(used by `scripts/release.sh`). `--require-notarized` makes missing notarization a failure.

## Cut a release

Use the `/release` project skill (`.claude/skills/release/SKILL.md`, available in Loom's slash-skill
picker) to run a true one-shot release across all seven steps: docs, stale screenshots,
`CHANGELOG.md`, release notes, `scripts/release.sh`, local `/Applications/Loom.app` update, and
post-release update-path validation (`scripts/release_checks.py`).

Because agent sandboxes can block commit signing, DMG packaging (`hdiutil`/`codesign`), host-side
`gh release create`, and `/Applications/Loom.app` swaps, `/release` splits cleanly into two phases:

- **Phase A (Prep, in the worktree/branch):** Preflight, docs, screenshots, `CHANGELOG.md`,
  version bump, release notes draft, `./bin/agent-cli gate`, and the prep PR.
- **Phase B (Host publish, auto-driven via Rex pane):** Once the prep PR is merged to `origin/main`
  (or when `/release` is invoked on an already-merged release), `/release` runs
  `python3 scripts/release_checks.py publish-plan --version X.Y.Z --json` to resolve the main host
  checkout, absolute worktree release-notes path, and exact commands, then
  drives every host-only step automatically via a Rex pane (`pane_run` / `pane_wait` /
  `pane_close`, or directly when already in a host/Rex shell): syncing `main`, dry-run, explicit
  approval gate, signed tag (`needs_human` → `pane_wait` for Touch ID), `scripts/dist.sh --no-notarize`,
  GitHub Release, local `/Applications/Loom.app` update
  (handed off to a persistent Rex pane when running inside a Loom worker thread so the swap runs
  the moment the turn ends), and `scripts/release_checks.py postflight`.

A release is a version bump on its own branch, a tag on the merge commit, and a GitHub Release
with the disk image. When running manually outside `/release`, run the signing, packaging, and
publish commands in Terminal.

1. **Branch from the latest `origin/main`.** Run `git fetch origin`, then
   `git switch -c chore/release-X.Y.Z origin/main`.
2. **Bump the version.** Set `version` in `Cargo.toml` `[workspace.package]`. Then run
   `cargo update --workspace --offline` and
   `cargo update --manifest-path tools/tear-hub-host/Cargo.toml --offline -p loom-core -p loom-engine -p loom-fakeagent`.
   All eight workspace crates (`loom-app`, `loom-core`, `loom-engine`, `loom-fakeagent`,
   `loom-genui`, `loom-playground`, `loom-term`, and `loomctl`) must show the new version in
   `Cargo.lock`.
   `tools/tear-hub-host/Cargo.lock` must match.
3. **Finish `CHANGELOG.md`.** Rename `## Unreleased (on main)` to `## X.Y.Z (YYYY-MM-DD)`. Add a
   one-line summary and "Built from `main` after #NNN". Put a PR number on each section, and open
   a new empty `## Unreleased (on main)` above it.
4. **Update the docs.** Update the example version in [install.md](install.md) and fix anything the
   release changed. Refresh screenshots in `docs/images/` if the UI changed
   ([docs/README.md](README.md#images)).
5. **Check.** Run `python3 scripts/release_checks.py preflight --version X.Y.Z`,
   `python3 scripts/check_docs_and_cli.py`, `./bin/agent-cli checks`, and the full
   `./bin/agent-cli gate`. Put the gate verdict in the `STATUS.md` header.
6. **Open the pull request.** Commit `chore(release): prepare Loom X.Y.Z` (signed), push, and
   open the PR. Merge it on GitHub.
7. **Publish in one command (`scripts/release.sh`).** Switch to a clean `main` matching
   `origin/main` and run:

   ```bash
   # Preview every step (verifies clean main, gate, release build/DMG/SHA-256, and scaffolds notes)
   # without creating tags or publishing a GitHub Release:
   scripts/release.sh --dry-run

   # Edit .scratch/release-notes-vX.Y.Z.md (Highlights, What changed, Known issues), then publish:
   scripts/release.sh --notes-file .scratch/release-notes-vX.Y.Z.md
   ```

   `scripts/release.sh` runs without Developer ID notarization (`scripts/dist.sh --no-notarize`).
   It checks clean `main` and `./bin/agent-cli gate` (pass `--skip-gate` if already verified on
   `HEAD`, `--no-build` to reuse `target/Loom.app`, or `--unsigned-tag` for `git tag -a`). It
   builds the release `Loom.app` and DMG, checks the SHA-256 checksum, and refreshes the digest
   in the release notes file. Next, it creates and pushes `vX.Y.Z` and publishes the GitHub Release
   with the DMG and `.sha256`. Afterward, update local Loom
   (`loomctl update`) and validate the update path for other users with
   `python3 scripts/release_checks.py postflight --version X.Y.Z`.

   If a run fails partway through (for example, a transient `gh` or network error after the tag
   was pushed), re-run with `--resume` on the same `HEAD`:

   ```bash
   scripts/release.sh --resume --skip-gate --notes-file .scratch/release-notes-vX.Y.Z.md
   ```

   `--resume` checks that any existing local or remote `vX.Y.Z` tag points to `HEAD`. It skips
   completed tag, push, and release steps (and skips rebuilding the DMG when the Release already
   exists), then finishes the rest.

   <details>
   <summary>Manual step-by-step commands wrapped by <code>scripts/release.sh</code></summary>

   1. **Tag the merge commit.** Update local `main` to `origin/main` and check that `HEAD` is the
      release merge. Then run `git tag -s vX.Y.Z -m "Loom X.Y.Z"` and `git push origin vX.Y.Z`.
   2. **Build the disk image from the tag.** Start with a clean tree where
      `git describe --exact-match` prints `vX.Y.Z`. Run `scripts/dist.sh --no-notarize`, then check
      `shasum -a 256 -c Loom-X.Y.Z.dmg.sha256`. The image version comes from `Cargo.toml`, and
      `CFBundleVersion` is `git rev-list --count HEAD`. Build the published image only from `main`.
      Any pre-merge `scripts/release.sh --dry-run --allow-non-main` or `scripts/dist.sh` run on the
      release branch is a packaging dry run only. Never upload its DMG or `.sha256`.
   3. **Draft and publish release notes.** Scaffold the draft from
      [release-notes-template.md](release-notes-template.md) with
      `scripts/release-notes.sh vX.Y.Z --out .scratch/release-notes-vX.Y.Z.md`. Fill in
      **Highlights**, **What changed**, and **Known issues**. Do not paste `CHANGELOG.md` verbatim
      (see [Release notes](#release-notes)). Publish with
      `gh release create vX.Y.Z <dmg> <dmg>.sha256 --title "Loom X.Y.Z" --notes-file .scratch/release-notes-vX.Y.Z.md --verify-tag`.
   </details>

## Release notes

`CHANGELOG.md` and GitHub Releases serve two different readers:

- **`CHANGELOG.md`.** Keeps the detailed engineering and user record: exact crate and file paths,
  internal state transitions, PR numbers, and test details.
- **GitHub Releases.** Uses the scannable format in
  [release-notes-template.md](release-notes-template.md). Readers can see what changed and how to
  upgrade in under a minute.

Scaffold each release's notes with:

```bash
scripts/release-notes.sh vX.Y.Z --out .scratch/release-notes-vX.Y.Z.md
```

The script fills in the version, release date, `Built after #NNN`, previous tag compare URL,
`CHANGELOG.md` anchor, and DMG SHA-256 (from `$LOOM_BUILD_ROOT/dist/Loom-X.Y.Z.dmg.sha256` or
`--sha256 <hex>`). When editing the draft:

1. **Never paste `CHANGELOG.md` verbatim.** Summarize for someone using Loom. Omit internal Rust
   file paths, struct and enum names, and implementation plumbing.
2. **Lead with 3–5 numbered Highlights.** Match the in-app What's New sheet when applicable. Follow
   with grouped bullets in the format `**Feature.** Short benefit.`
3. **Use progressive disclosure.** Put internal engineering work (refactors, lint checks, and test
   infrastructure) and manual DMG install steps inside `<details>` blocks. Link to the full
   `CHANGELOG.md` entry and GitHub compare diff.
4. **Keep the `shasum` line intact.** Leave `<sha256>  Loom-X.Y.Z.dmg` in **Assets and checksums**
   so readers and `scripts/release_checks.py` can compare it with the `.sha256` asset.
