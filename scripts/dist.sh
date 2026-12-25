#!/bin/bash
# Package Loom for other Macs: a signed disk image with Loom.app and a link to /Applications.
#   scripts/dist.sh                       # release build, bundle, disk image
#   scripts/dist.sh --no-build            # use the Loom.app scripts/bundle.sh last made
#   scripts/dist.sh --no-notarize         # skip Developer ID notarization (sign via scripts/sign.sh)
#   scripts/dist.sh --require-notarized   # fail unless the image is notarized and stapled
# Writes $LOOM_BUILD_ROOT/dist/Loom-<version>.dmg and its .sha256. Never installs, never uploads.
#
# Notarization needs two things this script cannot make for you:
#   1. A "Developer ID Application" certificate in the keychain (an Apple Developer Program
#      membership; Apple Development certificates cannot be notarized). Or set
#      LOOM_DIST_IDENTITY to its SHA-1 or name.
#   2. A notarytool keychain profile, made once:
#        xcrun notarytool store-credentials loom --apple-id <you@example.com> --team-id <TEAMID>
#      Or set LOOM_NOTARY_PROFILE to another profile name.
# With both, the app is re-signed with the hardened runtime and a secure timestamp, the image is
# submitted to Apple, stapled and checked by Gatekeeper. Without them, the image is signed as
# scripts/sign.sh signs (Gatekeeper then asks once: System Settings > Privacy & Security > Open Anyway (macOS 15+) or right-click > Open (macOS 13-14)), and this script says why.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/env.sh
. scripts/sign.sh

BUILD=1 REQUIRE=0 NO_NOTARIZE=0
for a in "$@"; do
  case "$a" in
    --no-build) BUILD=0 ;;
    --no-notarize) NO_NOTARIZE=1 ;;
    --require-notarized) REQUIRE=1 ;;
    -h|--help) sed -n '2,19p' "$0"; exit 0 ;;
    *) echo "usage: scripts/dist.sh [--no-build] [--no-notarize] [--require-notarized]" >&2; exit 2 ;;
  esac
done

if [ "$NO_NOTARIZE" = 1 ] && [ "$REQUIRE" = 1 ]; then
  echo "error: --no-notarize and --require-notarized cannot be used together" >&2
  exit 2
fi

VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"(.*)".*/\1/')
APP="$LOOM_BUILD_ROOT/Loom.app"
OUT="$LOOM_BUILD_ROOT/dist"
DMG="$OUT/Loom-$VERSION.dmg"

if [ "$BUILD" = 1 ]; then
  LOOM_BUILD_CHANNEL=release scripts/bundle.sh >/dev/null
elif [ ! -d "$APP" ]; then
  echo "why=no Loom.app at $APP"; echo "fix=run scripts/bundle.sh, or drop --no-build"; exit 1
fi

# Which identity, and can it notarize?
dev_id="${LOOM_DIST_IDENTITY:-}"
if [ "$NO_NOTARIZE" = 0 ] && [ -z "$dev_id" ]; then
  dev_id="$(security find-identity -v -p codesigning 2>/dev/null | grep '"Developer ID Application:' | grep -v 'CSSMERR_' | head -1 | awk '{print $2}' || true)"
fi
profile="${LOOM_NOTARY_PROFILE:-loom}"
notarize=0 why=""
if [ "$NO_NOTARIZE" = 1 ]; then
  why="notarization skipped (--no-notarize)"
elif [ -z "$dev_id" ]; then
  why="no Developer ID Application certificate in the keychain (Apple Development certificates cannot be notarized)"
elif ! xcrun notarytool history --keychain-profile "$profile" >/dev/null 2>&1; then
  why="no notarytool keychain profile \"$profile\" (make one with: xcrun notarytool store-credentials $profile --apple-id <you> --team-id <TEAMID>)"
else
  notarize=1
fi

# A copy to sign and package, so the Loom.app you run stays as bundle.sh made it.
STAGE="$OUT/stage"
rm -rf "$STAGE" && mkdir -p "$STAGE"
ditto "$APP" "$STAGE/Loom.app"
if [ "$notarize" = 1 ]; then
  # Inside out: the helper, then the app. Hardened runtime and a secure timestamp are what Apple's
  # notary service requires.
  for p in "$STAGE/Loom.app/Contents/MacOS/loomctl" "$STAGE/Loom.app"; do
    codesign --force --options runtime --timestamp --sign "$dev_id" "$p"
  done
  codesign --verify --strict --deep "$STAGE/Loom.app"
fi
ln -s /Applications "$STAGE/Applications"

rm -f "$DMG"
# Set the size: hdiutil can size the image too small for the app and stop with "No space left on
# device". Free space compresses away in the UDZO image, so the headroom adds almost nothing.
size_mb=$(( $(du -sm "$STAGE" | cut -f1) * 3 / 2 + 32 ))
hdiutil create -quiet -volname "Loom $VERSION" -srcfolder "$STAGE" -ov -fs APFS -size "${size_mb}m" -format UDZO "$DMG"
if [ "$notarize" = 1 ]; then
  codesign --force --timestamp --sign "$dev_id" "$DMG"
  echo "notarize: submitting $DMG (this takes a few minutes)" >&2
  xcrun notarytool submit "$DMG" --keychain-profile "$profile" --wait
  xcrun stapler staple "$DMG"
  spctl --assess --type open --context context:primary-signature -v "$DMG"
  verdict="notarized and stapled"
else
  loom_sign "$DMG"
  verdict="not notarized: $why"
fi
rm -rf "$STAGE"
(cd "$OUT" && shasum -a 256 "$(basename "$DMG")" > "$(basename "$DMG").sha256")

echo "dmg=$DMG"
echo "sha256=$(cut -d' ' -f1 "$DMG.sha256")"
echo "verdict=$verdict"
if [ "$notarize" = 0 ]; then
  echo "why=$why"
  echo "fix=see the comment at the top of scripts/dist.sh; until then users open it with System Settings > Privacy & Security > Open Anyway (macOS 15+) or right-click > Open (macOS 13-14) once"
  [ "$REQUIRE" = 1 ] && exit 1
fi
exit 0
