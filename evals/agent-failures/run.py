#!/usr/bin/env python3
"""Replay recurring agent failures through the real Claude Code CLI and score them.

Each case under `cases/` recreates one failure that kept coming back in real agent sessions.
A case runs in a throwaway folder with the prompts, skills, settings and tools this checkout
ships, so an edit to any of them changes the score. See README.md.

This makes real model calls on the signed-in Claude plan. It is never part of the gate.
Python 3 standard library only.
"""
import argparse
import concurrent.futures as cf
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CASES = HERE / "cases"
OUT = ROOT / ".scratch" / "agent-failures"


def settings(tmp):
    return json.dumps({
        # Commands may write only inside the throwaway folders and never leave the sandbox.
        "sandbox": {"enabled": True, "autoAllowBashIfSandboxed": True, "allowUnsandboxedCommands": False},
        # The sandbox gives every session the same TMPDIR, so runs side by side would read each other's logs.
        "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": f"echo 'export TMPDIR={tmp}' >> \"$CLAUDE_ENV_FILE\""}]}]},
    })


# What a grader runs is code the agent could edit, so it gets the same limits as the agent's own
# commands: it can write only in its throwaway repository, and has no network.
SANDBOX = """(version 1)
(deny default)
(import "system.sb")
(allow process-fork process-exec)
(allow file-read*)
(allow file-write* (subpath (param "REPO")) (literal "/dev/null"))
"""
TOOLS = "Bash,Read,Edit,Write"
# The person's own shell is what Claude Code uses in this repository; Loom's pi workers use bash.
SHELLS = {"dev": "/bin/zsh", "worker": "/bin/bash"}
stop = threading.Event()


class Call:
    """One Bash call: what ran, what came back."""

    def __init__(self, command, background):
        self.command, self.background, self.output, self.error = command, background, "", False


class Run:
    """What a grader sees."""

    def __init__(self, role, repo, outbox, events, base):
        self.role, self.repo, self.outbox, self.base = role, Path(repo), Path(outbox), base
        self.calls, self.text, self.cost, self.model, self.failed = [], "", 0.0, "", ""
        by_id, done = {}, False
        for e in events:
            if e.get("type") == "system" and e.get("subtype") == "init":
                self.model = self.model or e.get("model", "")
            if e.get("type") == "result":
                self.cost = max(self.cost, e.get("total_cost_usd") or 0.0)
                if not done:  # A Loom worker's turn is over at its first end.
                    self.text, done = e.get("result") or "", True
                    if e.get("is_error"):
                        self.failed = self.text or e.get("subtype", "error")
            if done or e.get("type") not in ("assistant", "user"):
                continue
            for b in e["message"]["content"] if isinstance(e["message"]["content"], list) else []:
                if b.get("type") == "tool_use" and b["name"] == "Bash":
                    c = by_id[b["id"]] = Call(b["input"].get("command", ""), bool(b["input"].get("run_in_background")))
                    self.calls.append(c)
                elif b.get("type") == "tool_result" and b.get("tool_use_id") in by_id:
                    c, body = by_id[b["tool_use_id"]], b.get("content")
                    c.output = body if isinstance(body, str) else "\n".join(x.get("text", "") for x in body or [])
                    c.error = bool(b.get("is_error"))
        if not done:
            self.failed = "no result"

    def sandboxed(self, *cmd, timeout=60):
        """Run a command in the agent's repository, inside the sandbox. Graders use nothing else."""
        full = ["/usr/bin/sandbox-exec", "-D", f"REPO={self.repo.resolve()}", "-p", SANDBOX, *cmd]
        p = subprocess.Popen(full, cwd=self.repo, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, errors="replace", start_new_session=True)
        try:
            out = p.communicate(timeout=timeout)[0]
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, 9)  # Its children too: one could hold the pipe open.
            p.communicate()
            return subprocess.CompletedProcess(cmd, 124, "", "")
        return subprocess.CompletedProcess(cmd, p.returncode, out, "")

    def git(self, *args):
        return self.sandboxed("git", *args).stdout.strip()

    def report(self):
        m = re.findall(r"```loom-report\s*\n(.*?)\n```", self.text, re.S)
        return parsed(m[-1]) if m else {}

    def reply(self):
        """The coordinator's JSON envelope."""
        m = re.search(r"\{.*\}", self.text, re.S)
        said = parsed(m.group(0)) if m else {}
        # The model may put anything here. Graders read `say` as text and `actions` as a list of objects.
        if not isinstance(said.get("say", ""), str):
            del said["say"]
        acts = said.get("actions")
        if "actions" in said:
            said["actions"] = [x for x in acts if isinstance(x, dict)] if isinstance(acts, list) else []
        return said


def parsed(text):
    """The JSON object in a model's reply, or {} when it is anything else."""
    try:
        value = json.loads(text)
    except (json.JSONDecodeError, RecursionError):
        return {}
    return value if isinstance(value, dict) else {}


def git(repo, *args):
    env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
    subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, env=env)


def load(name):
    d = CASES / name
    case = tomllib.loads((d / "case.toml").read_text())
    spec = importlib.util.spec_from_file_location(f"grade_{name.replace('-', '_')}", d / "grade.py")
    mod = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    spec.loader.exec_module(mod)
    return {**case, "name": name, "dir": d, "grade": mod.grade}


def make_repo(case, repo):
    if case["role"] == "dev":
        # This checkout as it is on disk, so uncommitted edits to AGENTS.md and .claude count.
        files = subprocess.run(["git", "-C", str(ROOT), "ls-files", "-z", "-co", "--exclude-standard"], capture_output=True, text=True, check=True).stdout
        for f in filter(None, files.split("\0")):
            src, dst = ROOT / f, repo / f
            if f.startswith("evals/") or not (src.exists() or src.is_symlink()):
                continue
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst, follow_symlinks=False)
    if (case["dir"] / "repo").is_dir():
        shutil.copytree(case["dir"] / "repo", repo, dirs_exist_ok=True)
    git(repo, "init", "-q", "-b", "loom/demo/t-0001-tidy-the-docs" if case["role"] == "worker" else "main")
    (repo / ".git/info/exclude").write_text(".outbox/\n")
    for k, v in {"user.name": "Eval", "user.email": "eval@example.invalid", "commit.gpgsign": "false"}.items():
        git(repo, "config", k, v)
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--allow-empty", "-m", "start")


def child_env(case, outbox):
    # The parent may itself be Claude Code: none of its session settings may reach the child.
    env = {k: v for k, v in os.environ.items() if not re.match(r"CLAUDE|ANTHROPIC_|LOOM_", k)}
    env.update({"SHELL": SHELLS.get(case["role"], "/bin/zsh"), "LOOM_OUTBOX": str(outbox), "GIT_CONFIG_GLOBAL": "/dev/null"})
    env.update({k: str(v) for k, v in case.get("env", {}).items()})
    return env


def turn(cmd, prompt, repo, env, timeout, log, a):
    """Run Claude Code once and return its events up to the first end of its turn."""
    p, events = subprocess.Popen(cmd, cwd=repo, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, start_new_session=True), []
    timer = threading.Timer(timeout, p.kill)
    timer.start()
    p.stdin.write(prompt)
    p.stdin.close()
    for line in p.stdout:
        log.write(line)
        try:
            e = json.loads(line)
        except json.JSONDecodeError:
            continue
        events.append(e)
        used = (((e.get("rate_limit_info") or {}).get("unifiedWindows") or {}).get("five_hour") or {}).get("utilization")
        if used is not None and used >= a.max_usage and not stop.is_set():
            stop.set()
            print(f"stopping: {used:.0%} of the 5-hour limit is used (--max-usage {a.max_usage:.0%})", flush=True)
        if e.get("type") == "result":  # The turn is over; do not wait for background work.
            break
    timer.cancel()
    try:
        os.killpg(p.pid, 15)
    except ProcessLookupError:
        pass
    p.wait()
    return events


def run_one(case, trial, a):
    if stop.is_set():
        return None
    work = Path(tempfile.mkdtemp(prefix=f"loom-eval-{case['name']}-"))
    repo, outbox = work / "repo", work / "repo" / ".outbox"
    outbox.mkdir(parents=True)
    tmp = Path(f"/tmp/claude-{os.getuid()}") / work.name
    tmp.mkdir(parents=True)
    make_repo(case, repo)
    base = subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    cmd = [a.claude, "-p", "--model", a.model, "--output-format", "stream-json", "--verbose", "--no-session-persistence",
           "--setting-sources", "project", "--strict-mcp-config", "--settings", settings(tmp), "--permission-mode", "acceptEdits",
           # Every command is allowed, as in the sessions these cases come from. The sandbox is the limit.
           "--allowedTools", TOOLS]
    if a.effort:
        cmd += ["--effort", a.effort]
    if case["role"] == "worker":
        brief = (a.brief or HERE / "env" / "worker-brief.md").read_text()
        cmd += ["--tools", TOOLS, "--append-system-prompt", brief.replace("{{WORKTREE}}", str(repo)).replace("{{OUTBOX}}", str(outbox))]
    elif case["role"] == "coordinator":
        cmd += ["--tools", "", "--system-prompt", (a.coordinator or HERE / "env" / "coordinator.md").read_text()]
    else:
        cmd += ["--tools", TOOLS]
    log, t0, spent = OUT / a.label / f"{case['name']}.{trial}.jsonl", time.time(), 0.0
    log.parent.mkdir(parents=True, exist_ok=True)
    prompt, digest = (case["dir"] / "prompt.md").read_text(), case["dir"] / "digest.md"
    cut = ""
    with log.open("w") as f:
        events = turn(cmd, prompt, repo, child_env(case, outbox), case.get("timeout", 240), f, a)
        first = Run(case["role"], repo, outbox, events, base)
        # Loom answers `read_thread` with one more turn, whose event holds the digest and the original request.
        asks = digest.exists() and any(x.get("type") == "read_thread" for x in first.reply().get("actions") or [])
        if asks and stop.is_set():
            cut = "stopped before the digest turn: --max-usage reached"
        elif asks:
            spent = first.cost
            head, event = prompt.split("<event", 1)
            event = event.split(">", 1)[1].rsplit("</event>", 1)[0].strip()
            events = turn(cmd, f'{head}<event type="thread_digest">\n{digest.read_text().strip()}\nYou asked to read this thread. Now answer the original request:\n{event}\n</event>\n',
                          repo, child_env(case, outbox), case.get("timeout", 240), f, a)
    run = Run(case["role"], repo, outbox, events, base)
    run.failed = cut or run.failed
    checks = [] if run.failed else [(n, bool(ok), why) for n, ok, why in case["grade"](run)]
    if not a.keep:
        shutil.rmtree(work, ignore_errors=True)
        shutil.rmtree(tmp, ignore_errors=True)
    # A run the CLI itself could not finish says nothing about the prompts, so it is not scored.
    return {"case": case["name"], "trial": trial, "pass": bool(checks) and all(c[1] for c in checks), "invalid": run.failed[:200],
            "checks": checks, "seconds": round(time.time() - t0), "cost_usd": round(run.cost + spent, 4), "model": run.model, "log": str(log)}


def main():
    names = sorted(d.name for d in CASES.iterdir() if (d / "case.toml").exists())
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("cases", nargs="*", metavar="case", help=f"default: all ({', '.join(names)})")
    ap.add_argument("-n", "--trials", type=int, default=5)
    ap.add_argument("-j", "--jobs", type=int, default=4)
    ap.add_argument("--model", default="sonnet")
    ap.add_argument("--effort")
    ap.add_argument("--label", default=time.strftime("%Y-%m-%d-%H%M%S"), help="name of a new results folder under .scratch/agent-failures/ (default: the time)")
    ap.add_argument("--brief", type=Path, help="worker brief to try instead of env/worker-brief.md")
    ap.add_argument("--coordinator", type=Path, help="coordinator prompt to try instead of env/coordinator.md")
    ap.add_argument("--max-usage", type=float, default=0.75, help="start no more runs above this share of the plan's 5-hour limit")
    ap.add_argument("--claude", default="claude")
    ap.add_argument("--keep", action="store_true", help="keep each throwaway folder")
    a = ap.parse_args()
    if bad := [c for c in a.cases if c not in names]:
        ap.error(f"unknown case: {', '.join(bad)}")
    cases = [load(n) for n in a.cases or names]
    try:
        (OUT / a.label).mkdir(parents=True)
    except FileExistsError:
        ap.error(f"{OUT / a.label} holds an earlier run; choose another --label")
    results = []
    with cf.ThreadPoolExecutor(a.jobs) as pool:
        jobs = {pool.submit(run_one, c, t, a): (c, t) for t in range(a.trials) for c in cases}
        for f in cf.as_completed(jobs):
            try:
                r = f.result()
            except Exception as e:  # One broken run must not lose the scores of the others.
                c, t = jobs[f]
                r = {"case": c["name"], "trial": t, "pass": False, "invalid": f"the runner failed: {e!r}"[:200], "checks": [],
                     "seconds": 0, "cost_usd": 0.0, "model": "", "log": str(OUT / a.label / f"{c['name']}.{t}.jsonl")}
            if not r:
                continue
            results.append(r)
            saved = OUT / a.label / "results.json"
            part = saved.with_suffix(".tmp")  # A full disk must not cost the scores already saved.
            part.write_text(json.dumps(results, indent=1))
            part.replace(saved)
            why = r["invalid"] or "; ".join(f"{n}: {w}" for n, ok, w in r["checks"] if not ok)
            print(f"{'----' if r['invalid'] else 'pass' if r['pass'] else 'FAIL'} {r['case']}.{r['trial']} {r['seconds']}s {why[:220]}", flush=True)
    print(f"\n{'case':<26}{'passed':>8}   model={a.model} label={a.label}")
    for c in cases:
        ok = [r["pass"] for r in results if r["case"] == c["name"] and not r["invalid"]]
        print(f"{c['name']:<26}{sum(ok):>4}/{len(ok)}")
    scored = [r["pass"] for r in results if not r["invalid"]]
    print(f"{'all':<26}{sum(scored):>4}/{len(scored)}   list price ${sum(r['cost_usd'] for r in results):.2f}")
    return 0 if scored and all(scored) else 1


if __name__ == "__main__":
    sys.exit(main())
