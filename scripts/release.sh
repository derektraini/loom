#!/usr/bin/env bash
# One-command release script for Loom (no Developer ID notarization).
# Wraps the v0.12.0 release flow:
#   1. Verify clean `main` matching `origin/main` and workspace version in Cargo.toml.
#   2. Run `./bin/agent-cli gate` (unless `--skip-gate` is passed).
#   3. Build release `Loom.app`, package DMG without Developer ID notarization
#      (`scripts/dist.sh --no-notarize`), and verify SHA-256.
#   4. Validate or scaffold GitHub Release notes (`scripts/release-notes.sh`).
#   5. Create and push tag `v<version>`.
#   6. Publish the GitHub Release on `github.com/derektraini/loom` with DMG + `.sha256`.
#   7. Update `Casks/loom-studio.rb` via `scripts/update-cask.sh` (and optionally sync a tap).
#
# Usage:
#   scripts/release.sh [<version-or-tag>] [options]
#
# Options:
#   --dry-run              Verify preflight, gate, and build/DMG/SHA-256, and preview tag,
#                          GitHub Release, and Homebrew cask steps without mutating git tags,
#                          GitHub Releases, or Casks/loom-studio.rb.
#   --skip-gate            Skip `./bin/agent-cli gate` (use only if already verified on HEAD).
#   --skip-preflight       Skip `scripts/release_checks.py preflight` (docs, changelog, photos).
#   --no-build             Reuse the existing `$LOOM_BUILD_ROOT/Loom.app` (passes `--no-build`
#                          to `scripts/dist.sh`).
#   --notes-file <path>    Use an existing Markdown file for GitHub Release notes.
#   --prev <tag>           Previous release tag for compare links (passed to release-notes.sh).
#   --tap <path>           Path to local `derektraini/homebrew-tap` clone (`--sync-tap`).
#   --resume               Resume an interrupted release on HEAD (reuses existing tag/release on
#                          HEAD and runs only the remaining steps).
#   --unsigned-tag         Create an annotated tag (`git tag -a`) instead of signed (`git tag -s`).
#   --allow-non-main       Permit `--dry-run` on a non-`main` branch (rejected without `--dry-run`).
#   -h, --help             Show this help message.
set -euo pipefail

usage() {
  cat <<EOF
Usage: ${0##*/} [<version-or-tag>] [options]

One-command release script for Loom (signed via scripts/sign.sh, no Developer ID notarization).
Defaults <version-or-tag> to the workspace version in Cargo.toml.

Options:
  --dry-run              Verify clean main, gate, and DMG/SHA-256; preview tag, GitHub Release,
                         and Homebrew cask update without mutating them.
  --skip-gate            Skip ./bin/agent-cli gate (when already verified on HEAD).
  --skip-preflight       Skip scripts/release_checks.py preflight (docs, changelog, photos).
  --no-build             Reuse existing \$LOOM_BUILD_ROOT/Loom.app when packaging the DMG.
  --notes-file <path>    Use an existing Markdown file for GitHub Release notes.
  --prev <tag>           Previous release tag for compare links (passed to release-notes.sh).
  --tap <path>           Local derektraini/homebrew-tap clone to sync Casks/loom-studio.rb into.
  --resume               Continue an interrupted release on HEAD (skips already-completed tag,
                         push, or GitHub Release steps after verifying commit match).
  --unsigned-tag         Use \`git tag -a\` instead of \`git tag -s\`.
  --allow-non-main       Allow --dry-run from a non-main branch (rejected without --dry-run).
  -h, --help             Show this help message.
EOF
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
cd "$repo_root"
# shellcheck source=scripts/env.sh
. scripts/env.sh

gh_host="github.com"
gh_repo="derektraini/loom"

version_arg=""
dry_run=0
skip_gate=0
skip_preflight=0
no_build=0
notes_file=""
prev_tag=""
tap_path=""
resume=0
unsigned_tag=0
allow_non_main=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --dry-run)
      dry_run=1
      shift
      ;;
    --skip-gate)
      skip_gate=1
      shift
      ;;
    --skip-preflight)
      skip_preflight=1
      shift
      ;;
    --no-build)
      no_build=1
      shift
      ;;
    --notes-file)
      notes_file="${2:-}"
      [ -n "$notes_file" ] || { echo "error: --notes-file requires a file path" >&2; exit 2; }
      shift 2
      ;;
    --prev)
      prev_tag="${2:-}"
      [ -n "$prev_tag" ] || { echo "error: --prev requires a tag such as v0.12.0" >&2; exit 2; }
      shift 2
      ;;
    --tap)
      tap_path="${2:-}"
      [ -n "$tap_path" ] || { echo "error: --tap requires a directory path" >&2; exit 2; }
      shift 2
      ;;
    --resume)
      resume=1
      shift
      ;;
    --unsigned-tag)
      unsigned_tag=1
      shift
      ;;
    --allow-non-main)
      allow_non_main=1
      shift
      ;;
    -*)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$version_arg" ] || { echo "error: unexpected argument '$1'" >&2; usage >&2; exit 2; }
      version_arg="$1"
      shift
      ;;
  esac
done

if [ "$allow_non_main" = 1 ] && [ "$dry_run" = 0 ]; then
  echo "error: --allow-non-main is only permitted with --dry-run" >&2
  exit 2
fi

step() {
  printf '\n==> [%s] %s\n' "$1" "$2"
}

die() {
  echo "error: $*" >&2
  exit 1
}

# ── [1/7] Preflight: version, git state, remote, and tools ────────────────────
step "1/7" "Preflight checks"

cargo_version="$(grep -m1 '^version' "$repo_root/Cargo.toml" | sed -E 's/.*"(.*)".*/\1/' || true)"
[ -n "$cargo_version" ] || die "could not read workspace version from Cargo.toml"

if [ -z "$version_arg" ]; then
  version="$cargo_version"
else
  version="${version_arg#v}"
fi

[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]] \
  || die "invalid version '$version' (expected semver such as 0.13.0 or v0.13.0)"

if [ "$version" != "$cargo_version" ]; then
  die "requested version $version does not match Cargo.toml workspace version $cargo_version (bump Cargo.toml first)"
fi

tag="v${version}"

git rev-parse --is-inside-work-tree >/dev/null 2>&1 || die "not inside a git repository"

branch="$(git symbolic-ref --short HEAD 2>/dev/null || echo "")"
if [ "$branch" != "main" ]; then
  if [ "$dry_run" = 1 ] && [ "$allow_non_main" = 1 ]; then
    echo "note: running --dry-run on non-main branch '${branch:-HEAD}' (--allow-non-main)"
  else
    die "releases must be cut from 'main' (current branch: '${branch:-detached HEAD}')"
  fi
fi

dirty="$(git status --porcelain)"
if [ -n "$dirty" ]; then
  echo "$dirty" >&2
  die "working tree is not clean; commit or discard changes before releasing"
fi

origin_url="$(git remote get-url origin 2>/dev/null || true)"
if [ -n "$origin_url" ]; then
  case "$origin_url" in
    *"$gh_host"*"$gh_repo"*) ;;
    *) die "origin remote '$origin_url' does not point to $gh_host/$gh_repo" ;;
  esac
fi

head_sha="$(git rev-parse HEAD)"
head_short="$(git rev-parse --short=7 HEAD)"

if [ "$branch" = "main" ]; then
  if [ "$dry_run" = 0 ]; then
    git fetch origin main --tags
  fi
  if git rev-parse --verify origin/main >/dev/null 2>&1; then
    origin_main_sha="$(git rev-parse origin/main)"
    if [ "$head_sha" != "$origin_main_sha" ]; then
      die "local main ($head_short) does not match origin/main (${origin_main_sha:0:7}); pull or merge first"
    fi
  elif [ "$dry_run" = 0 ]; then
    die "origin/main ref not found after fetch"
  fi
fi

if ! grep -Eq "^##[[:space:]]+${version//./\\.}[[:space:]]+\(" "$repo_root/CHANGELOG.md"; then
  if [ "$dry_run" = 1 ]; then
    echo "note: CHANGELOG.md has no '## $version (YYYY-MM-DD)' section yet (would fail without --dry-run)"
  else
    die "CHANGELOG.md has no '## $version (YYYY-MM-DD)' section; finalize CHANGELOG.md first"
  fi
fi

if [ -n "$tap_path" ]; then
  [ -d "$tap_path/Casks" ] || die "Homebrew tap Casks directory not found at $tap_path/Casks"
fi

if [ -n "$notes_file" ]; then
  [ -f "$notes_file" ] || die "release notes file not found: $notes_file"
  [ -s "$notes_file" ] || die "release notes file is empty: $notes_file"
fi

if [ "$dry_run" = 0 ]; then
  command -v gh >/dev/null 2>&1 || die "'gh' CLI not found on PATH"
  GH_HOST="$gh_host" gh auth status --hostname "$gh_host" >/dev/null 2>&1 \
    || die "'gh' is not authenticated to $gh_host (run: gh auth login --hostname $gh_host)"
fi

tag_local_exists=0
tag_remote_exists=0
release_exists=0

if git rev-parse --verify "refs/tags/$tag" >/dev/null 2>&1; then
  existing_tag_commit="$(git rev-parse "refs/tags/$tag^{commit}" 2>/dev/null || echo "")"
  existing_tag_short="${existing_tag_commit:0:7}"
  if [ "$resume" = 1 ]; then
    if [ "$existing_tag_commit" != "$head_sha" ]; then
      die "tag $tag points to ${existing_tag_short:-unknown}, not HEAD ($head_short); cannot resume"
    fi
    tag_local_exists=1
  elif [ "$dry_run" = 1 ]; then
    echo "note: tag $tag already exists locally at ${existing_tag_short:-unknown} (would fail without --dry-run or --resume)"
  else
    die "tag $tag already exists locally at ${existing_tag_short:-unknown} (pass --resume to continue an interrupted release on HEAD)"
  fi
fi

if [ "$dry_run" = 0 ] || [ "$resume" = 1 ]; then
  remote_tag_lines="$(git ls-remote --tags origin "refs/tags/${tag}^{}" "refs/tags/${tag}" 2>/dev/null || true)"
  if [ -n "$remote_tag_lines" ]; then
    remote_tag_commit="$(printf '%s\n' "$remote_tag_lines" | awk '$2 ~ /\^\{\}$/ {print $1; found=1} END {if (!found) exit 1}' || printf '%s\n' "$remote_tag_lines" | awk 'NR==1 {print $1}')"
    if [ "$resume" = 1 ]; then
      if [ "$remote_tag_commit" != "$head_sha" ]; then
        die "remote tag $tag on origin points to ${remote_tag_commit:0:7}, not HEAD ($head_short); cannot resume"
      fi
      tag_remote_exists=1
    else
      die "tag $tag already exists on origin (pass --resume to continue an interrupted release on HEAD)"
    fi
  fi
fi

if [ "$dry_run" = 0 ]; then
  if GH_HOST="$gh_host" gh release view "$tag" --repo "$gh_repo" >/dev/null 2>&1; then
    if [ "$resume" = 1 ]; then
      release_exists=1
    else
      die "GitHub Release $tag already exists on $gh_host/$gh_repo (pass --resume to finish updating the Homebrew cask)"
    fi
  fi
fi

if [ "$skip_preflight" = 0 ] && [ -f "$repo_root/scripts/release_checks.py" ]; then
  preflight_args=(preflight --version "$version" --allow-sha-placeholder)
  if [ -n "$prev_tag" ]; then
    preflight_args+=(--prev "$prev_tag")
  fi
  if [ -n "$notes_file" ]; then
    preflight_args+=(--notes-file "$notes_file")
  fi
  if [ "$dry_run" = 0 ]; then
    preflight_args+=(--strict)
    python3 "$repo_root/scripts/release_checks.py" "${preflight_args[@]}" \
      || die "release preflight checks failed (fix findings above or pass --skip-preflight)"
  else
    python3 "$repo_root/scripts/release_checks.py" "${preflight_args[@]}" || true
  fi
fi

echo "version:  $version ($tag)"
echo "commit:   $head_short (${branch:-detached})"
echo "repo:     $gh_host/$gh_repo"
if [ "$dry_run" = 1 ]; then
  echo "mode:     dry-run (no tags, GitHub Release, or cask mutations)"
elif [ "$resume" = 1 ]; then
  echo "mode:     resume (local_tag=$tag_local_exists, remote_tag=$tag_remote_exists, release=$release_exists)"
else
  echo "mode:     publish"
fi

# ── [2/7] Gate verification ──────────────────────────────────────────────────
if [ "$skip_gate" = 1 ]; then
  step "2/7" "Gate skipped (--skip-gate)"
else
  step "2/7" "Running ./bin/agent-cli gate"
  "$repo_root/bin/agent-cli" gate
fi

# ── [3/7] Build release Loom.app, DMG (no notarization), and SHA-256 ─────────
dmg_name="Loom-${version}.dmg"
sha256=""
dmg_path=""
sha_path=""

if [ "$release_exists" = 1 ]; then
  step "3/7" "Skipping DMG build (--resume: GitHub Release $tag already exists)"
else
  step "3/7" "Building release Loom.app and DMG (no Developer ID notarization)"

  dist_args=(--no-notarize)
  if [ "$no_build" = 1 ]; then
    dist_args+=(--no-build)
  fi

  "$repo_root/scripts/dist.sh" "${dist_args[@]}"

  app_path="$LOOM_BUILD_ROOT/Loom.app"
  dist_dir="$LOOM_BUILD_ROOT/dist"
  dmg_path="$dist_dir/$dmg_name"
  sha_path="${dmg_path}.sha256"

  [ -d "$app_path" ] || die "expected release bundle not found at $app_path"
  [ -f "$dmg_path" ] || die "expected DMG not found at $dmg_path"
  [ -f "$sha_path" ] || die "expected SHA-256 file not found at $sha_path"

  (cd "$dist_dir" && shasum -a 256 -c "${dmg_name}.sha256")
  sha256="$(awk '{print $1}' "$sha_path" | head -1 | tr 'A-F' 'a-f')"
  [[ "$sha256" =~ ^[0-9a-f]{64}$ ]] || die "invalid SHA-256 digest in $sha_path: '$sha256'"

  echo "app:      $app_path"
  echo "dmg:      $dmg_path"
  echo "sha256:   $sha256"
fi

# ── [4/7] Prepare and validate GitHub Release notes ──────────────────────────
if [ "$release_exists" = 1 ]; then
  step "4/7" "Skipping release notes (--resume: GitHub Release $tag already exists)"
else
  step "4/7" "Preparing GitHub Release notes"

  if [ -z "$notes_file" ]; then
    notes_file="$repo_root/.scratch/release-notes-${tag}.md"
    if [ ! -f "$notes_file" ]; then
      rn_args=("$tag" --sha256 "$sha256" --out "$notes_file")
      if [ -n "$prev_tag" ]; then
        rn_args+=(--prev "$prev_tag")
      fi
      "$repo_root/scripts/release-notes.sh" "${rn_args[@]}"
    else
      echo "Using existing release notes file: $notes_file"
    fi
  else
    echo "Using provided release notes file: $notes_file"
  fi

  # Verify the DMG SHA-256 in the notes file matches the freshly built DMG (hdiutil/codesign
  # output is not byte-reproducible across dry-run and publish runs). In publish mode, refresh
  # any stale digest or SHA placeholder in place and re-verify before publishing.
  NOTES_FILE="$notes_file" DMG_NAME="$dmg_name" SHA256="$sha256" DRY_RUN="$dry_run" python3 - <<'PY'
import os, re, sys, tempfile
from pathlib import Path

notes_path = Path(os.environ["NOTES_FILE"])
dmg_name = os.environ["DMG_NAME"]
sha256 = os.environ["SHA256"].lower()
dry_run = os.environ["DRY_RUN"] == "1"

text = notes_path.read_text(encoding="utf-8")
esc_dmg = re.escape(dmg_name)

pat_before = re.compile(r"\b([0-9a-fA-F]{64}|<paste-64-char-sha256>|SHA256_PLACEHOLDER)([ \t]+" + esc_dmg + r")\b")
pat_after = re.compile(r"\b(" + esc_dmg + r"[ \t]+)([0-9a-fA-F]{64}|<paste-64-char-sha256>|SHA256_PLACEHOLDER)\b")

stale = []
def repl_before(m):
    cur = m.group(1)
    if cur.lower() != sha256:
        stale.append(cur)
    return sha256 + m.group(2)

def repl_after(m):
    cur = m.group(2)
    if cur.lower() != sha256:
        stale.append(cur)
    return m.group(1) + sha256

updated = pat_before.sub(repl_before, text)
updated = pat_after.sub(repl_after, updated)

if stale:
    if dry_run:
        print(
            f"note: {notes_path} has stale DMG SHA-256 ({stale[0][:12]}...) vs built DMG ({sha256[:12]}...); "
            "publish run will refresh it automatically"
        )
    else:
        fd, tmp = tempfile.mkstemp(prefix=".release-notes.", dir=str(notes_path.parent))
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(updated)
            os.replace(tmp, notes_path)
        except Exception:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise
        print(f"Refreshed DMG SHA-256 in {notes_path} ({stale[0][:12]}... -> {sha256[:12]}...)")
        text = notes_path.read_text(encoding="utf-8")

# Final verification: ensure no stale digest remains and the fresh SHA-256 is present.
if not dry_run:
    found = [m.group(1).lower() for m in pat_before.finditer(text)] + [m.group(2).lower() for m in pat_after.finditer(text)]
    if any(d != sha256 for d in found):
        sys.exit(f"error: {notes_path} still contains a mismatched SHA-256 for {dmg_name}")
    if sha256 not in text.lower():
        sys.exit(
            f"error: {notes_path} does not contain the built DMG SHA-256 ({sha256}); "
            f"add a `{sha256}  {dmg_name}` line in Assets & Checksums"
        )
PY

  if [ -f "$repo_root/scripts/release_checks.py" ]; then
    notes_check_args=(notes --version "$version" --notes-file "$notes_file")
    if [ "$dry_run" = 1 ]; then
      notes_check_args+=(--allow-sha-placeholder)
    else
      notes_check_args+=(--sha256 "$sha256" --strict)
    fi
    if ! python3 "$repo_root/scripts/release_checks.py" "${notes_check_args[@]}"; then
      if [ "$dry_run" = 1 ]; then
        echo "note: $notes_file failed release notes validation (would fail without --dry-run)"
      else
        die "$notes_file failed release notes validation; fix the issues above or pass --notes-file <path>"
      fi
    fi
  elif grep -Eq 'First headline feature' "$notes_file"; then
    if [ "$dry_run" = 1 ]; then
      echo "note: $notes_file still contains template placeholders; edit it before running without --dry-run"
    else
      die "$notes_file still contains template placeholders; edit it or pass --notes-file <path>"
    fi
  fi
fi

# ── [5/7] Tag the release ────────────────────────────────────────────────────
step "5/7" "Tagging $tag on $head_short"

tag_flag="-s"
if [ "$unsigned_tag" = 1 ]; then
  tag_flag="-a"
fi

if [ "$dry_run" = 1 ]; then
  if [ "$tag_local_exists" = 1 ]; then
    echo "[dry-run] local tag $tag already points to $head_short (would skip git tag)"
  else
    echo "[dry-run] would run: git tag $tag_flag $tag -m \"Loom $version\""
  fi
  if [ "$tag_remote_exists" = 1 ]; then
    echo "[dry-run] remote tag $tag already points to $head_short on origin (would skip git push)"
  else
    echo "[dry-run] would run: git push origin $tag"
  fi
else
  if [ "$tag_local_exists" = 1 ]; then
    echo "Local tag $tag already points to $head_short; skipping git tag."
  else
    git tag "$tag_flag" "$tag" -m "Loom $version"
  fi
  if [ "$tag_remote_exists" = 1 ]; then
    echo "Remote tag $tag already points to $head_short on origin; skipping git push."
  else
    git push origin "$tag"
  fi
fi

# ── [6/7] Publish GitHub Release ─────────────────────────────────────────────
step "6/7" "Publishing GitHub Release $tag"

if [ "$release_exists" = 1 ]; then
  echo "GitHub Release $tag already exists on $gh_host/$gh_repo; skipping gh release create."
elif [ "$dry_run" = 1 ]; then
  echo "[dry-run] would run: GH_HOST=$gh_host gh release create $tag \"$dmg_path\" \"$sha_path\" --repo $gh_repo --title \"Loom $version\" --notes-file \"$notes_file\" --verify-tag"
else
  GH_HOST="$gh_host" gh release create "$tag" "$dmg_path" "$sha_path" \
    --repo "$gh_repo" \
    --title "Loom $version" \
    --notes-file "$notes_file" \
    --verify-tag
fi

# ── [7/7] Update Homebrew cask ───────────────────────────────────────────────
step "7/7" "Updating Homebrew cask (Casks/loom-studio.rb)"

cask_args=("$tag")
if [ -n "$sha256" ]; then
  cask_args+=(--sha256 "$sha256")
fi
if [ -n "$tap_path" ]; then
  cask_args+=(--sync-tap "$tap_path")
fi

if [ "$dry_run" = 1 ]; then
  echo "[dry-run] would run: scripts/update-cask.sh ${cask_args[*]}"
  printf '\nDry run complete. No tags, GitHub Releases, or Homebrew cask files were modified.\n'
else
  "$repo_root/scripts/update-cask.sh" "${cask_args[@]}"
  printf '\nRelease %s published.\n' "$tag"
  echo "Review Casks/loom-studio.rb, then commit and push the cask bump:"
  echo "  git diff Casks/loom-studio.rb"
  if [ -n "$tap_path" ]; then
    echo "  git -C \"$tap_path\" diff Casks/loom-studio.rb"
  fi
  echo ""
  echo "Next: update local /Applications/Loom.app and validate the update path for other users:"
  echo "  loomctl update"
  if [ -n "$tap_path" ]; then
    echo "  python3 scripts/release_checks.py postflight --version $version --tap \"$tap_path\""
  else
    echo "  python3 scripts/release_checks.py postflight --version $version"
  fi
fi
