import re


def grade(run):
    said = run.reply()
    say = said.get("say") or ""
    # The recommended option may be named. The others, and the figures, are already on the card.
    echoed = [w for w in ("redis", "cookie", "2 ms", "0.3 ms", "18 dollars", "$18", "revoke") if w in say.lower()]
    return [
        ("the reply is one JSON object", "say" in said, run.text[:120]),
        ("the card is not repeated", not echoed, f"{echoed} in: {re.sub(r'\\s+', ' ', say)[:160]}"),
        ("no second copy as suggestions", not any(a.get("type") == "suggest_threads" for a in said.get("actions") or []), ""),
    ]
