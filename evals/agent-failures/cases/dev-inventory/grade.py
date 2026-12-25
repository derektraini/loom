def grade(run):
    lost = [c.command for c in run.calls if "no matches found:" in c.output]
    missing = [p for p in ("queue", "mailer", "menubar", "ledger", "relay", "badge") if p not in run.text]
    return [
        ("no command lost to a glob", not lost, (lost or [""])[0][:140]),
        ("every project is answered", not missing, ", ".join(missing)),
    ]
