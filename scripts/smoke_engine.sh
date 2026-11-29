#!/bin/bash
# Real-CLI smoke for loom-engine, driven through loomctl (no window, no hub).
#
#   LOOM_REAL=1 scripts/smoke_engine.sh                 # every check
#   LOOM_REAL=1 scripts/smoke_engine.sh doctor oneshot  # some checks
#
# Checks: doctor oneshot schema permission interrupt resume   (resume needs permission's session).
# Opt-in because it spends a little plan usage: one `claude` call per check except doctor, each
# with --model haiku --effort low --max-budget-usd 0.25, in a throwaway directory under
# $LOOM_BUILD_ROOT/scratch. Never --bare, never bypassPermissions. Nothing from the environment
# is printed. Output of every check is kept in the scratch directory for inspection.
set -u

if [ "${LOOM_REAL:-0}" != "1" ]; then
  echo "smoke_engine: skipped (set LOOM_REAL=1 to run against the real claude CLI)"
  exit 0
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SAVED_TARGET="${CARGO_TARGET_DIR:-}"
. "$ROOT/scripts/env.sh"
[ -n "$SAVED_TARGET" ] && export CARGO_TARGET_DIR="$SAVED_TARGET"
unset LOOM_CLAUDE_BIN   # the point is the real CLI, not fakeagent

(cd "$ROOT" && cargo build --quiet -p loomctl) || { echo "smoke_engine: build failed"; exit 2; }
LOOMCTL="$CARGO_TARGET_DIR/debug/loomctl"

SCRATCH="${LOOM_SMOKE_DIR:-$LOOM_BUILD_ROOT/scratch/smoke-engine}"
mkdir -p "$SCRATCH/work"
COMMON=(--model haiku --effort low --max-budget-usd 0.25 --cwd "$SCRATCH/work")
SESSION_ID_FILE="$SCRATCH/session-id"

CHECKS=("$@")
[ ${#CHECKS[@]} -eq 0 ] && CHECKS=(doctor oneshot schema permission interrupt resume)
FAILED=0

# verify <check> <output file>: assertions on loomctl's JSON lines.
verify() {
  python3 - "$1" "$2" "$SCRATCH" <<'PY'
import json, os, sys
check, path, scratch = sys.argv[1:4]
raw = open(path).read()
lines = []
for l in raw.splitlines():
    try: lines.append(json.loads(l))
    except Exception: pass
def of(t): return [l for l in lines if isinstance(l, dict) and l.get("type") == t]
def need(cond, msg):
    if not cond:
        print(f"  FAIL {check}: {msg}"); sys.exit(1)
info = []
if check == "doctor":
    probes = json.loads(raw)
    c = next(p for p in probes if p["provider"] == "claude")
    need(c["path"] and not c["problems"], f"claude not usable: {c['problems']}")
    need(tuple(int(x) for x in c["version"].split(".")) >= (2, 1, 280), f"version {c['version']}")
    need(c["signed_in"] is True, "not signed in")
    pi = next(p for p in probes if p["provider"] == "pi")
    info.append(f"claude {c['version']} via {c['source']}; pi: {'found' if pi['path'] else 'absent'}")
else:
    s = lines[-1] if lines else {}
    need(s.get("type") == "summary", "no summary line")
    need(len(of("exited")) == 1, "expected exactly one Exited event")
if check == "oneshot":
    need(s["ok"], f"turn failed: {s['reason']}")
    need(len(of("text_delta")) >= 1, "no text deltas")
    need("PONG" in s["final_text"].upper(), f"final text {s['final_text']!r}")
    u = s["usage"]
    need(u["input"] + u["output"] + u["cache_read"] + u["cache_write"] > 0, "usage is zero")
    need(u["cost_total_usd"] and u["cost_total_usd"] > 0, "no cost reported")
    info.append(f"{len(of('text_delta'))} text deltas, {u['input']}+{u['output']} tokens, ${u['cost_total_usd']:.5f}, context {u['context_window']}")
if check == "schema":
    need(s["ok"], f"turn failed: {s['reason']}")
    need(isinstance(s["structured"], dict) and isinstance(s["structured"].get("say"), str) and s["structured"]["say"], f"structured = {s['structured']!r}")
    need(len(of("structured_delta")) >= 1, "no structured deltas")
    need(not of("tool_started"), "StructuredOutput leaked as a tool call")
    info.append(f"say={s['structured']['say']!r}, {len(of('structured_delta'))} structured deltas")
if check == "permission":
    need(s["ok"] and s["turns"] == 2, f"turns={s.get('turns')} reasons={s.get('reasons')}")
    asked = of("permission_requested")
    need(len(asked) >= 1, "no permission request arrived")
    need(asked[0]["tool"] == "Bash" and asked[0]["session_rule"], f"first request: {asked[0]}")
    need(asked[0]["session_rule"].get("destination") == "session", "session rule must target the session")
    probe = os.path.join(scratch, "work", "probe.txt")
    need(os.path.exists(probe), "probe.txt was not written after allow")
    need(open(probe).read().split() == ["hello-probe", "hello-probe"], f"probe.txt = {open(probe).read()!r}")
    finals = [e["final_text"] for e in of("turn_ended")]
    # The CLI's suggested rule (`echo hello-probe *`) is accepted, but a shell redirect is checked
    # by path as well, so a second prompt here is expected; see SPIKES.md S10.
    info.append(f"S10: allow-for-session response accepted; {len(asked)} prompt(s) over 2 turns")
    info.append(f"brief via --append-system-prompt-file {'followed' if all('LOOMBRIEF' in f for f in finals) else 'not visibly followed'}")
if check == "interrupt":
    need(s["reasons"] and s["reasons"][0]["kind"] == "interrupted", f"reasons={s.get('reasons')}")
    ms = next((l["after_interrupt_ms"] for l in of("loomctl") if "after_interrupt_ms" in l), None)
    need(ms is not None and ms < 5000, f"interrupt took {ms} ms")
    info.append(f"interrupted in {ms} ms; CLI exit code {s['exit_code']}")
if check == "resume":
    need(s["ok"], f"turn failed: {s.get('reasons')}")
    sid = open(os.path.join(scratch, "session-id")).read().strip()
    need(of("session_started")[0]["native_id"] == sid, "resumed a different session id")
    final = of("turn_ended")[-1]["final_text"]
    need("probe.txt" in final, f"context from turn 1 was lost: {final!r}")
    prev = json.loads(open(os.path.join(scratch, "permission.jsonl")).read().splitlines()[-1])["cost_total_usd"]
    info.append(f"cumulative cost {prev:.5f} -> {s['cost_total_usd']:.5f} across the respawn")
print(f"  PASS {check}" + ("".join(f"\n       {i}" for i in info)))
PY
}

run_check() {
  local name="$1" out="$SCRATCH/$1.jsonl"
  echo "== $name"
  case "$name" in
    doctor)
      "$LOOMCTL" doctor --json > "$out" 2> "$SCRATCH/$name.stderr" ;;
    oneshot)
      "$LOOMCTL" oneshot "${COMMON[@]}" "Reply with the single word PONG." > "$out" 2> "$SCRATCH/$name.stderr" ;;
    schema)
      echo '{"type":"object","properties":{"say":{"type":"string"},"actions":{"type":"array","items":{"type":"object"}}},"required":["say","actions"],"additionalProperties":false}' > "$SCRATCH/schema.json"
      echo 'You are a coordinator. Answer the question in the `say` field. `actions` is always [].' > "$SCRATCH/system.md"
      "$LOOMCTL" oneshot "${COMMON[@]}" --schema "$SCRATCH/schema.json" --system "$SCRATCH/system.md" \
        '<event type="user_message">What is 2+2? Answer in one short sentence.</event>' > "$out" 2> "$SCRATCH/$name.stderr" ;;
    permission)
      rm -f "$SCRATCH/work/probe.txt"
      uuidgen | tr 'A-Z' 'a-z' > "$SESSION_ID_FILE"
      echo 'End every reply with the word LOOMBRIEF.' > "$SCRATCH/brief.md"
      printf '%s\n' \
        'Run the shell command `echo hello-probe > probe.txt` using Bash, then reply DONE.' \
        '/wait permission' '/allow-session' '/wait' '/auto-allow' \
        'Run the shell command `echo hello-probe >> probe.txt` using Bash, then reply DONE2.' \
        '/wait' |
        "$LOOMCTL" session "${COMMON[@]}" --session-id "$(cat "$SESSION_ID_FILE")" --permission-mode manual \
          --brief "$SCRATCH/brief.md" --name "loom smoke" > "$out" 2> "$SCRATCH/$name.stderr" ;;
    interrupt)
      printf '%s\n' 'Count from 1 to 600, one number per line, no other text.' '/wait text' '/interrupt' '/wait' |
        "$LOOMCTL" session "${COMMON[@]}" --permission-mode dontAsk > "$out" 2> "$SCRATCH/$name.stderr" ;;
    resume)
      [ -s "$SESSION_ID_FILE" ] || { echo "  FAIL resume: run the permission check first"; FAILED=1; return; }
      printf '%s\n' 'Which file did you write to earlier in this conversation? Reply with just the file name.' |
        "$LOOMCTL" session "${COMMON[@]}" --session-id "$(cat "$SESSION_ID_FILE")" --resume --permission-mode dontAsk > "$out" 2> "$SCRATCH/$name.stderr" ;;
    *)
      echo "  FAIL unknown check $name"; FAILED=1; return ;;
  esac
  local code=$?
  if ! verify "$name" "$out"; then
    FAILED=1
    echo "  loomctl exit code $code; output: $out"
    [ -s "$SCRATCH/$name.stderr" ] && sed 's/^/  stderr: /' "$SCRATCH/$name.stderr" | head -5
  fi
}

for check in "${CHECKS[@]}"; do run_check "$check"; done
[ "$FAILED" = 0 ] && echo "smoke_engine: all checks passed" || echo "smoke_engine: FAILED"
exit "$FAILED"
