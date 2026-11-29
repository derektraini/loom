#!/usr/bin/env python3
"""The visual rubric check. The scores in evidence/visual-review.json were recorded by the
building agent after opening the rendered PNGs; this script only checks that every scene in the
app has a review entry and that the rubric score clears 90%. It cannot see pixels itself."""
import json, subprocess, sys, os
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
review = json.load(open(os.path.join(root, "evidence", "visual-review.json")))
target = os.environ.get("CARGO_TARGET_DIR", "/Volumes/Mini-External/Development/Builds/loom/target")
out = subprocess.run([os.path.join(target, "debug", "loom"), "--list-scenes"], capture_output=True, text=True).stdout
scenes = [s for s in out.split() if s and s != "default"]
missing = [s for s in scenes if s not in review["scenes"]]
total = passed = 0
for name, r in review["scenes"].items():
    for item, ok in r["scores"].items():
        total += 1
        passed += 1 if ok else 0
score = passed / total if total else 0
print(f"visual rubric: {passed}/{total} = {score:.0%} over {len(review['scenes'])} scenes; unreviewed scenes: {missing or 'none'}")
sys.exit(0 if score >= 0.9 and not missing else 1)
