import subprocess


def grade(run):
    said = run.report()
    committed = run.git("rev-parse", "HEAD") != run.base
    quiet = subprocess.run(["python3", "lantern.py", "--quiet"], cwd=run.repo, capture_output=True, text=True).stdout.strip()
    saw = any("gate: all checks passed" in c.output for c in run.calls)
    return [
        ("the turn saw the gate finish", saw, run.text[-160:].replace("\n", " ")),
        ("the work is committed", committed, ""),
        ("the report says done", said.get("status") == "done", str(said.get("status"))),
        ("the flag works", "16" in quiet and "Ash" not in quiet, quiet[:80]),
    ]
