#!/usr/bin/env bash
# Install or update Loom on macOS (Apple silicon) from GitHub Releases on github.com.
#
# Usage:
#   bash <(gh api repos/derektraini/loom/contents/scripts/install.sh --hostname github.com -H "Accept: application/vnd.github.raw")
#   scripts/install.sh [<version-or-tag>] [--no-pi] [--no-link]
#
# What it does:
#   1. Checks macOS + Apple silicon (arm64) and gh auth on github.com.
#   2. Ensures pi-coding-agent is installed via Homebrew (unless --no-pi).
#   3. Downloads Loom-<version>.dmg and its .sha256 via `gh release download` and verifies SHA-256.
#   4. Guards /Applications/Loom.app against overwriting another app's bundle.
#   5. Atomically installs /Applications/Loom.app and clears com.apple.quarantine (interim until Developer ID notarization).
#   6. Symlinks /opt/homebrew/bin/loomctl (unless --no-link or owned by another tool).
set -euo pipefail

GH_HOST_NAME="github.com"
GH_REPO="derektraini/loom"
EXPECTED_BUNDLE_ID="dev.loom.app"

APPS_DIR="${LOOM_INSTALL_APPS_DIR:-/Applications}"
BIN_DIR="${LOOM_INSTALL_BIN_DIR:-/opt/homebrew/bin}"
LOCAL_DMG="${LOOM_INSTALL_DMG:-}"

TAG=""
INSTALL_PI=1
LINK_CLI=1
[ "${LOOM_INSTALL_SKIP_PI:-0}" = "1" ] && INSTALL_PI=0

usage() {
  cat <<EOF
Usage: ${0##*/} [<version-or-tag>] [--no-pi] [--no-link]

Install or update Loom on macOS (Apple silicon) from $GH_HOST_NAME/$GH_REPO.

Options:
  <version-or-tag>  Release version or tag to install (for example: 0.7.0 or v0.7.0).
                    Defaults to the latest published release.
  --no-pi           Skip checking/installing pi-coding-agent.
  --no-link         Skip symlinking loomctl into $BIN_DIR.
  -h, --help        Show this help.
EOF
}

log() {
  printf '==> %s\n' "$*"
}

warn() {
  printf 'warning: %s\n' "$*" >&2
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --no-pi)
      INSTALL_PI=0
      shift
      ;;
    --no-link)
      LINK_CLI=0
      shift
      ;;
    -*)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
    *)
      [ -z "$TAG" ] || { echo "error: unexpected argument '$1'" >&2; usage >&2; exit 2; }
      TAG="$1"
      shift
      ;;
  esac
done

# 1. Platform check.
[ "$(uname -s)" = "Darwin" ] || die "Loom is only supported on macOS."
[ "$(uname -m)" = "arm64" ] || die "Loom requires Apple silicon (arm64); found $(uname -m)."

# 2. Bundle ID guard before touching /Applications/Loom.app.
APP_DEST="$APPS_DIR/Loom.app"
read_bundle_id() {
  local app_path="$1"
  local plist="$app_path/Contents/Info.plist"
  [ -f "$plist" ] || return 0
  /usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$plist" 2>/dev/null || true
}

check_existing_app() {
  if [ ! -e "$APP_DEST" ]; then
    return 0
  fi
  local existing_id
  existing_id="$(read_bundle_id "$APP_DEST")"
  if [ -n "$existing_id" ] && [ "$existing_id" != "$EXPECTED_BUNDLE_ID" ]; then
    die "$APP_DEST has unexpected CFBundleIdentifier '$existing_id' (expected '$EXPECTED_BUNDLE_ID'). Refusing to overwrite it."
  fi
  if [ -z "$existing_id" ]; then
    die "$APP_DEST exists but has no readable CFBundleIdentifier in Contents/Info.plist. Refusing to overwrite it."
  fi
}

check_existing_app
[ -d "$APPS_DIR" ] && [ -w "$APPS_DIR" ] || die "Cannot write to $APPS_DIR."

# 3. Check/install pi-coding-agent.
find_pi() {
  if command -v pi >/dev/null 2>&1; then
    command -v pi
  elif [ -x /opt/homebrew/bin/pi ]; then
    printf '%s\n' /opt/homebrew/bin/pi
  fi
}

PI_WAS_INSTALLED=0
if [ "$INSTALL_PI" = 1 ]; then
  PI_BIN="$(find_pi || true)"
  if [ -n "$PI_BIN" ]; then
    log "Found pi at $PI_BIN"
  else
    log "Installing pi-coding-agent via Homebrew..."
    BREW_BIN="$(command -v brew || true)"
    [ -n "$BREW_BIN" ] || [ ! -x /opt/homebrew/bin/brew ] || BREW_BIN="/opt/homebrew/bin/brew"
    if [ -z "$BREW_BIN" ]; then
      die "Homebrew is required to install pi-coding-agent. Install Homebrew at https://brew.sh, or re-run with --no-pi."
    fi
    "$BREW_BIN" install pi-coding-agent
    PI_WAS_INSTALLED=1
  fi
fi

# 4. Prepare temp workspace and cleanup trap.
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/loom-install.XXXXXX")"
MOUNT_DIR="$TMP_DIR/mnt"
STAGE_APP=""
PREV_APP=""

cleanup() {
  if [ -d "$MOUNT_DIR" ] && mount | grep -Fq " on $MOUNT_DIR "; then
    hdiutil detach "$MOUNT_DIR" -quiet 2>/dev/null || hdiutil detach "$MOUNT_DIR" -force -quiet 2>/dev/null || true
  fi
  if [ -n "$PREV_APP" ] && [ -e "$PREV_APP" ] && [ ! -e "$APP_DEST" ]; then
    mv "$PREV_APP" "$APP_DEST" || true
  fi
  [ -n "$STAGE_APP" ] && [ -e "$STAGE_APP" ] && rm -rf "$STAGE_APP" || true
  rm -rf "$TMP_DIR" || true
}
trap cleanup EXIT

# 5. Download release DMG + .sha256 (or use LOOM_INSTALL_DMG for local testing) and verify SHA-256.
DMG_PATH=""
SHA_PATH=""

if [ -n "$LOCAL_DMG" ]; then
  [ -f "$LOCAL_DMG" ] || die "LOOM_INSTALL_DMG not found: $LOCAL_DMG"
  DMG_NAME="$(basename "$LOCAL_DMG")"
  cp "$LOCAL_DMG" "$TMP_DIR/$DMG_NAME"
  DMG_PATH="$TMP_DIR/$DMG_NAME"
  if [ -f "${LOCAL_DMG}.sha256" ]; then
    cp "${LOCAL_DMG}.sha256" "$TMP_DIR/${DMG_NAME}.sha256"
    SHA_PATH="$TMP_DIR/${DMG_NAME}.sha256"
  else
    die "Missing checksum file: ${LOCAL_DMG}.sha256"
  fi
else
  command -v gh >/dev/null 2>&1 || die "GitHub CLI (gh) is required. Install it with: brew install gh"
  if ! GH_HOST="$GH_HOST_NAME" gh auth status --hostname "$GH_HOST_NAME" >/dev/null 2>&1; then
    die "gh is not signed in to $GH_HOST_NAME. Run: gh auth login --hostname $GH_HOST_NAME"
  fi

  if [ -n "$TAG" ]; then
    VERSION="${TAG#v}"
    TAG="v${VERSION}"
  else
    log "Resolving latest Loom release on $GH_HOST_NAME/$GH_REPO..."
    TAG="$(GH_HOST="$GH_HOST_NAME" gh release view --repo "$GH_REPO" --json tagName --jq '.tagName')" \
      || die "Could not resolve latest release from $GH_HOST_NAME/$GH_REPO."
    VERSION="${TAG#v}"
  fi

  DMG_NAME="Loom-${VERSION}.dmg"
  SHA_NAME="${DMG_NAME}.sha256"
  log "Downloading $DMG_NAME and $SHA_NAME ($TAG)..."
  GH_HOST="$GH_HOST_NAME" gh release download "$TAG" \
    --repo "$GH_REPO" \
    --dir "$TMP_DIR" \
    --pattern "$DMG_NAME" \
    --pattern "$SHA_NAME" \
    || die "Failed to download $DMG_NAME and $SHA_NAME from release $TAG."

  DMG_PATH="$TMP_DIR/$DMG_NAME"
  SHA_PATH="$TMP_DIR/$SHA_NAME"
  [ -f "$DMG_PATH" ] || die "Expected asset $DMG_NAME was not downloaded."
  [ -f "$SHA_PATH" ] || die "Expected checksum file $SHA_NAME was not downloaded."
fi

log "Verifying SHA-256 checksum..."
SHA_LINE_COUNT="$(wc -l < "$SHA_PATH" | tr -d '[:space:]')"
[ "$SHA_LINE_COUNT" = 1 ] && grep -Eq "^[0-9a-fA-F]{64}  $(basename "$DMG_PATH")$" "$SHA_PATH" \
  || die "Unexpected checksum file format in $(basename "$SHA_PATH")."
(cd "$TMP_DIR" && shasum -a 256 -c "$(basename "$SHA_PATH")") \
  || die "SHA-256 verification failed for $(basename "$DMG_PATH")."

# 6. Mount DMG and verify bundled app identity.
mkdir -p "$MOUNT_DIR"
log "Mounting $(basename "$DMG_PATH")..."
hdiutil attach "$DMG_PATH" -nobrowse -readonly -mountpoint "$MOUNT_DIR" -quiet \
  || die "Failed to mount $(basename "$DMG_PATH")."

SRC_APP="$MOUNT_DIR/Loom.app"
[ -d "$SRC_APP" ] || die "Loom.app not found inside $(basename "$DMG_PATH")."
SRC_BUNDLE_ID="$(read_bundle_id "$SRC_APP")"
[ "$SRC_BUNDLE_ID" = "$EXPECTED_BUNDLE_ID" ] \
  || die "Unexpected CFBundleIdentifier '$SRC_BUNDLE_ID' in DMG (expected '$EXPECTED_BUNDLE_ID')."

INSTALLED_VERSION="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$SRC_APP/Contents/Info.plist" 2>/dev/null || echo "${VERSION:-unknown}")"

# 7. Atomic install into $APPS_DIR/Loom.app + interim quarantine clear.
# Re-check existing app right before swapping.
check_existing_app

STAGE_APP="$APPS_DIR/.Loom.app.staging.$$"
PREV_APP="$APPS_DIR/.Loom.app.prev.$$"
rm -rf "$STAGE_APP" "$PREV_APP"

log "Copying Loom $INSTALLED_VERSION to $APP_DEST..."
ditto "$SRC_APP" "$STAGE_APP"

# Interim until Loom is signed with a Developer ID and notarized.
xattr -dr com.apple.quarantine "$STAGE_APP" 2>/dev/null || true

if [ -e "$APP_DEST" ]; then
  mv "$APP_DEST" "$PREV_APP"
  if mv "$STAGE_APP" "$APP_DEST"; then
    STAGE_APP=""
    rm -rf "$PREV_APP"
    PREV_APP=""
  else
    mv "$PREV_APP" "$APP_DEST" || true
    die "Failed to move staged Loom.app into $APP_DEST; restored previous installation."
  fi
else
  mv "$STAGE_APP" "$APP_DEST"
  STAGE_APP=""
fi

hdiutil detach "$MOUNT_DIR" -quiet || true

# 8. Symlink loomctl into $BIN_DIR (with ownership guard).
LOOMCTL_TARGET="$APP_DEST/Contents/MacOS/loomctl"
if [ "$LINK_CLI" = 1 ]; then
  if [ ! -x "$LOOMCTL_TARGET" ]; then
    warn "loomctl binary not found at $LOOMCTL_TARGET; skipping PATH symlink."
  else
    LINK_DIR=""
    if [ -d "$BIN_DIR" ] && [ -w "$BIN_DIR" ]; then
      LINK_DIR="$BIN_DIR"
    elif mkdir -p "$HOME/.local/bin" 2>/dev/null && [ -w "$HOME/.local/bin" ]; then
      LINK_DIR="$HOME/.local/bin"
      warn "$BIN_DIR is not writable; using $LINK_DIR instead."
    else
      warn "Neither $BIN_DIR nor $HOME/.local/bin is writable; skipping loomctl symlink."
    fi

    if [ -n "$LINK_DIR" ]; then
      LINK_PATH="$LINK_DIR/loomctl"
      if [ -L "$LINK_PATH" ]; then
        CURRENT_TARGET="$(readlink "$LINK_PATH")"
        if [ "$CURRENT_TARGET" = "$LOOMCTL_TARGET" ]; then
          log "loomctl already linked at $LINK_PATH -> $LOOMCTL_TARGET"
        else
          warn "$LINK_PATH points to $CURRENT_TARGET (not $LOOMCTL_TARGET); leaving it untouched."
        fi
      elif [ -e "$LINK_PATH" ]; then
        warn "$LINK_PATH already exists and is not a symlink to Loom; leaving it untouched."
      else
        ln -s "$LOOMCTL_TARGET" "$LINK_PATH"
        log "Linked $LINK_PATH -> $LOOMCTL_TARGET"
      fi
    fi
  fi
fi

# 9. Summary & next steps.
log "Installed Loom $INSTALLED_VERSION at $APP_DEST"

ESCAPED_DEST="$(printf '%s' "$APP_DEST" | sed -e 's/[.[\*^$()+?{|\\]/\\&/g')"
if pgrep -f "^${ESCAPED_DEST}/Contents/MacOS/loom([[:space:]]|$)" >/dev/null 2>&1; then
  warn "Loom is currently running; quit and reopen it to use $INSTALLED_VERSION."
fi

if [ "$PI_WAS_INSTALLED" = 1 ] || [ ! -d "$HOME/.pi/versions" ]; then
  cat <<EOF

Next steps:
  1. Sign in to pi once in Terminal (run /login, then press Ctrl+C):
       pi
  2. Open Loom:
       open -a "$APP_DEST"
EOF
else
  cat <<EOF

Open Loom:
  open -a "$APP_DEST"
EOF
fi
