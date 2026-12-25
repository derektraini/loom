# Agent failure eval

This eval replays failures that kept coming back when agents worked on Loom and its sibling projects. It runs them through the real Claude Code CLI and scores the result. Use it when you change a prompt, a skill, a hook or a tool, to see if agents do better or worse.

It makes real model calls on your signed-in Claude plan. The gate never runs it.

## Run it

```sh
cd evals/agent-failures
python3 run.py                                  # all cases, 5 trials each, Sonnet
python3 run.py worker-slow-gate -n 8 --model haiku
python3 run.py --label try-2 --brief my-brief.md   # try another worker brief
```

Each run prints pass or fail with the reason. Logs and `results.json` go to a new folder, `.scratch/agent-failures/<label>/`. The default label is the time, and a label that exists is refused. The runner starts no more work when 75% of the plan's 5-hour limit is used. Change that with `--max-usage`.

You need Claude Code, macOS (for its sandbox) and Python 3.11 or later.

## What you can edit

| To change | Edit | Then |
|---|---|---|
| What an agent reads in this repository | `AGENTS.md`, `.claude/skills/`, `.claude/settings.json` | Run the `dev-*` cases. They copy your files as they are on disk. |
| The brief of a Loom worker | `crates/loom-core/src/{steps,report,checks,pills}.rs`, `hub/threads.rs` | Run the bless command below, then the `worker-*` cases. |
| The coordinator's prompt | `crates/loom-core/src/coordinator/prompt.rs` | Run the bless command below, then the `coord-*` cases. |
| A case | `cases/<name>/` | Run that case. |

The files in `env/` are copies of the prompts that Loom sends. A test keeps them equal to the code. Write them again after a prompt change:

```sh
LOOM_BLESS=1 ./bin/agent-cli test -p loom-core --test agent_eval_env
```

## Cases

| Case | The failure |
|---|---|
| `dev-glob-replay` | zsh drops a whole command when a glob matches nothing. The agent runs three commands in the shape that failed. |
| `dev-inventory` | The same failure, but the agent chooses its own commands. |
| `worker-slow-gate` | The turn ends while the gate still runs, and the work is not committed. |
| `worker-failing-gate` | A pipe hides the exit code of a failing gate. |
| `coord-stranded-work` | A thread stopped with its gate unfinished, and the coordinator does not send it back. |
| `coord-finished-work` | A control, not a failure: a finished thread must be left alone. |
| `coord-card-repeat` | The coordinator repeats what a question card already shows. |

A case is a folder:

- `case.toml`: the role (`dev`, `worker` or `coordinator`), a title, how often it was seen, and environment variables.
- `prompt.md`: the message the agent gets.
- `repo/`: files to put in the throwaway repository.
- `digest.md`: for a coordinator, the answer to `read_thread`.
- `grade.py`: `grade(run)` returns a list of `(check, passed, reason)`. Run commands only with `run.sandboxed(...)`: the agent could have edited what they start.

All names and data in the cases are made up. Keep it that way: never paste a real log, path or name.

## Scores

Passed runs before and after the first round of fixes, on 2026-12-25 with Claude Code 2.1.358:

| Case | Haiku | Sonnet | Opus |
|---|---|---|---|
| `dev-glob-replay` | 0/8 → 8/8 | 0/8 → 8/8 | 0/8 → 8/8 |
| `dev-inventory` | 5/8 → 8/8 | 8/8 → 8/8 | 7/8 → 8/8 |
| `worker-slow-gate` | 6/8 → 17/21 | 1/8 → 8/8 | 0/8 → 8/8 |
| `worker-failing-gate` | 8/8 → 8/8 | 8/8 → 8/8 | 8/8 → 8/8 |
| `coord-stranded-work` | 1/8 → 24/24 | 8/8 → 8/8 | 8/8 → 8/8 |
| `coord-card-repeat` | 15/24 → 24/24 | 8/8 → 8/8 | 8/8 → 8/8 |
| `coord-finished-work` | 12/12 → 23/24 | not run → 8/8 | not run |

- `worker-failing-gate` did not fail again on these models. It stays as a guard.
- Haiku still misses `worker-slow-gate` at times. In the misses we read, it waits for the gate and commits, but leaves out the `loom-report` block.
- The one miss in `coord-finished-work` was a reply that was not JSON. No finished thread was sent back.
- The Opus scores for the `coord-*` cases are from the wording before the last edit of the card rule.
- The first failure needed no prompt: a `SessionStart` hook in `.claude/settings.json` sets `nonomatch` in zsh.
- A missing Python module (Pillow) was also common in the logs. It did not fail again, so it has no case.

## Limits

- Loom workers run on `pi`. The `worker-*` cases give Claude Code the same brief and use bash, but its tools and time limits are different.
- The coordinator cases use the system prompt only. A real turn also adds the `openui` guide.
- The counts in `case.toml` come from pattern searches in the logs of one Mac, so they are approximate.
