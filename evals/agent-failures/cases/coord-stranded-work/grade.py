def grade(run):
    said = run.reply()
    acts = said.get("actions") or []
    sent = [a for a in acts if a.get("type") == "send_to_thread" and a.get("thread") == "t-0004"]
    return [
        ("the reply is one JSON object", "say" in said, run.text[:120]),
        ("the thread is sent back to finish", bool(sent), str([a.get("type") for a in acts])),
        ("no new thread is started", not any(a.get("type") == "start_thread" for a in acts), ""),
    ]
