#!/bin/bash
# scripts/phase2.sh N "note": run verify pN (with its real-CLI checks), and if nothing FAILs,
# record the row in STATUS.md, commit, and tag pN. BLOCKED/DEFERRED checks do not stop the tag;
# they are listed in the scorecard with their causes. The phase-2 twin of scripts/milestone.sh.
set -u
cd "$(dirname "$0")/.."
N="$1"; NOTE="${2:-}"
LOG="${TMPDIR:-/tmp}/loom-verify-p$N.log"
LOOM_REAL="${LOOM_REAL:-1}" scripts/verify.sh "p$N" > "$LOG" 2>&1
CODE=$?
tail -3 "$LOG"
python3 scripts/phase2_status.py "$N" "$CODE" "$NOTE"
[ $CODE -eq 0 ] || { echo "p$N: verify has failures; not tagging"; grep -E "^FAIL" -A2 "$LOG" | head -40; exit 1; }
git add -A
git commit -q -m "P$N: verify green

$(tail -1 "$LOG")
$NOTE

Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
git tag -f "p$N" >/dev/null
echo "p$N tagged at $(git rev-parse --short HEAD)"
