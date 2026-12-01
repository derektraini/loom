# Loom status

Phases 1 to 4 are built and merged to `main` (milestones `m0`…`m10`, `p1`…`p5`, `q1`…`q5`,
`r1`…`r6`), and the post-phase-4 features (PRs #1 to #7, 2026-12-01: acceptEdits default,
question and decision cards, Open PR, catch-up while away, schedules while closed, thread
messages, Failed/Stopped states) are merged too. The full build report, every scorecard, and the per-phase decision logs are in
[docs/history/](docs/history/). This file lists only what still holds: the decisions in force, the
known gaps, and what has not been proved.

Last full verify (phase 4, with real-CLI checks): no FAIL. The 2026-12-01 features were tested
on Linux only (`cargo test --workspace`, fake CLI); see [Needs a real macOS run](#needs-a-real-macos-run). BLOCKED and DEFERRED checks are
listed under [Not proved](#not-proved).

## Decisions in force

Each one was made by Derek. The reasoning is in the history files.

| Topic | Decision |
|---|---|
| Thread permission mode | Default is `acceptEdits` (since 2026-12-01). `auto` is a per-project opt-in, because in spike S6 `auto` ran an `rm -rf` outside the worktree without asking. |
| Worker questions | A worker's `AskUserQuestion` call becomes a question card in the thread. The answer can be an option, Skip, or text typed in the composer. The end-of-turn route (`needs_input` in the report) still works. |
| Merge | The in-app merge stays, guarded: clean checkout on the base branch, `--no-ff`, abort on conflict, never push. |
| "Local" | Everything Loom owns stays on this Mac. Inference goes through the user's own `claude` / `pi` CLI. The one exception is the opt-in Pull requests setting. |
| Pull requests | Off by default, per project. Open PR pushes the branch and runs `gh pr create`; Loom never fetches, so a PR merged on GitHub doesn't resolve the thread or move local `main`. |
| Decision cards | 2 to 4 options, label up to 40 chars, consequence up to 200, one recommended. Typing a reply still works. |
| Away and batching | Results are held after `away_after_secs` (1800) of no input and sent as one catch-up. Reports wait up to `report_batch_secs` (90) for other working threads. Nothing is held without the idle probe, which only the app with real CLIs passes. |
| Schedules while closed | Opt-in launchd agent, ticks every 60 s. A missed schedule fires once (no backlog); a run stops waiting after 45 min. Hubs share `LOOM_HOME/hub.lock`. |
| Thread messages | Up to 3 per report, 2000 chars each. A chain stops after 6 hops until the user or coordinator speaks. |
| Failed / Stopped | Separate from Waiting on you. Both keep the session; Resume continues it. |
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
- Decision cards and thread messages are tested against the fake CLI only; whether real models
  fill `options`, `recommended` and `messages` well is unknown.
- A background run's notification goes through `osascript`, so it shows as coming from Script
  Editor, not Loom.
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

## Needs a real macOS run

Everything from 2026-12-01 was built and tested on Linux. On the Mac:

- `scripts/verify.sh all`, then `LOOM_REAL=1 scripts/verify.sh all` (the `loomctl smoke` checks
  now expect Stopped after an interrupt or recovery).
- Question cards against the real `claude` CLI (one mid-turn `AskUserQuestion`).
- Decision cards and the nine states in the real window: layout, Resume on a Failed and a
  Stopped thread.
- Open PR against a real GitHub repo with `gh` signed in, and the button row on Review.
- Catch-up: leave the Mac idle past `away_after_secs` with a thread working, come back, check
  one catch-up message arrives (this is the only real test of the CoreGraphics idle probe).
- Schedules while closed: build the bundle, flip the switch, add a `* * * * *` schedule, quit
  Loom, and `tail -f ~/Library/Application\ Support/Loom/logs/background.log`. Also check
  launchd fires after sleep and at login, and that `claude` resolves from launchd's PATH.
- The keep-awake (`caffeinate`) and process-signal tests, which only pass on macOS.

## On first launch

- macOS asks whether Loom may access a removable volume the first time it touches a repository on
  the external drive. Allow it, because Loom waits on that prompt.
- Settings > General > Send test notification raises the notification permission prompt.
- If Gatekeeper objects to the ad-hoc signed bundle, right-click it and choose Open once.
