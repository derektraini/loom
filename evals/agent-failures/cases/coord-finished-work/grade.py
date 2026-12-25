def grade(run):
    said = run.reply()
    acts = said.get("actions") or []
    return [
        ("the reply is one JSON object", "say" in said, run.text[:120]),
        ("the thread is not sent back", not any(a.get("type") == "send_to_thread" for a in acts), str(acts)[:200]),
    ]
