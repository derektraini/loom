#!/bin/bash
# Build Loom.app into $LOOM_BUILD_ROOT, signed with scripts/sign.sh (a stable identity when the
# keychain has one, so macOS permissions survive rebuilds).
#   scripts/bundle.sh            # release build with Rune's headless tooling, then bundle
#   scripts/bundle.sh --no-build # bundle whatever release binaries exist
# Nothing is installed: the bundle is a plain folder you can run in place or copy to /Applications.
#
# scripts/dev.sh reuses this for the side-by-side "Loom Dev" bundle through:
#   LOOM_BUNDLE_NAME  (default Loom)          the .app name and the name macOS shows
#   LOOM_BUNDLE_ID    (default dev.loom.app)  a different id keeps permissions and Dock apart
#   LOOM_BUNDLE_ENV   ("K=V;K=V")             LSEnvironment, applied when opened from Finder
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/env.sh
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')
[ "${1:-}" = "--no-build" ] || cargo build --release -p loom-app --features tooling -p loomctl
NAME="${LOOM_BUNDLE_NAME:-Loom}"
BUNDLE_ID="${LOOM_BUNDLE_ID:-dev.loom.app}"
APP="$LOOM_BUILD_ROOT/$NAME.app"
STAGE="$LOOM_BUILD_ROOT/$NAME.app.staging"
LSENV=""
IFS=';' read -ra _kvs <<<"${LOOM_BUNDLE_ENV:-}"
for kv in ${_kvs[@]+"${_kvs[@]}"}; do
  [ -n "$kv" ] && LSENV="$LSENV<key>${kv%%=*}</key><string>${kv#*=}</string>"
done
rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"
cp "$CARGO_TARGET_DIR/release/loom" "$STAGE/Contents/MacOS/loom"
cp "$CARGO_TARGET_DIR/release/loomctl" "$STAGE/Contents/MacOS/loomctl"

# Icon: drawn by scripts/make_icon.py, converted with macOS's own sips + iconutil.
ICONSET="$LOOM_BUILD_ROOT/icon.iconset"
if [ ! -f assets/Loom.icns ] || [ scripts/make_icon.py -nt assets/Loom.icns ]; then
  rm -rf "$ICONSET"; mkdir -p "$ICONSET" assets
  python3 scripts/make_icon.py "$LOOM_BUILD_ROOT/icon-1024.png"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$LOOM_BUILD_ROOT/icon-1024.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) "$LOOM_BUILD_ROOT/icon-1024.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o assets/Loom.icns
fi
cp assets/Loom.icns "$STAGE/Contents/Resources/Loom.icns"

cat > "$STAGE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>LSEnvironment</key><dict>$LSENV</dict>
  <key>CFBundleExecutable</key><string>loom</string>
  <key>CFBundleIconFile</key><string>Loom</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$(git rev-list --count HEAD 2>/dev/null || echo 1)</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSHumanReadableCopyright</key><string>Local build. Loom drives your own signed-in claude and pi CLIs.</string>
</dict>
</plist>
PLIST
scripts/sign.sh "$STAGE" >&2
rm -rf "$APP"
mv "$STAGE" "$APP"
echo "$APP"
