#!/bin/bash
# scripts/windowed_shot.sh BINARY SCENE OUT.png [WIDTHxHEIGHT] [light|dark]
#
# Start a Loom binary in a REAL window on a fixture scene, size the window, capture that window
# (a window capture through the macOS window server, not a headless render), and quit it.
# Needs a logged-in desktop session with Accessibility and Screen Recording granted to the
# caller, and the agent-desktop CLI on PATH; that is why scripts/verify.sh never runs it and
# the *.windowed checks only confirm the recorded files exist.
#
# The display this was recorded on is 1280x720, so the tallest window is 1280x690: the
# "standard" shot is 1280x690 and the narrow one 900x600.
#
# LOOM_SHOT_HOOK: a shell command run while the window is up, after it is sized (hover
# something, press a key); it sees LOOM_SHOT_PID.
set -u
BIN="$1"; SCENE="$2"; OUT="$3"; SIZE="${4:-1280x690}"; THEME="${5:-}"
W="${SIZE%x*}"; H="${SIZE#*x}"
mkdir -p "$(dirname "$OUT")"
ARGS=(--scene "$SCENE")
[ -n "$THEME" ] && ARGS+=(--theme "$THEME")
"$BIN" "${ARGS[@]}" >/dev/null 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null || true' EXIT
for _ in $(seq 1 40); do
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $PID) to count windows" 2>/dev/null | grep -q '^[1-9]' && break
  sleep 0.25
done
sleep "${LOOM_SHOT_BOOT:-2}"   # the window exists before its first frame is drawn
osascript -e "tell application \"System Events\" to tell (first process whose unix id is $PID) to tell window 1
set position to {0, 30}
set size to {$W, $H}
end tell" >/dev/null || { echo "could not size the window of $SCENE (is the scene name right?)" >&2; exit 1; }
sleep "${LOOM_SHOT_SETTLE:-2}"
if [ -n "${LOOM_SHOT_HOOK:-}" ]; then
  LOOM_SHOT_PID=$PID bash -c "$LOOM_SHOT_HOOK"
fi
# The process can own more than one window-server window (a 30 pt titlebar strip among them):
# take its largest. A capture taken before the window server has the frame comes back as a
# blank 500x500 tile, so a wrong-sized capture is retried, then reported.
TMP="$(mktemp -d)"
PW=0; PH=0
for attempt in 1 2 3 4; do
  WID=$(agent-desktop list-windows 2>/dev/null | python3 -c "
import json, sys
ws = [w for w in json.load(sys.stdin)['data'] if w['pid'] == $PID]
print(max(ws, key=lambda w: w['bounds']['width'] * w['bounds']['height'])['id'] if ws else '')")
  SHOT="$TMP/shot-$attempt.png"
  [ -n "$WID" ] && agent-desktop screenshot --window-id "$WID" "$SHOT" >/dev/null 2>&1
  if [ -s "$SHOT" ]; then
    PW=$(sips -g pixelWidth "$SHOT" | awk '/pixelWidth/ {print $2}'); PH=$(sips -g pixelHeight "$SHOT" | awk '/pixelHeight/ {print $2}')
    if [ "$PW" -ge "$W" ] && [ "$PH" -ge "$H" ]; then
      mv -f "$SHOT" "$OUT"
      echo "${PW}x${PH} $OUT"
      exit 0
    fi
  fi
  sleep 1
done
echo "no usable capture of $SCENE (last was ${PW}x${PH})" >&2
exit 1
