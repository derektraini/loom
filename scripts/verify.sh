#!/bin/sh
# scripts/verify.sh [mN|all]: PASS / FAIL / BLOCKED / DEFERRED per check, with causes.
# LOOM_REAL=1 also runs the real-CLI checks (haiku, low effort, capped budget).
set -e
cd "$(dirname "$0")/.."
. scripts/env.sh
exec python3 scripts/verify.py "${1:-all}"
