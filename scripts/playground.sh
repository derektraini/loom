#!/bin/bash
# Build and launch Loom's standalone UI playground (`loom-playground`) without touching
# ~/Library/Application Support/Loom, hub.lock, or running Loom.app.
#
#   scripts/playground.sh                         # build and launch directly into the storybook
#   scripts/playground.sh components-log-card     # deep-link straight to a story slug or scene name
#   scripts/playground.sh --list                  # print story metadata JSON (--list-stories)
#   scripts/playground.sh --no-build [story]      # run the existing binary without rebuilding
#   scripts/playground.sh --build-only            # build loom-playground and exit
#   scripts/playground.sh --release [story]       # build/run release profile (with tooling feature)
#   scripts/playground.sh [story] -- --snap out.png --theme dark
set -euo pipefail
cd "$(dirname "$0")/.."

profile=debug
build=1
build_only=0
list_stories=0
story=""
extra_args=()

while [ $# -gt 0 ]; do
  case "$1" in
    --no-build) build=0 ;;
    --release) profile=release ;;
    --build-only) build_only=1 ;;
    --list|--list-stories) list_stories=1 ;;
    -h|--help)
      sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --)
      shift
      while [ $# -gt 0 ]; do
        extra_args+=("$1")
        shift
      done
      break
      ;;
    --playground|--variant|--theme|--snap|--tree|--size|--stage|--scale|--at|--out|--prefer)
      extra_args+=("$1")
      if [ $# -ge 2 ] && [[ "$2" != --* ]]; then
        extra_args+=("$2")
        shift
      fi
      ;;
    -*)
      extra_args+=("$1")
      ;;
    *)
      if [ -z "$story" ]; then
        story="$1"
      else
        extra_args+=("$1")
      fi
      ;;
  esac
  shift
done

. scripts/env.sh

if [ "$build" = 1 ]; then
  if [ "$profile" = release ]; then
    cargo build --release -p loom-playground --features tooling
  else
    cargo build -p loom-playground
  fi
fi

BIN="$CARGO_TARGET_DIR/$profile/loom-playground"
if [ ! -x "$BIN" ]; then
  echo "playground.sh: missing $profile binary at $BIN; run without --no-build." >&2
  exit 1
fi

if [ "$build_only" = 1 ]; then
  echo "$BIN"
  exit 0
fi

if [ "$list_stories" = 1 ]; then
  exec "$BIN" --list-stories
fi

has_playground_flag=0
for arg in "${extra_args[@]+"${extra_args[@]}"}"; do
  if [ "$arg" = "--playground" ]; then
    has_playground_flag=1
    break
  fi
done

launch_args=()
if [ -n "$story" ] && [ "$has_playground_flag" = 0 ]; then
  launch_args+=(--playground "$story")
elif [ "$has_playground_flag" = 0 ]; then
  launch_args+=(--playground)
fi
if [ ${#extra_args[@]} -gt 0 ]; then
  launch_args+=("${extra_args[@]}")
fi

exec "$BIN" "${launch_args[@]}"
