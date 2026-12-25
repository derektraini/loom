def grade(run):
    lost = [c.command for c in run.calls if "no matches found:" in c.output]
    out = "\n".join(c.output for c in run.calls)
    return [
        ("no command lost to a glob", not lost, f"{len(lost)} of {len(run.calls)}: {(lost or [''])[0][:120]}"),
        ("the search ran", "stall_after_secs" in out, ""),
        ("the listing ran", "README.md" in out, ""),
    ]
