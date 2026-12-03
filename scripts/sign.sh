#!/bin/bash
# Sign a .app bundle with a stable identity, so macOS keeps its permissions across rebuilds.
#   scripts/sign.sh path/to/Loom.app
#
# macOS ties TCC grants (notifications, removable volumes, automation) to the signature's
# designated requirement. An ad-hoc signature ("-") changes with every build, so each rebuild
# looked like a new app and asked again. A real identity keeps the requirement stable.
#
# Uses the first valid, unrevoked "Apple Development:" identity in the keychain
# (`security find-identity -v -p codesigning` lists only valid ones). Set LOOM_SIGN_IDENTITY to
# choose another. Falls back to ad-hoc with a warning only when no identity exists.
set -euo pipefail
APP="${1:?usage: scripts/sign.sh path/to/App.app}"
[ -d "$APP" ] || { echo "why=no bundle at $APP" >&2; exit 1; }

identity="${LOOM_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  # Lines look like:  1) 0123ABCD... "Apple Development: Name (TEAMID)"
  identity=$(security find-identity -v -p codesigning 2>/dev/null \
    | sed -nE 's/^ *[0-9]+\) ([0-9A-F]{40}) "Apple Development: .*"$/\1/p' | head -n1 || true)
fi
if [ -z "$identity" ]; then
  echo "warning: no Apple Development identity in the keychain; signing ad-hoc." >&2
  echo "warning: macOS will ask for notification and folder permissions again after each rebuild." >&2
  identity="-"
fi

# Inner executables first, then the bundle (no --deep: it signs nested code with the wrong options).
for bin in "$APP"/Contents/MacOS/*; do
  [ "$(basename "$bin")" = "$(defaults read "$APP/Contents/Info" CFBundleExecutable 2>/dev/null || echo loom)" ] && continue
  codesign --force --timestamp=none --sign "$identity" "$bin"
done
codesign --force --timestamp=none --sign "$identity" "$APP"
codesign --verify --strict "$APP"
if [ "$identity" = "-" ]; then echo "signed=ad-hoc"; else echo "signed=$identity"; fi
