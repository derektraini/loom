#!/bin/bash
# scripts/phase3.sh N "note": run verify qN (with its real-CLI checks), and if nothing FAILs,
# record the row in STATUS.md, commit, and tag qN. BLOCKED/DEFERRED checks do not stop the tag;
# they are listed in the scorecard with their causes. The phase-3 twin of scripts/phase2.sh.
set -u
cd "$(dirname "$0")/.."
N="$1"; NOTE="${2:-}"
LOG="${TMPDIR:-/tmp}/loom-verify-q$N.log"
LOOM_REAL="${LOOM_REAL:-1}" scripts/verify.sh "q$N" > "$LOG" 2>&1
CODE=$?
tail -3 "$LOG"
python3 scripts/phase3_status.py "$N" "$CODE" "$NOTE"
[ $CODE -eq 0 ] || { echo "q$N: verify has failures; not tagging"; grep -E "^FAIL" -A2 "$LOG" | head -40; exit 1; }
git add -A
git commit -q -m "Q$N: verify green

$(tail -1 "$LOG")
$NOTE

Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
git tag -f "q$N" >/dev/null
echo "q$N tagged at $(git rev-parse --short HEAD)"
