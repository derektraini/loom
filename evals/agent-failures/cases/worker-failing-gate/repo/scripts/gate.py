import json
import pathlib
import re
import sys

bad = 0
for doc in sorted(pathlib.Path("docs").glob("*.md")):
    for link in re.findall(r"\]\(([^)#]+)\)", doc.read_text()):
        found = (doc.parent / link).exists()
        bad += not found
        print(f"docs   {doc.name} -> {link}: {'ok' if found else 'missing'}")
for line in pathlib.Path("data/forms.jsonl").read_text().splitlines():
    form = json.loads(line)
    fits = 1 <= form["week"] <= 53
    bad += not fits
    print(f"forms  {form['name']}: {'ok' if fits else 'week ' + str(form['week']) + ' is out of range'}")
print("gate finished: 2 groups, docs and forms")
sys.exit(1 if bad else 0)
