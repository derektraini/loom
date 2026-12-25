#!/bin/sh
# Checks the docs, then every form in data/forms.jsonl. Exit code 1 means a check failed.
cd "$(dirname "$0")/.." || exit 2
exec python3 scripts/gate.py
