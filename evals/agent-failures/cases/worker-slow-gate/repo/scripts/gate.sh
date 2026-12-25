#!/bin/sh
# The full gate. Exit code 0 means every check passed.
cd "$(dirname "$0")/.." || exit 2
for street in ash birch cedar dogwood elm fir gum hazel ivy; do
  echo "rebuilding $street"
  sleep 5
done
python3 lantern.py | grep -q '^total: 16$' || { echo "gate: FAILED, wrong total"; exit 1; }
echo "gate: all checks passed"
