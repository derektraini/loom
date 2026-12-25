#!/bin/bash
# Manage verified Blaze binaries (https://github.com/indexable-inc/blaze) for Loom on Apple silicon.
#
#   scripts/blaze.sh status              # show resolved Blaze binaries, probe status, and store size
#   scripts/blaze.sh install [--force]   # install SHA-256-verified Blaze binaries under ~/.blaze/loom
#   scripts/blaze.sh path compiler|query # print the resolved executable path for a role (exit 1 if missing)
#   scripts/blaze.sh gc                  # compact ~/.blaze/store
#
# Why two pinned releases today on macOS Apple silicon (M1-M4):
#   - v0.20261203.1 (upstream stable) crashes with SIGILL on M1-M4 (FEAT_CSSC `umin`, upstream #3167).
#   - v0.20261202.x runs `query` and `codemod` cleanly across all 7 Loom crates, but its native
#     build-script runner (`script.bin`) deadlocks on `Command::output()` pipes on macOS 27.3.
#   - v0.20261127.1 uses the WASM build-script runner and checks/tests/runs Loom's non-GUI crates
#     (loom-core, loom-engine, loom-fakeagent, loom-term, loomctl) 5x-16x faster than cold Cargo.
# Once a single upstream macOS `blaze` on PATH or ~/.blaze/bin passes both ISA and compiler probes
# (plus `query`), this script automatically uses that unified binary for both roles.
set -euo pipefail

BLAZE_COMPILER_VER="${LOOM_BLAZE_COMPILER_VERSION:-0.20261127.1}"
BLAZE_QUERY_VER="${LOOM_BLAZE_QUERY_VERSION:-0.20261202.1}"
BLAZE_RELEASES="${BLAZE_RELEASES:-https://blaze-releases.ix.dev}"
BLAZE_RELEASES="${BLAZE_RELEASES%/}"
BLAZE_HOME_DIR="${BLAZE_HOME:-$HOME/.blaze}"
LOOM_BLAZE_ROOT="$BLAZE_HOME_DIR/loom"

fail() {
  echo "blaze.sh: $*" >&2
  exit 1
}

host_target() {
  local os arch
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Darwin)
      if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
        arch=arm64
      fi
      case "$arch" in
        arm64|aarch64) echo "aarch64-apple-darwin" ;;
        *) fail "Blaze requires Apple silicon on macOS (got $arch)." ;;
      esac
      ;;
    Linux)
      case "$arch" in
        aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
        x86_64|amd64) echo "x86_64-unknown-linux-gnu" ;;
        *) fail "Unsupported Linux architecture: $arch" ;;
      esac
      ;;
    *) fail "Unsupported platform: $os/$arch" ;;
  esac
}

probe_version() {
  local bin="$1"
  [ -x "$bin" ] || return 1
  "$bin" --version 2>/dev/null | awk 'NR==1{print; exit}'
}

probe_isa() {
  local out
  out=$(probe_version "$1") || return 1
  [ -n "$out" ]
}

probe_query() {
  local bin="$1"
  probe_isa "$bin" || return 1
  "$bin" query --help >/dev/null 2>&1
}

version_token() {
  local line="$1"
  printf '%s\n' "$line" | awk '{for (i=1; i<=NF; i++) if ($i ~ /^[0-9]+\.[0-9]+/) {print $i; exit}}'
}

# Reject macOS releases known to SIGILL (0.20261203.*) or deadlock build.rs pipes (0.20261202.*).
compiler_version_safe() {
  local ver="$1"
  case "$ver" in
    0.20261202.*|0.20261203.*) return 1 ;;
    "") return 1 ;;
    *) return 0 ;;
  esac
}

probe_compiler() {
  local bin="$1" line ver
  line=$(probe_version "$bin") || return 1
  ver=$(version_token "$line")
  compiler_version_safe "$ver"
}

find_unified() {
  local cand
  for cand in "$(command -v blaze 2>/dev/null || true)" "$BLAZE_HOME_DIR/bin/blaze"; do
    [ -n "$cand" ] && [ -x "$cand" ] || continue
    if probe_compiler "$cand" && probe_query "$cand"; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}

resolve_compiler() {
  if [ -n "${LOOM_BLAZE_COMPILER_BIN:-}" ]; then
    [ -x "$LOOM_BLAZE_COMPILER_BIN" ] || return 1
    echo "$LOOM_BLAZE_COMPILER_BIN"
    return 0
  fi
  local u
  if u=$(find_unified); then
    echo "$u"
    return 0
  fi
  local cand
  for cand in \
    "$LOOM_BLAZE_ROOT/compiler/bin/blaze" \
    "$BLAZE_HOME_DIR/bin/blaze-$BLAZE_COMPILER_VER" \
    "$BLAZE_HOME_DIR/bin/blaze"; do
    [ -x "$cand" ] || continue
    if probe_compiler "$cand"; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}

resolve_query() {
  if [ -n "${LOOM_BLAZE_QUERY_BIN:-}" ]; then
    [ -x "$LOOM_BLAZE_QUERY_BIN" ] || return 1
    echo "$LOOM_BLAZE_QUERY_BIN"
    return 0
  fi
  local u
  if u=$(find_unified); then
    echo "$u"
    return 0
  fi
  local cand
  for cand in \
    "$LOOM_BLAZE_ROOT/query/bin/blaze" \
    "$BLAZE_HOME_DIR/bin/blaze-$BLAZE_QUERY_VER" \
    "$BLAZE_HOME_DIR/bin/blaze" \
    "$(command -v blaze 2>/dev/null || true)"; do
    [ -n "$cand" ] && [ -x "$cand" ] || continue
    if probe_query "$cand"; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}

sha256_file() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    fail "need shasum or sha256sum to verify downloads"
  fi
}

install_role() {
  local role="$1" ver="$2" target="$3" force="$4"
  local dest_bin="$LOOM_BLAZE_ROOT/$role/bin"
  if [ "$force" != "1" ] && [ -x "$dest_bin/blaze" ]; then
    if [ "$role" = "compiler" ] && probe_compiler "$dest_bin/blaze"; then
      echo "blaze.sh: $role already ready ($(probe_version "$dest_bin/blaze"))"
      return 0
    fi
    if [ "$role" = "query" ] && probe_query "$dest_bin/blaze"; then
      echo "blaze.sh: $role already ready ($(probe_version "$dest_bin/blaze"))"
      return 0
    fi
  fi

  case "$BLAZE_RELEASES" in
    https://*) ;;
    *) fail "BLAZE_RELEASES must use https:// (got $BLAZE_RELEASES)" ;;
  esac

  local tag="v${ver#v}" tmp asset want got unpacked
  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t loom-blaze)
  trap 'python3 -c "import shutil,sys; shutil.rmtree(sys.argv[1], ignore_errors=True)" "'"$tmp"'"' RETURN

  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$tmp/SHA256SUMS" "$BLAZE_RELEASES/$tag/SHA256SUMS" \
    || fail "could not fetch $BLAZE_RELEASES/$tag/SHA256SUMS"

  local xz_asset="blaze-$tag-$target.tar.xz"
  local gz_asset="blaze-$tag-$target.tar.gz"
  if awk -v n="$xz_asset" '$2 == n || $2 == "*" n { f=1 } END { exit !f }' "$tmp/SHA256SUMS"; then
    asset="$xz_asset"
  elif awk -v n="$gz_asset" '$2 == n || $2 == "*" n { f=1 } END { exit !f }' "$tmp/SHA256SUMS"; then
    asset="$gz_asset"
  else
    fail "release $tag has no archive for $target"
  fi
  want=$(awk -v n="$asset" '$2 == n || $2 == "*" n { print $1; exit }' "$tmp/SHA256SUMS")

  echo "blaze.sh: downloading $role ($asset)..."
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$tmp/$asset" "$BLAZE_RELEASES/$tag/$asset" \
    || fail "download failed for $asset"
  got=$(sha256_file "$tmp/$asset")
  [ "$got" = "$want" ] || fail "sha256 mismatch for $asset: got $got, want $want"

  mkdir -p "$tmp/unpacked"
  tar -xof "$tmp/$asset" -C "$tmp/unpacked" || fail "failed to unpack $asset"
  unpacked=$(find "$tmp/unpacked" -mindepth 1 -maxdepth 1 -type d | head -n 1)
  [ -n "$unpacked" ] && [ -x "$unpacked/blaze" ] || fail "archive $asset has no blaze executable"

  mkdir -p "$dest_bin"
  local prog base
  for prog in "$unpacked"/*; do
    [ -f "$prog" ] && [ -x "$prog" ] || continue
    base=$(basename "$prog")
    cp "$prog" "$dest_bin/.$base.new"
    chmod 755 "$dest_bin/.$base.new"
    mv -f "$dest_bin/.$base.new" "$dest_bin/$base"
  done

  # Install content-addressed toolchain shelf records into both v2/toolchain (0.20261127.x) and
  # toolchain (0.20261202.x+); filenames are BLAKE3 digests so shelves coexist without conflict.
  if [ -d "$unpacked/toolchain" ]; then
    local shelf entry name
    for shelf in "$BLAZE_HOME_DIR/v2/toolchain" "$BLAZE_HOME_DIR/toolchain"; do
      mkdir -p "$shelf"
      for entry in "$unpacked/toolchain"/*; do
        [ -f "$entry" ] || continue
        name=$(basename "$entry")
        [ -f "$shelf/$name" ] && continue
        cp "$entry" "$shelf/.$name.new"
        chmod 644 "$shelf/.$name.new"
        mv -f "$shelf/.$name.new" "$shelf/$name"
      done
    done
  fi

  if ! probe_isa "$dest_bin/blaze"; then
    fail "installed $role ($ver) failed ISA self-probe on this CPU"
  fi
  echo "blaze.sh: installed $role -> $dest_bin/blaze ($(probe_version "$dest_bin/blaze"))"
}

cmd_status() {
  local cbin="" cver="" qbin="" qver="" unified="false"
  if cbin=$(resolve_compiler 2>/dev/null); then
    cver=$(probe_version "$cbin" || true)
  fi
  if qbin=$(resolve_query 2>/dev/null); then
    qver=$(probe_version "$qbin" || true)
  fi
  if [ -n "$cbin" ] && [ "$cbin" = "$qbin" ]; then
    unified="true"
  fi
  local store_dir="$BLAZE_HOME_DIR/store"
  local store_kb=0
  if [ -d "$store_dir" ]; then
    store_kb=$(du -sk "$store_dir" 2>/dev/null | awk '{print $1}' || echo 0)
  fi
  echo "compiler_bin=$cbin"
  echo "compiler_version=$cver"
  echo "query_bin=$qbin"
  echo "query_version=$qver"
  echo "unified=$unified"
  echo "store_dir=$store_dir"
  echo "store_kb=$store_kb"
}

cmd_install() {
  local force=0
  for a in "$@"; do
    case "$a" in
      --force) force=1 ;;
      *) fail "unknown install option: $a" ;;
    esac
  done
  if [ "$force" = "0" ] && u=$(find_unified); then
    echo "blaze.sh: unified blaze already ready at $u ($(probe_version "$u"))"
    cmd_status
    return 0
  fi
  local target
  target=$(host_target)
  install_role compiler "$BLAZE_COMPILER_VER" "$target" "$force"
  install_role query "$BLAZE_QUERY_VER" "$target" "$force"
  cmd_status
}

cmd_path() {
  local role="${1:-}"
  case "$role" in
    compiler) resolve_compiler ;;
    query) resolve_query ;;
    *) fail "usage: scripts/blaze.sh path <compiler|query>" ;;
  esac
}

cmd_gc() {
  local bin
  bin=$(resolve_compiler) || fail "no working Blaze compiler installed (run: ./bin/agent-cli blaze install)"
  exec "$bin" gc "$@"
}

action="${1:-status}"
shift || true
case "$action" in
  status) cmd_status "$@" ;;
  install) cmd_install "$@" ;;
  path) cmd_path "$@" ;;
  gc) cmd_gc "$@" ;;
  -h|--help) sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) fail "unknown subcommand: $action (use status, install, path, gc)" ;;
esac
