#!/bin/bash
# Build Loom.app into $LOOM_BUILD_ROOT (<checkout>/target unless set).
#   scripts/bundle.sh            # release build with Rune's headless tooling, then bundle
#   scripts/bundle.sh --no-build # bundle whatever release binaries exist
# Nothing is installed: the bundle is a plain folder you can run in place or copy to /Applications.
# Signed with your Apple Development identity when there is one (scripts/sign.sh), else ad-hoc.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/env.sh
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')
xml_escape() {
  printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}
BUILD_CHANNEL=$(xml_escape "${LOOM_BUILD_CHANNEL:-tot}")
BUILD_SHA=$(xml_escape "$(git rev-parse --short=7 HEAD 2>/dev/null || true)")
BUILD_BRANCH=$(xml_escape "$(git rev-parse --abbrev-ref HEAD 2>/dev/null || true)")
if [ -n "$(git status --porcelain 2>/dev/null || true)" ]; then
  BUILD_DIRTY="true"
else
  BUILD_DIRTY="false"
fi
# Build loom-app and loomctl separately so Cargo does not unify loom-core's `doc-extract` feature
# onto loomctl.
[ "${1:-}" = "--no-build" ] || { cargo build --release -p loom-app --features tooling && cargo build --release -p loomctl; }
APP="$LOOM_BUILD_ROOT/Loom.app"
STAGE="$LOOM_BUILD_ROOT/Loom.app.staging"
rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"
cp "$CARGO_TARGET_DIR/release/loom" "$STAGE/Contents/MacOS/loom"
cp "$CARGO_TARGET_DIR/release/loomctl" "$STAGE/Contents/MacOS/loomctl"

# Icon: drawn by scripts/make_icon.py, converted with macOS's own sips + iconutil. The 16 and 32 px
# slots come from the --small master (a 2 x 2 weave), so the crossings stay visible that small.
ICONSET="$LOOM_BUILD_ROOT/icon.iconset"
if [ ! -f assets/Loom.icns ] || [ scripts/make_icon.py -nt assets/Loom.icns ]; then
  rm -rf "$ICONSET"; mkdir -p "$ICONSET" assets
  python3 scripts/make_icon.py "$LOOM_BUILD_ROOT/icon-1024.png"
  python3 scripts/make_icon.py --small "$LOOM_BUILD_ROOT/icon-small-1024.png"
  for s in 16 32 128 256 512; do
    for scale in 1 2; do
      px=$((s*scale)); [ $scale = 2 ] && name="icon_${s}x${s}@2x" || name="icon_${s}x${s}"
      [ $px -le 32 ] && src="$LOOM_BUILD_ROOT/icon-small-1024.png" || src="$LOOM_BUILD_ROOT/icon-1024.png"
      sips -z $px $px "$src" --out "$ICONSET/$name.png" >/dev/null
    done
  done
  iconutil -c icns "$ICONSET" -o assets/Loom.icns
fi
cp assets/Loom.icns "$STAGE/Contents/Resources/Loom.icns"

cat > "$STAGE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Loom</string>
  <key>CFBundleDisplayName</key><string>Loom</string>
  <key>CFBundleIdentifier</key><string>dev.loom.app</string>
  <key>CFBundleExecutable</key><string>loom</string>
  <key>CFBundleIconFile</key><string>Loom</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$(git rev-list --count HEAD 2>/dev/null || echo 1)</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSHumanReadableCopyright</key><string>Local build. Loom drives your own signed-in pi CLI.</string>
  <key>LOOM_BUILD_CHANNEL</key><string>$BUILD_CHANNEL</string>
  <key>LOOM_BUILD_SHA</key><string>$BUILD_SHA</string>
  <key>LOOM_BUILD_BRANCH</key><string>$BUILD_BRANCH</string>
  <key>LOOM_BUILD_DIRTY</key><$BUILD_DIRTY/>
</dict>
</plist>
PLIST
. scripts/sign.sh
loom_sign "$STAGE/Contents/MacOS/loomctl" "$STAGE"
rm -rf "$APP"
mv "$STAGE" "$APP"
echo "$APP"
