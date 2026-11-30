#!/bin/bash
# Real-CLI checks, one per invocation: scripts/smoke_real.sh r3
# (R1-R10 are the plan's; R11-R16 belong to phase 2; R17 onward to phase 3.)
# Driven through loomctl (no window). Spends plan usage: haiku, low effort, --max-budget-usd 0.25
# per call, throwaway home and repository under $LOOM_BUILD_ROOT/scratch/smoke-real.
# The last line is the verdict: PASS / FAIL / BLOCKED <detail>.
set -u
cd "$(dirname "$0")/.."
. scripts/env.sh
unset LOOM_CLAUDE_BIN LOOM_HOME
LOOMCTL="$CARGO_TARGET_DIR/debug/loomctl"
[ -x "$LOOMCTL" ] || cargo build --quiet -p loomctl || { echo "FAIL loomctl did not build"; exit 1; }
case "${1:-}" in
  r1)
    out=$("$LOOMCTL" doctor --json 2>&1); code=$?
    python3 - "$code" <<PY
import json, sys
code = int(sys.argv[1])
try:
    probes = json.loads('''$out''')
except Exception as e:
    print("FAIL doctor did not print JSON:", e); sys.exit(1)
c = next(p for p in probes if p["provider"] == "claude")
pi = next((p for p in probes if p["provider"] == "pi"), {})
if not c.get("path"):
    print("BLOCKED the claude CLI was not found:", "; ".join(c.get("problems", []))); sys.exit(0)
if c.get("problems"):
    print("BLOCKED claude is not usable:", "; ".join(c["problems"])); sys.exit(0)
print(f"PASS claude {c['version']} at {c['path']} (via {c['source']}), signed in; pi {'found at ' + str(pi.get('path')) if pi.get('path') else 'absent (' + '; '.join(pi.get('problems', [])) + ')'}")
PY
    ;;
  r8)
    a=$("$LOOMCTL" smoke r8a | tail -1)
    case "$a" in PASS*) ;; *) echo "$a"; exit 1 ;; esac
    sleep 1
    "$LOOMCTL" smoke r8b
    ;;
  r10|r14|r17|r18|r20|r21)
    # pi is not on PATH on this Mac; the build installs it repo-local (plan R2). A pi on PATH wins.
    if ! command -v pi >/dev/null 2>&1 && [ -x .tools/pi/node_modules/.bin/pi ]; then
      export LOOM_PI_BIN="$PWD/.tools/pi/node_modules/.bin/pi"
    fi
    "$LOOMCTL" smoke "$1"
    ;;
  r2|r3|r4|r5|r6|r7|r9|r11|r12|r13|r15|r16)
    "$LOOMCTL" smoke "$1"
    ;;
  *)
    echo "usage: scripts/smoke_real.sh r1..r18, r20, r21"; exit 2 ;;
esac
