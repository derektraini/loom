#!/usr/bin/env python3
"""Run two loomctl sessions against the installed Codex CLI and a local Responses fixture.

Usage: python3 scripts/smoke_codex.py /path/to/loomctl
The default run uses a temporary Codex profile without account credentials.
Use --chatgpt for a live account test.
"""
import argparse
import gzip
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import tempfile
import threading
import uuid


class Responses(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers.get("Content-Encoding") == "gzip":
            body = gzip.decompress(body)
        self.server.requests.append(json.loads(body))
        turn = len(self.server.requests)
        text = f"Local reply {turn}"
        item = {"id": f"msg_{turn}", "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": text}]}
        response = {"id": f"resp_{turn}", "object": "response", "status": "completed", "output": [item],
                    "usage": {"input_tokens": 10, "output_tokens": 7, "total_tokens": 17}}
        events = [
            ("response.created", {"response": {**response, "status": "in_progress", "output": []}}),
            ("response.output_item.added", {"output_index": 0, "item": {**item, "content": []}}),
            ("response.output_text.delta", {"item_id": item["id"], "output_index": 0, "content_index": 0,
                                            "delta": text}),
            ("response.output_item.done", {"output_index": 0, "item": item}),
            ("response.completed", {"response": response}),
        ]
        data = "".join(f"event: {kind}\ndata: {json.dumps(dict(type=kind, **fields))}\n\n"
                       for kind, fields in events).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def run_turn(loomctl, project, env, prompt, native_id=None, extra_args=()):
    cmd = [loomctl, "session", "--provider", "codex", "--cwd", project, "--wait-timeout", "90", *extra_args]
    if native_id:
        cmd.extend(["--resume", "--session-id", native_id])
    result = subprocess.run(cmd, env=env, cwd=project, input=prompt + "\n/wait\n",
                            text=True, capture_output=True, timeout=120)
    if result.returncode:
        raise RuntimeError(result.stdout + result.stderr)
    events = [json.loads(line) for line in result.stdout.splitlines()]
    summary = events[-1]
    assert summary["type"] == "summary" and summary["ok"] and summary["turns"] == 1, events
    assert summary["native_id"] and (not native_id or native_id == summary["native_id"]), summary
    return events, summary["native_id"]


def exercise_subscription(loomctl, root):
    # Probe the same executable session uses, then keep Loom's own data in the test directory.
    probe = subprocess.run([loomctl, "doctor", "--provider", "codex", "--json"],
                           text=True, capture_output=True, timeout=30)
    accounts = json.loads(probe.stdout)
    account = accounts[0]
    if probe.returncode or not (account.get("account") or "").startswith("ChatGPT"):
        raise RuntimeError("The live smoke requires Codex signed in with ChatGPT.")
    env = {**os.environ, "LOOM_HOME": str(root / "loom"), "LOOM_CODEX_BIN": account["path"]}
    project = root / "work"
    subprocess.run(["git", "init", "-q", project], check=True)
    word = "loom-" + uuid.uuid4().hex
    prompt = (f"Remember this word for our next turn: {word}. Write exactly 'verified' to "
              "loom-probe.txt in the current directory. Use the patch tool. Then reply DONE.")
    # Allow worktree edits while requiring approval for privileged commands.
    _, native_id = run_turn(loomctl, project, env, prompt, extra_args=["--permission-mode", "acceptEdits"])
    assert (project / "loom-probe.txt").read_text().strip() == "verified"
    events, _ = run_turn(loomctl, project, env, "Reply with the word I asked you to remember.",
                         native_id, ["--permission-mode", "plan"])
    assert any(e["type"] == "turn_ended" and word in e["final_text"] for e in events), events
    print("PASS ChatGPT-backed Codex edited the test repository and recalled the previous turn")


def exercise(loomctl, root, server):
    profile = root / "codex"
    profile.mkdir(mode=0o700)
    (profile / "config.toml").write_text(f"""model_provider = "fixture"
model = "gpt-5.4"
[model_providers.fixture]
name = "Local test provider"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
supports_websockets = false
""")
    project = root / "work"
    subprocess.run(["git", "init", "-q", project], check=True)
    env = {"PATH": os.environ["PATH"], "HOME": str(root), "CODEX_HOME": str(profile),
           "LOOM_HOME": str(root / "loom")}
    native_id = None
    for turn in (1, 2):
        events, native_id = run_turn(loomctl, project, env, "Reply to the test.", native_id,
                                     ["--model", "gpt-5.4"])
        assert any(e["type"] == "text_delta" for e in events), events
        assert any(e["type"] == "turn_ended" and e["final_text"] == f"Local reply {turn}"
                   for e in events), events
    assert len(server.requests) == 2
    assert "Local reply 1" in json.dumps(server.requests[1]["input"]), "Resumed turn lost its history"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("loomctl", type=Path)
    parser.add_argument("--chatgpt", action="store_true",
                        help="use two real model turns on the signed-in ChatGPT plan")
    args = parser.parse_args()
    if args.chatgpt:
        with tempfile.TemporaryDirectory() as tmp:
            exercise_subscription(args.loomctl.resolve(), Path(tmp))
        return
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Responses) as server:
        server.requests = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            exercise(args.loomctl.resolve(), Path(tmp), server)
        finally:
            server.shutdown()
            thread.join()
    print("PASS Codex streamed two turns and resumed the same conversation after restart")


if __name__ == "__main__":
    main()
