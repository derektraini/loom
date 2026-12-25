#!/bin/bash
# Build "Loom Dev.app" from this checkout and open it beside the installed Loom.
#
#   scripts/dev.sh             # debug build, bundle, launch (stops if a dev instance runs)
#   scripts/dev.sh --restart   # quit the running dev instance first, then build and launch
#   scripts/dev.sh --release   # release build with Rune's headless tooling, like bundle.sh
#   scripts/dev.sh --no-build  # bundle and launch the binaries that exist
#   scripts/dev.sh --status    # print the dev instance's pid, title, bundle id and home
#   scripts/dev.sh --quit      # ask the dev instance to quit (by bundle id, never prod)
#   scripts/dev.sh --stage     # build and bundle "Loom Dev.app" without launching it, even while
#                              # the dev instance runs (Rebuild & Relaunch, step 1)
#   scripts/dev.sh --relaunch=PID  # wait for PID to exit, then launch the staged bundle
#                              # (Rebuild & Relaunch, step 2, run detached by the app)
#
# The dev app never shares anything with the installed Loom:
#   name "Loom Dev", bundle id dev.loom.app.dev, process loom-dev, window title "Loom Dev",
#   icon assets/LoomDev.icns, data in ~/Library/Application Support/Loom Dev (override: LOOM_DEV_HOME).
# The data folder holds the hub lock, run/ and worktrees/, and the launchd label is derived
# from it, so both apps run at the same time. Safe to run from a Loom worker thread: the app is
# started by `open`, so the thread's LOOM_* variables do not reach it.
# The bundle's Info.plist records this checkout (LOOM_DEV_REPO), its build folder
# (LOOM_DEV_TARGET) and PATH (LOOM_DEV_PATH): Loom Dev reads them for Loom Dev > Rebuild & Relaunch.
# bundle.sh never writes them, so the installed Loom never offers it.
set -euo pipefail
cd "$(dirname "$0")/.."

BUNDLE_ID="dev.loom.app.dev"
APP_NAME="Loom Dev"
EXE="loom-dev"
PROD_HOME="$HOME/Library/Application Support/Loom"
DEV_HOME="${LOOM_DEV_HOME:-$HOME/Library/Application Support/Loom Dev}"
case "$DEV_HOME" in "~/"*) DEV_HOME="$HOME/${DEV_HOME#\~/}" ;; esac
while [[ "$DEV_HOME" != "/" && "$DEV_HOME" == */ ]]; do DEV_HOME="${DEV_HOME%/}"; done
# What the bundle stores as LOOM_HOME. The default keeps `~/` so another macOS user (Atlas's
# helper login) gets a dev home in its own Library; LOOM_DEV_HOME is stored as given.
BUNDLE_HOME="${LOOM_DEV_HOME:-~/Library/Application Support/Loom Dev}"
while [[ "$BUNDLE_HOME" != "/" && "$BUNDLE_HOME" == */ ]]; do BUNDLE_HOME="${BUNDLE_HOME%/}"; done

profile=debug build=1 restart=0 action=launch wait_pid=
for a in "$@"; do
  case "$a" in
    --release) profile=release ;;
    --no-build) build=0 ;;
    --restart) restart=1 ;;
    --status) action=status ;;
    --quit) action=quit ;;
    --stage) action=stage ;;
    --relaunch=*) action=relaunch; wait_pid="${a#--relaunch=}" ;;
    -h|--help) sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "dev.sh: unknown option $a (see --help)" >&2; exit 2 ;;
  esac
done

if [ "$DEV_HOME" = "$PROD_HOME" ]; then
  echo "dev.sh: LOOM_DEV_HOME is the installed Loom's data folder ($PROD_HOME). Refusing." >&2
  exit 1
fi

# The pid in the dev home's hub.lock, if that lock is held by a live process.
dev_pid() {
  local f="$DEV_HOME/hub.lock" pid
  [ -f "$f" ] || return 1
  if ! python3 -c 'import fcntl, os, sys
fd = os.open(sys.argv[1], os.O_RDONLY)
try:
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    fcntl.flock(fd, fcntl.LOCK_UN)
    sys.exit(1)
except BlockingIOError:
    sys.exit(0)
finally:
    os.close(fd)' "$f" 2>/dev/null; then
    return 1
  fi
  pid=$(awk 'NR==1{print $1}' "$f")
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && echo "$pid"
}

status() {
  local pid
  if pid=$(dev_pid); then echo "running: yes (pid $pid)"; else echo "running: no"; fi
  echo "app:       $APP"
  echo "name:      $APP_NAME"
  echo "bundle id: $BUNDLE_ID"
  echo "process:   $EXE"
  echo "window:    $APP_NAME"
  echo "home:      $DEV_HOME"
  echo "atlas:     atlas open \"$APP\" --env \"LOOM_HOME=$BUNDLE_HOME\" --env \"LOOM_TITLE=$APP_NAME\""
}

quit_dev() {
  local pid i err
  pid=$(dev_pid) || { echo "dev.sh: no dev instance is running."; return 0; }
  # A quit Apple Event. macOS refuses it (-10004) when the caller has no Automation consent
  # for Loom Dev, which is the usual case inside a Loom worker; say how to quit instead.
  if ! err=$(osascript -e "tell application id \"$BUNDLE_ID\" to quit" 2>&1); then
    echo "dev.sh: macOS refused the quit request ($err)." >&2
    echo "  Quit it with Cmd+Q in the \"$APP_NAME\" window, or from an agent:" >&2
    echo "  cua-driver hotkey {keys:[\"cmd\",\"q\"], pid:$pid} (runs Loom Dev > Quit Loom Dev)." >&2
    return 1
  fi
  for i in $(seq 1 40); do
    kill -0 "$pid" 2>/dev/null || { echo "dev.sh: dev instance (pid $pid) quit."; return 0; }
    sleep 0.5
  done
  echo "dev.sh: dev instance (pid $pid) did not quit in 20 s. Quit \"$APP_NAME\" from its menu." >&2
  return 1
}

. scripts/env.sh
APP="$CARGO_TARGET_DIR/$APP_NAME.app"

cargo_build() {
  if [ "$profile" = release ]; then
    cargo build --release -p loom-app --features tooling -p loomctl
  else
    cargo build -p loom-app -p loomctl
  fi
}

case "$action" in
  status) status; exit 0 ;;
  quit) quit_dev; exit $? ;;
  relaunch)
    case "$wait_pid" in ''|*[!0-9]*) echo "dev.sh: --relaunch needs a pid (--relaunch=1234)." >&2; exit 2 ;; esac
    # Wait for the old instance to exit, so it has let go of hub.lock.
    for i in $(seq 1 240); do kill -0 "$wait_pid" 2>/dev/null || break; sleep 0.25; done
    if kill -0 "$wait_pid" 2>/dev/null; then
      echo "dev.sh: pid $wait_pid did not exit in 60 s; not relaunching." >&2
      exit 1
    fi
    [ -d "$APP" ] || { echo "dev.sh: no staged $APP; run with --stage first." >&2; exit 1; }
    build=0 ;;
esac

if [ "$action" = launch ] && pid=$(dev_pid); then
  if [ "$restart" = 1 ]; then
    quit_dev
  else
    echo "dev.sh: a dev instance already runs (pid $pid). Use --restart or --quit." >&2
    exit 1
  fi
fi

launch() {
  mkdir -p "$DEV_HOME"
  # --env as well as LSEnvironment: belt and braces, since `open` is what keeps the caller's
  # environment (a Loom worker's LOOM_* variables) out of the app.
  open -n "$APP" --env "LOOM_HOME=$BUNDLE_HOME" --env "LOOM_TITLE=$APP_NAME"

  for i in $(seq 1 60); do
    if pid=$(dev_pid); then
      echo "dev.sh: $APP_NAME is up."
      status
      exit 0
    fi
    sleep 0.5
  done
  echo "dev.sh: $APP_NAME did not take $DEV_HOME/hub.lock in 30 s. Check Console for $EXE." >&2
  exit 1
}
[ "$action" = relaunch ] && launch

if [ "$build" = 1 ]; then
  cargo_build
fi
BIN="$CARGO_TARGET_DIR/$profile"
[ -x "$BIN/loom" ] && [ -x "$BIN/loomctl" ] || { echo "dev.sh: no $profile binaries in $BIN; run without --no-build." >&2; exit 1; }

VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')
STAGE="$APP.staging"
rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"
cp "$BIN/loom" "$STAGE/Contents/MacOS/$EXE"
cp "$BIN/loomctl" "$STAGE/Contents/MacOS/loomctl"
# Loom Dev's own icon (scripts/make_icon.py --dev: the L on an orange tile above a DEV badge), so
# the Dock, the app switcher and Finder never show it as the installed Loom. Drawn again when
# make_icon.py changes, as bundle.sh does for Loom.icns (with the same --small master for 16 and 32 px).
if [ ! -f assets/LoomDev.icns ] || [ scripts/make_icon.py -nt assets/LoomDev.icns ]; then
  ICONSET="$LOOM_BUILD_ROOT/icon-dev.iconset"
  rm -rf "$ICONSET"; mkdir -p "$ICONSET"
  python3 scripts/make_icon.py --dev "$LOOM_BUILD_ROOT/icon-dev-1024.png"
  python3 scripts/make_icon.py --dev --small "$LOOM_BUILD_ROOT/icon-dev-small-1024.png"
  for s in 16 32 128 256 512; do
    for scale in 1 2; do
      px=$((s*scale)); [ $scale = 2 ] && name="icon_${s}x${s}@2x" || name="icon_${s}x${s}"
      [ $px -le 32 ] && src="$LOOM_BUILD_ROOT/icon-dev-small-1024.png" || src="$LOOM_BUILD_ROOT/icon-dev-1024.png"
      sips -z $px $px "$src" --out "$ICONSET/$name.png" >/dev/null
    done
  done
  iconutil -c icns "$ICONSET" -o assets/LoomDev.icns
fi
cp assets/LoomDev.icns "$STAGE/Contents/Resources/LoomDev.icns"
xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
cat > "$STAGE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>$EXE</string>
  <key>CFBundleIconFile</key><string>LoomDev</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION-dev</string>
  <key>CFBundleVersion</key><string>$(git rev-list --count HEAD 2>/dev/null || echo 1)</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>LSEnvironment</key>
  <dict>
    <key>LOOM_HOME</key><string>$(xml "$BUNDLE_HOME")</string>
    <key>LOOM_TITLE</key><string>$APP_NAME</string>
  </dict>
  <key>LOOM_DEV_REPO</key><string>$(xml "$PWD")</string>
  <key>LOOM_DEV_TARGET</key><string>$(xml "$CARGO_TARGET_DIR")</string>
  <key>LOOM_DEV_PATH</key><string>$(xml "$PATH")</string>
  <key>NSHumanReadableCopyright</key><string>Dev build of $(xml "$(git rev-parse --short HEAD 2>/dev/null || echo unknown)") from $(xml "$PWD").</string>
</dict>
</plist>
PLIST
. scripts/sign.sh
loom_sign "$STAGE/Contents/MacOS/loomctl" "$STAGE"
rm -rf "$APP"
mv "$STAGE" "$APP"
# Make LaunchServices read the new Info.plist (it caches LSEnvironment per path).
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" >/dev/null 2>&1 || true

if [ "$action" = stage ]; then
  echo "dev.sh: staged $APP."
  exit 0
fi
launch
