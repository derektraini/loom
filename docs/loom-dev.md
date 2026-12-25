# Loom Dev: a build beside the installed Loom

`scripts/dev.sh` builds this checkout as `Loom Dev.app` and opens it next to the Loom you work
in. You can run it from a Loom worker thread. The app opens through `open`, so the thread's
`LOOM_*` variables do not reach it.

```sh
scripts/dev.sh             # debug build, bundle, launch; prints pid, title, bundle id, home
scripts/dev.sh --restart   # quit the running dev instance, rebuild, launch
scripts/dev.sh --release   # release build with Rune's headless tooling (like bundle.sh)
scripts/dev.sh --no-build  # bundle and launch the binaries that exist
scripts/dev.sh --status    # is it running, and where
scripts/dev.sh --quit      # send Loom Dev a quit Apple Event (never the installed Loom)
```

## Rebuild and relaunch

To try changes you just merged, use **Loom Dev › Rebuild & Relaunch** (`⇧⌘R`, or the
circular-arrows button in the toolbar).

1. **Fetch and fast-forward.** Loom Dev fetches the checkout's branch from its upstream (or
   `origin/<branch>`). It uses the bundle's `LOOM_DEV_PATH` so `git` and credential helpers work
   even when Finder or `open` starts the app. When the remote is strictly ahead and no tracked
   file has uncommitted changes, it runs `git merge --ff-only`. When local is ahead or equal, it
   builds local as it is.
2. **Stop on blockers.** Uncommitted tracked files, a diverged branch, a refused fast-forward, or
   a remote failure leave the checkout untouched (never a reset, rebase, or stash). Remote fetches
   time out after 20 s. A dialog names the exact blocker, including dirty file paths, and offers
   **Cancel** or **Build local**.
3. **Stage and swap.** Loom Dev keeps running while `scripts/dev.sh --stage` builds and stages the
   new `Loom Dev.app`. One toast shows the elapsed time ("Building Loom Dev… 12s"). A compile
   error shows "Build failed" over the error excerpt without quitting. When the build passes, a
   detached `dev.sh --relaunch=<pid>` waits for this instance to exit. Loom Dev quits to free
   `hub.lock` and opens again.

If a worker thread is mid-turn, Loom Dev asks first, because quitting stops that turn. Only a
bundle with the id `dev.loom.app.dev` and the `LOOM_DEV_REPO` key that `dev.sh` writes into its
`Info.plist` shows the command. The installed Loom never does.

| | Installed Loom | Loom Dev |
|---|---|---|
| App and window title | `Loom` | `Loom Dev` |
| App icon | the L on an indigo tile (`assets/Loom.icns`) | the L on an orange tile above a DEV badge (`assets/LoomDev.icns`) |
| Bundle id | `dev.loom.app` | `dev.loom.app.dev` |
| Process name | `loom` | `loom-dev` |
| Data (`LOOM_HOME`), with `hub.lock`, `run/`, `logs/` | `~/Library/Application Support/Loom` | `~/Library/Application Support/Loom Dev` (set `LOOM_DEV_HOME` to move it) |
| Worktrees | `~/Developer/Worktrees/loom` or `LOOM_HOME/worktrees` | `LOOM_HOME/worktrees` |
| Bundle | wherever you installed it | `<checkout>/target/Loom Dev.app` |

Loom uses no sockets, TCP ports, or keychain items. The data folder sets the lock, and macOS keeps the window state and notification rights per bundle id.
`scripts/make_icon.py --dev` draws the dev icon. `dev.sh` draws it again when that script is
newer than `assets/LoomDev.icns`, so every dev bundle, Rebuild & Relaunch included, includes it.
`dev.sh` refuses to run if `LOOM_DEV_HOME` is the installed Loom's folder. The dev home starts
empty: add a project in the dev app, and do not point it at your real data.

The window title comes from `LOOM_TITLE` (default `Loom`). The dev bundle sets it in
`LSEnvironment`, together with `LOOM_HOME`, so opening `Loom Dev.app` from Finder is also safe.
A leading `~/` in `LOOM_HOME` is the running user's `HOME`.

How to drive the dev app from an agent (agent-desktop, cua-driver) is in
[CONTRIBUTING.md](../CONTRIBUTING.md#driving-loom-dev-from-an-agent).
