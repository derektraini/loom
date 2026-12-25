#!/usr/bin/env bash
# Rewrites version, sha256, and GitHub asset id in Casks/loom-studio.rb from a published release,
# and optionally syncs the file into a local clone of derektraini/homebrew-tap.
#
# Usage:
#   scripts/update-cask.sh [<version-or-tag>] [--sha256 <hex>] [--asset-id <id>] [--sync-tap <path>]
set -euo pipefail

usage() {
  cat <<EOF
Usage: ${0##*/} [<version-or-tag>] [--sha256 <hex>] [--asset-id <id>] [--sync-tap <tap-repo-path>]

Rewrite version, sha256, and GitHub release asset id in Casks/loom-studio.rb.
Defaults <version-or-tag> to the workspace version in Cargo.toml.
EOF
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
cask="$repo_root/Casks/loom-studio.rb"
gh_host="github.com"
gh_repo="derektraini/loom"

tag=""
sha256=""
asset_id=""
tap_path=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --sha256)
      sha256="${2:-}"
      [ -n "$sha256" ] || { echo "error: --sha256 needs a 64-char hex digest" >&2; exit 2; }
      shift 2
      ;;
    --asset-id)
      asset_id="${2:-}"
      [ -n "$asset_id" ] || { echo "error: --asset-id needs a numeric id" >&2; exit 2; }
      shift 2
      ;;
    --sync-tap)
      tap_path="${2:-}"
      [ -n "$tap_path" ] || { echo "error: --sync-tap needs a path" >&2; exit 2; }
      shift 2
      ;;
    -*)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$tag" ] || { echo "error: unexpected argument '$1'" >&2; usage >&2; exit 2; }
      tag="$1"
      shift
      ;;
  esac
done

[ -f "$cask" ] || { echo "error: cask not found at $cask" >&2; exit 1; }

if [ -z "$tag" ]; then
  tag="$(grep -m1 '^version' "$repo_root/Cargo.toml" | sed -E 's/.*"(.*)".*/\1/' || true)"
  [ -n "$tag" ] || { echo "error: no workspace version found in Cargo.toml" >&2; exit 1; }
fi

version="${tag#v}"
tag="v${version}"
dmg_name="Loom-${version}.dmg"
sha_name="${dmg_name}.sha256"

if [ -z "$asset_id" ] || [ -z "$sha256" ]; then
  release_json="$(GH_HOST="$gh_host" gh release view "$tag" --repo "$gh_repo" --json assets,body 2>/dev/null)" \
    || { echo "error: could not read release $tag from $gh_host/$gh_repo" >&2; exit 1; }

  parsed="$(RELEASE_JSON="$release_json" DMG_NAME="$dmg_name" SHA_NAME="$sha_name" python3 - <<'PY'
import json, os, re, sys
data = json.loads(os.environ["RELEASE_JSON"])
dmg_name = os.environ["DMG_NAME"]
sha_name = os.environ["SHA_NAME"]
assets = data.get("assets") or []

dmg_asset = next((a for a in assets if a.get("name") == dmg_name), None)
if not dmg_asset:
    sys.exit(f"missing release dmg ({dmg_name})")
api_url = dmg_asset.get("apiUrl") or ""
m_id = re.search(r"/releases/assets/([0-9]+)$", api_url)
if not m_id:
    sys.exit(f"could not parse asset id from {api_url!r}")

sha_asset = next((a for a in assets if a.get("name") == sha_name), None)
sha_asset_id = ""
if sha_asset:
    m_sha_id = re.search(r"/releases/assets/([0-9]+)$", sha_asset.get("apiUrl") or "")
    if m_sha_id:
        sha_asset_id = m_sha_id.group(1)

body = data.get("body") or ""
m_sha = re.search(r"\b([0-9a-fA-F]{64})\s+" + re.escape(dmg_name) + r"\b", body)
if not m_sha:
    m_sha = re.search(re.escape(dmg_name) + r"\s+([0-9a-fA-F]{64})\b", body)

print(m_id.group(1))
print(sha_asset_id)
print(m_sha.group(1).lower() if m_sha else "")
PY
)" || { echo "error: release $tag does not have a $dmg_name asset" >&2; exit 1; }

  parsed_id="$(printf '%s\n' "$parsed" | sed -n '1p')"
  sha_asset_id="$(printf '%s\n' "$parsed" | sed -n '2p')"
  body_sha="$(printf '%s\n' "$parsed" | sed -n '3p')"

  [ -n "$asset_id" ] || asset_id="$parsed_id"

  if [ -z "$sha256" ]; then
    if [ -n "$sha_asset_id" ]; then
      sha_content="$(GH_HOST="$gh_host" gh api -H "Accept: application/octet-stream" "repos/$gh_repo/releases/assets/$sha_asset_id" 2>/dev/null || true)"
      sha256="$(printf '%s\n' "$sha_content" | awk '{print $1}' | head -1)"
    fi
    if [ -z "$sha256" ] && [ -n "$body_sha" ]; then
      sha256="$body_sha"
    fi
    if [ -z "$sha256" ]; then
      local_sha="${LOOM_BUILD_ROOT:-$repo_root/target}/dist/$sha_name"
      if [ -f "$local_sha" ]; then
        sha256="$(awk '{print $1}' "$local_sha" | head -1)"
      fi
    fi
    if [ -z "$sha256" ]; then
      echo "error: no SHA-256 found in release $tag ($sha_name asset, body, or local dist); pass --sha256" >&2
      exit 1
    fi
  fi
fi

[[ "$asset_id" =~ ^[0-9]+$ ]] || { echo "error: invalid numeric asset id '$asset_id'" >&2; exit 1; }
sha256="$(printf '%s' "$sha256" | tr 'A-F' 'a-f')"
[[ "$sha256" =~ ^[0-9a-f]{64}$ ]] || { echo "error: invalid SHA-256 '$sha256'" >&2; exit 1; }

tmp_cask="$(mktemp "${TMPDIR:-/tmp}/loom-cask.XXXXXX")"
sed \
  -e "s#^\(  version \)\"[^\"]*\"#\1\"${version}\"#" \
  -e "s#^\(  sha256 \)\"[^\"]*\"#\1\"${sha256}\"#" \
  -e "s#\(/releases/assets/\)[0-9][0-9]*#\1${asset_id}#" \
  "$cask" > "$tmp_cask"
mv "$tmp_cask" "$cask"

echo "version:  $version" >&2
echo "asset_id: $asset_id" >&2
echo "sha256:   $sha256" >&2
echo "Updated $cask" >&2

if [ -n "$tap_path" ]; then
  [ -d "$tap_path/Casks" ] || { echo "error: no Casks directory in tap at $tap_path" >&2; exit 1; }
  cp "$cask" "$tap_path/Casks/loom-studio.rb"
  echo "Synced $tap_path/Casks/loom-studio.rb (commit and push the tap yourself)" >&2
fi
