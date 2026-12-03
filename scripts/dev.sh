#!/bin/bash
# The side-by-side "Loom Dev" app: build this checkout and run it next to the installed Loom
# without ever touching it or its data.
#   scripts/dev.sh start    build, bundle "Loom Dev.app", launch it (stops a running Loom Dev first)
#   scripts/dev.sh stop     quit the running Loom Dev
#   scripts/dev.sh status   is it running, and who holds its hub lock
#
# Data lives in LOOM_DEV_HOME (default ~/Library/Application Support/Loom Dev), never in Loom's
# own folder; the window says "Loom Dev" (LOOM_TITLE). The bundle has its own id
# (dev.loom.app.dev) so macOS keeps its permissions and Dock icon apart from /Applications/Loom.app.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/env.sh

PROD_HOME="$HOME/Library/Application Support/Loom"
DEV_HOME="${LOOM_DEV_HOME:-$HOME/Library/Application Support/Loom Dev}"
NAME="Loom Dev"
APP="$LOOM_BUILD_ROOT/$NAME.app"
PIDFILE="$DEV_HOME/run/dev.pid"

refuse() { echo "why=$1" >&2; echo "fix=$2" >&2; exit 1; }

# Never point a dev run at the installed app's data or bundle.
real() { python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1"; }
[ "$(real "$DEV_HOME")" != "$(real "$PROD_HOME")" ] || refuse "LOOM_DEV_HOME is Loom's own data folder" "unset LOOM_DEV_HOME or point it elsewhere"
case "$(real "$APP")" in
  /Applications/*) refuse "the dev bundle would land in /Applications" "set LOOM_BUILD_ROOT to a build folder" ;;
esac

# Is a hub holding $DEV_HOME/hub.lock? (flock, the same lock every hub takes.)
lock_holder() {
  python3 - "$DEV_HOME/hub.lock" <<'PY'
import fcntl, os, sys
p = sys.argv[1]
if not os.path.exists(p):
    print("free"); sys.exit(0)
with open(p, "a") as f:
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fcntl.flock(f, fcntl.LOCK_UN)
        print("free")
    except BlockingIOError:
        print("held")
PY
}

running_pid() {
  [ -f "$PIDFILE" ] || return 1
  local pid; pid=$(cat "$PIDFILE")
  kill -0 "$pid" 2>/dev/null && ps -p "$pid" -o command= | grep -q "$NAME.app" && echo "$pid"
}

stop() {
  local pid
  if pid=$(running_pid); then
    kill -TERM "$pid"
    for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    kill -0 "$pid" 2>/dev/null && kill -KILL "$pid"
    echo "stopped=$pid"
  else
    echo "stopped=none"
  fi
  rm -f "$PIDFILE"
}

case "${1:-status}" in
  start)
    stop >/dev/null
    [ "$(lock_holder)" = "free" ] || refuse "another hub holds $DEV_HOME/hub.lock (a Loom Dev not started by this script, or loomctl)" "quit it, then run scripts/dev.sh start again"
    cargo build --release -p loom-app --features tooling -p loomctl
    LOOM_BUNDLE_NAME="$NAME" LOOM_BUNDLE_ID="dev.loom.app.dev" \
      LOOM_BUNDLE_ENV="LOOM_HOME=$DEV_HOME;LOOM_TITLE=$NAME" \
      scripts/bundle.sh --no-build >/dev/null
    mkdir -p "$DEV_HOME/run"
    LOOM_HOME="$DEV_HOME" LOOM_TITLE="$NAME" nohup "$APP/Contents/MacOS/loom" >"$DEV_HOME/run/dev.log" 2>&1 &
    echo $! >"$PIDFILE"
    echo "started=$!"
    echo "app=$APP"
    echo "home=$DEV_HOME"
    echo "log=$DEV_HOME/run/dev.log"
    ;;
  stop) stop ;;
  status)
    if pid=$(running_pid); then echo "running=$pid"; else echo "running=no"; fi
    echo "hub_lock=$(lock_holder)"
    echo "home=$DEV_HOME"
    ;;
  *) refuse "unknown command ${1}" "scripts/dev.sh start|stop|status" ;;
esac
