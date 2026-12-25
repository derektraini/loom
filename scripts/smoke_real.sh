#!/bin/bash
# Real-CLI checks, one per invocation: scripts/smoke_real.sh r3
# (R1-R10 are the plan's. R11-R16 belong to phase 2 (R12, R17, R18 and R20 checked claude,
# and R19 the removed fan-out). Every check runs on pi. R22-R25 check question
# cards, decision cards, the coordinator's plan and a thread's task list. R26 checks the coordinator's
# generative UI with the smoke_openui battery, one fresh home per prompt. R27-R30 are the Pi-only rollout gate on a real
# pi: the tool gate, a question card, and an outbox deliverable.
# R31 verifies real-model thread-to-thread `loom-report` messages delivery between two live pi
# threads; R32 is an opt-in multi-turn soak check (`LOOM_SOAK_TURNS`, default 4).)
# Driven through loomctl (no window). Spends plan usage: haiku, low effort, --max-budget-usd 0.25
# per call, throwaway home and repository under $LOOM_BUILD_ROOT/scratch/smoke-real.
# The last line is the verdict: PASS / FAIL / BLOCKED <detail>.
set -u
cd "$(dirname "$0")/.."
. scripts/env.sh
unset LOOM_PI_BIN LOOM_HOME
LOOMCTL="$CARGO_TARGET_DIR/debug/loomctl"
[ -x "$LOOMCTL" ] || cargo build --quiet -p loomctl || { echo "FAIL loomctl did not build"; exit 1; }
case "${1:-}" in
  r1)
    out=$("$LOOMCTL" doctor --json 2>&1); code=$?
    python3 - "$code" <<PY
import json, sys
try:
    probes = json.loads('''$out''')["providers"]
except Exception as e:
    print("FAIL doctor did not print JSON:", e); sys.exit(1)
pi = next((p for p in probes if p["provider"] == "pi"), {})
if not pi.get("path"):
    print("BLOCKED the pi CLI was not found:", "; ".join(pi.get("problems", []))); sys.exit(0)
if pi.get("problems"):
    print("BLOCKED pi is not usable:", "; ".join(pi["problems"])); sys.exit(0)
print(f"PASS pi {pi['version']} at {pi['path']} (via {pi['source']}), signed in")
PY
    ;;
  r8)
    a=$("$LOOMCTL" smoke r8a | tail -1)
    case "$a" in PASS*) ;; *) echo "$a"; exit 1 ;; esac
    sleep 1
    "$LOOMCTL" smoke r8b
    ;;
  r10|r14|r25b|r27|r28|r30|r31|r32)
    # pi is not on PATH on this Mac; the build installs it repo-local (plan R2). A pi on PATH wins.
    if ! command -v pi >/dev/null 2>&1 && [ -x .tools/pi/node_modules/.bin/pi ]; then
      export LOOM_PI_BIN="$PWD/.tools/pi/node_modules/.bin/pi"
    fi
    "$LOOMCTL" smoke "$1"
    ;;
  r2|r3|r4|r5|r6|r7|r9|r11|r13|r15|r16|r22|r23|r24|r25|r26)
    "$LOOMCTL" smoke "$1"
    ;;
  *)
    echo "usage: scripts/smoke_real.sh r1..r32 (not r12, r17-r20)"; exit 2 ;;
esac
