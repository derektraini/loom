#!/bin/sh
# scripts/verify.sh [mN|pN|qN|rN|all]: PASS / FAIL / BLOCKED / DEFERRED per check, with causes.
# LOOM_REAL=1 also runs the real-CLI checks (haiku, low effort, capped budget).
set -e
cd "$(dirname "$0")/.."
. scripts/env.sh
if [ $# -eq 0 ]; then
  exec python3 scripts/verify.py all
else
  exec python3 scripts/verify.py "$@"
fi
