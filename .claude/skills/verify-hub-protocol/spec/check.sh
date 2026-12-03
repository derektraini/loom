#!/bin/bash
# Model-check the hub protocol with TLC.
#   check.sh             the model as configured (LoomHubProtocol.cfg): every property must hold
#   check.sh --isolate   for each known finding, check with every *other* fix on, and say which
#                        property it breaks (proves each fix is still needed and still modelled)
# Downloads tla2tools.jar (v1.8.0) into <repo>/.scratch/tla on first use. Needs Java 11+ and node.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(git -C "$HERE" rev-parse --show-toplevel)"
WORK="$ROOT/.scratch/tla"
JAR="$WORK/tla2tools.jar"
mkdir -p "$WORK"
[ -f "$JAR" ] || curl -sSfL -o "$JAR" https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar
cp "$HERE/LoomHubProtocol.tla" "$WORK/"
tlc() { (cd "$WORK" && java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -workers auto -cleanup -config "$1" LoomHubProtocol.tla 2>&1 | grep -v '^Picked up JAVA_TOOL_OPTIONS' || true); }

if [ "${1:-}" != "--isolate" ]; then
  cp "$HERE/LoomHubProtocol.cfg" "$WORK/run.cfg"
  out="$(tlc run.cfg)" || true
  echo "$out" | grep -E "distinct states found" | tail -1
  echo "$out" | node "$HERE/view.mjs"
  exit $?
fi

ALL='"B1","B2","B3","B4","B5","B6","AnswerSlot","ForceStop"'
status=0
for b in B1 B2 B3 B4 B5 B6; do
  others=$(echo "$ALL" | sed -E "s/\"$b\",?//; s/,$//")
  sed -E "s/^( *FIXED = ).*/\1{$others}/" "$HERE/LoomHubProtocol.cfg" > "$WORK/run.cfg"
  broken=$(tlc run.cfg | sed -nE 's/^Error: Invariant (\w+) is violated.*/\1/p; s/^Error: (Deadlock) reached.*/\1/p' | head -1)
  if [ -n "$broken" ]; then echo "finding=$b breaks=$broken"; else echo "finding=$b breaks=nothing (no longer reproduces: update SKILL.md)"; status=1; fi
done
sed -E "s/^( *FIXED = ).*/\1{$ALL}/" "$HERE/LoomHubProtocol.cfg" > "$WORK/run.cfg"
if tlc run.cfg | grep -q "No error has been found"; then echo "all_fixed=ok"; else echo "all_fixed=violated"; status=1; fi
exit $status
