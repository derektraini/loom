#!/bin/bash
# Build Loom.app into $LOOM_BUILD_ROOT (the external drive), ad-hoc signed.
#   scripts/bundle.sh            # release build with Rune's headless tooling, then bundle
#   scripts/bundle.sh --no-build # bundle whatever release binaries exist
# Nothing is installed: the bundle is a plain folder you can run in place or copy to /Applications.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/env.sh
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')
[ "${1:-}" = "--no-build" ] || cargo build --release -p loom-app --features tooling -p loomctl
APP="$LOOM_BUILD_ROOT/Loom.app"
STAGE="$LOOM_BUILD_ROOT/Loom.app.staging"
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
  <key>NSHumanReadableCopyright</key><string>Local build. Loom drives your own signed-in claude and pi CLIs.</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$STAGE/Contents/MacOS/loomctl" >/dev/null 2>&1
codesign --force --sign - "$STAGE" >/dev/null 2>&1
rm -rf "$APP"
mv "$STAGE" "$APP"
echo "$APP"
