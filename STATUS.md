# Loom status

Phases 1 to 4 are built and merged to `main` (milestones `m0`…`m10`, `p1`…`p5`, `q1`…`q5`,
`r1`…`r6`). The full build report, every scorecard, and the per-phase decision logs are in
[docs/history/](docs/history/). This file lists only what still holds: the decisions in force, the
known gaps, and what has not been proved.

Last full verify (phase 4, with real-CLI checks): no FAIL. BLOCKED and DEFERRED checks are
listed under [Not proved](#not-proved).

## Decisions in force

Each one was made by Derek. The reasoning is in the history files.

| Topic | Decision |
|---|---|
| Thread permission mode | Default is `acceptEdits` (since 2026-12-01). `auto` is a per-project opt-in, because in spike S6 `auto` ran an `rm -rf` outside the worktree without asking. |
| Worker questions | A worker's `AskUserQuestion` call becomes a question card in the thread. The answer can be an option, Skip, or text typed in the composer. The end-of-turn route (`needs_input` in the report) still works. |
| Merge | The in-app merge stays, guarded: clean checkout on the base branch, `--no-ff`, abort on conflict, never push. |
| "Local" | Everything Loom owns stays on this Mac. Inference goes through the user's own `claude` / `pi` CLI. |
| pi | Installed globally. pi threads run unattended (pi has no permission prompts) and are labelled that way. |
| Default models | Coordinator opus/low, threads opus/medium. Both can be changed in Settings. |
| Name, bundle id, icon | "Loom", `dev.loom.app`, generated letter-mark. |
| Worker ceiling | 2 running threads app-wide, or 4 while a fan-out is active. |
| Activity strip | App-wide, with the open project first. |
| Usage-limit park | Stays in Waiting on you, labelled "Parked on limit". Resumes 30 s after the reported reset. |
| Checkpoints | One hidden ref per ended turn, `refs/loom/checkpoints/<project>/<thread>/<turn>`, with no cap. |
| Chat revert | Starts a fresh agent session, briefed with the conversation up to that point. |
| Diff comments | Not re-anchored when the file changes. A comment whose line has left the diff is listed above it. |
| Notifications | Coordinator replies stay in the Default policy. |

## Known gaps

**Verification depth.** This is the biggest gap. Every real-CLI check ran haiku at low effort on
trivial tasks. Nothing has been run on long, real work. The windowed screenshots are fixture
scenes, and the only visual review was by the agents that built it.

**Product**
- Question cards work for claude threads only, since pi has no equivalent tool. They are tested
  against the fake CLI and the S7 capture, not yet against the real CLI. Answers to a
  multi-select question are joined with ", ", which matches the CLI's own picker but was not
  captured.
- The coordinator is not shown the todo list, so it can propose duplicates.
- Deleting a prompt or a todo is immediate, with no confirmation.
- An imported session resumes on the project's thread model, not necessarily the model it started on.
- The strip drops whole segments only, so a crowded strip can leave part of the line unused.
- The macOS notification permission state is not shown (reading it would raise the prompt).
- The kit's Dialog and Toast close buttons have no tooltip. That needs a change in Rune.

**Engineering**
- Lists are not virtualized. Around 600 entries costs about 6 ms per frame in debug, and many thousands will get slow.
- Checkpoints are never collected, and gitignored files are not in them. Archiving a fan-out attempt drops its gitignored files.
- One writable worktree per thread. The setup command applies to the first repository only.
- A crash in the middle of `git worktree add` leaves a half-made worktree, which is reported rather than repaired.
- Raw CLI output is not archived per thread. Only the normalized transcript is kept.
- The app is ad-hoc signed and not notarized, so macOS treats each rebuild as a new app for permissions.
- The build is tied to Derek's Mac: `scripts/env.sh` puts the toolchain and output on
  `/Volumes/Mini-External`. Plain `cargo test --workspace` also runs on Linux, where the
  macOS-only keep-awake and process-signal tests fail.
- Left-over local branches (`phase3/lane-b`, `phase3/lane-c` and similar) can be deleted.

## Not proved

- A real usage-limit stop (`M7.limit-real`, `P2.limit-real`). It can't be provoked without exhausting the plan.
- A delivered desktop notification (`M9.notify-delivery`). Only the request is tested.
- `M7.project-icon` and `M10.import-session` from phase 1 were deferred, and later built in phase 3 (Q3, Q5).

## On first launch

- macOS asks whether Loom may access a removable volume the first time it touches a repository on
  the external drive. Allow it, because Loom waits on that prompt.
- Settings > General > Send test notification raises the notification permission prompt.
- If Gatekeeper objects to the ad-hoc signed bundle, right-click it and choose Open once.
