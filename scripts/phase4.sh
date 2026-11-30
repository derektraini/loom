#!/bin/bash
# scripts/phase4.sh N "note": run verify rN (with its real-CLI checks), and if nothing FAILs,
# record the row in STATUS.md, commit, and tag rN. BLOCKED/DEFERRED checks do not stop the tag;
# they are listed in the scorecard with their causes. The phase-4 twin of scripts/phase3.sh.
set -u
cd "$(dirname "$0")/.."
N="$1"; NOTE="${2:-}"
LOG="${TMPDIR:-/tmp}/loom-verify-r$N.log"
LOOM_REAL="${LOOM_REAL:-1}" scripts/verify.sh "r$N" > "$LOG" 2>&1
CODE=$?
tail -3 "$LOG"
python3 scripts/phase4_status.py "$N" "$CODE" "$NOTE"
[ $CODE -eq 0 ] || { echo "r$N: verify has failures; not tagging"; grep -E "^FAIL" -A2 "$LOG" | head -40; exit 1; }
git add -A
git commit -q -m "R$N: verify green

$(tail -1 "$LOG")
$NOTE

Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
git tag -f "r$N" >/dev/null
echo "r$N tagged at $(git rev-parse --short HEAD)"
