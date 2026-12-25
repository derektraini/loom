#!/usr/bin/env bash
# Scaffold README-grade GitHub Release notes from docs/release-notes-template.md.
#
# Usage:
#   scripts/release-notes.sh [<version-or-tag>] [--prev <tag>] [--sha256 <hex>] [--out <path>]
#
# Fills version, release date, previous tag, CHANGELOG.md anchor, "Built after #NNN",
# and DMG SHA-256 (from --sha256 or $LOOM_BUILD_ROOT/dist/Loom-<version>.dmg.sha256).
# Writes to stdout unless --out <path> is given. Never mutates GitHub Releases.
set -euo pipefail

usage() {
  cat <<EOF
Usage: ${0##*/} [<version-or-tag>] [--prev <tag>] [--sha256 <hex>] [--out <path>]

Scaffold scannable GitHub Release notes from docs/release-notes-template.md.
Defaults <version-or-tag> to the workspace version in Cargo.toml.
EOF
}

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/.." && pwd)"
template="$repo_root/docs/release-notes-template.md"
changelog="$repo_root/CHANGELOG.md"

version_arg=""
prev_tag=""
sha256=""
out_path=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --prev)
      prev_tag="${2:-}"
      [ -n "$prev_tag" ] || { echo "error: --prev needs a tag such as v0.10.0" >&2; exit 2; }
      shift 2
      ;;
    --sha256)
      sha256="${2:-}"
      [ -n "$sha256" ] || { echo "error: --sha256 needs a 64-char hex digest" >&2; exit 2; }
      shift 2
      ;;
    --out)
      out_path="${2:-}"
      [ -n "$out_path" ] || { echo "error: --out needs a file path" >&2; exit 2; }
      shift 2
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

[ -f "$template" ] || { echo "error: template not found at $template" >&2; exit 1; }

if [ -z "$version_arg" ]; then
  version_arg="$(grep -m1 '^version' "$repo_root/Cargo.toml" | sed -E 's/.*"(.*)".*/\1/' || true)"
  [ -n "$version_arg" ] || { echo "error: no workspace version found in Cargo.toml" >&2; exit 1; }
fi

version="${version_arg#v}"
tag="v${version}"

if [ -z "$prev_tag" ]; then
  prev_tag="$(git -C "$repo_root" tag -l 'v*' --sort=-version:refname | grep -Fxv "$tag" | head -1 || true)"
  [ -n "$prev_tag" ] || prev_tag="v0.0.0"
fi

if [ -z "$sha256" ]; then
  dist_sha="${LOOM_BUILD_ROOT:-$repo_root/target}/dist/Loom-${version}.dmg.sha256"
  if [ -f "$dist_sha" ]; then
    sha256="$(awk '{print $1}' "$dist_sha" | head -1)"
  fi
fi

if [ -n "$sha256" ]; then
  sha256="$(printf '%s' "$sha256" | tr 'A-F' 'a-f')"
  [[ "$sha256" =~ ^[0-9a-f]{64}$ ]] || { echo "error: invalid SHA-256 '$sha256'" >&2; exit 2; }
else
  sha256="<paste-64-char-sha256>"
fi

rendered="$(
  TEMPLATE="$template" \
  CHANGELOG="$changelog" \
  VERSION="$version" \
  PREV_TAG="$prev_tag" \
  SHA256="$sha256" \
  python3 - <<'PY'
import datetime, os, re
from pathlib import Path

template = Path(os.environ["TEMPLATE"]).read_text()
changelog_path = Path(os.environ["CHANGELOG"])
version = os.environ["VERSION"]
prev_tag = os.environ["PREV_TAG"]
sha256 = os.environ["SHA256"]

release_date = datetime.date.today().isoformat()
after_pr = "#NNN"

if changelog_path.is_file():
    cl_text = changelog_path.read_text(errors="ignore")
    m = re.search(
        r"^##\s+" + re.escape(version) + r"\s+\((\d{4}-\d{2}-\d{2})\)\s*$",
        cl_text,
        re.M,
    )
    if m:
        release_date = m.group(1)
        start = m.end()
        nxt = re.search(r"^##\s+", cl_text[start:], re.M)
        section = cl_text[start : start + nxt.start()] if nxt else cl_text[start:]
        m_pr = re.search(r"Built from `main` after (#\d+)", section)
        if m_pr:
            after_pr = m_pr.group(1)

# GitHub Markdown heading anchor for "## X.Y.Z (YYYY-MM-DD)": lowercase, strip dots/parens, spaces -> '-'
anchor_src = f"{version} ({release_date})".lower()
anchor = re.sub(r"[^a-z0-9 -]", "", anchor_src).replace(" ", "-")

out = (
    template.replace("X.Y.Z", version)
    .replace("YYYY-MM-DD", release_date)
    .replace("#NNN", after_pr)
    .replace("vPREV", prev_tag)
    .replace("CHANGELOG_ANCHOR", anchor)
    .replace("SHA256_PLACEHOLDER", sha256)
)
print(out, end="")
PY
)"

if [ -n "$out_path" ]; then
  mkdir -p "$(dirname "$out_path")"
  printf '%s' "$rendered" > "$out_path"
  echo "Wrote release notes draft to $out_path" >&2
else
  printf '%s' "$rendered"
fi
