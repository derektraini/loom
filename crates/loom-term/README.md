# loom-term

`loom-term` is the headless engine behind Loom's bottom terminal pane (⌘J). It runs the user's own shell on a PTY and parses its output into an xterm-class screen model. The model is [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal) (Apache-2.0), which Zed's terminal also uses.

The crate has no Rune dependency and does not depend on `loom-core`. It returns plain row data. The app crate turns that data into `rune::GridRow`s.

## Modules

| Module | Responsibility |
|---|---|
| `session.rs` | `Session::spawn(Spec, wake)` starts `$SHELL -l` (fallback `/bin/zsh`) in the scope's folder. With `LOOM_NO_LOGIN_SHELL=1` it starts `/bin/sh`. It scrubs the env through `/usr/bin/env -u NAME…`: `LOOM_*`, `PI_*`, `FAKEAGENT_*`, `CARGO_TARGET_DIR`, `RUSTC_WRAPPER`, and Loom's git and gh child settings. It sets `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=Loom`, `TERM_PROGRAM_VERSION`, `PWD`, and `LANG` when it is unset. It never sets `GIT_CONFIG_GLOBAL`, so signing works. Also: `write`, `resize` (grid + `TIOCSWINSZ`), `interrupt` (Ctrl+C), `clear`, `kill` (SIGHUP), `foreground()` (`tcgetpgrp` + `proc_name`), `exit()`, `snapshot()`, `screen_text()`. |
| `proxy.rs` | `Proxy`, the `EventListener` for the IO thread. It calls the wake callback (the app's `rune::Waker`) at most once until `take_wake()`. It writes terminal replies (DA, DSR, text-area size) back to the PTY, and records the title, the bell, OSC 52 copies, and the exit. |
| `snapshot.rs` | `take(term, full) -> Frame`. It reads and resets damage, then copies damaged rows into `Row { text, runs, fills, wide, links, wrapped }`. Each frame includes the cursor, viewport selection, and terminal modes. Colours stay symbolic (`Fg`, `Bg`, `Ansi(0..16)`) for Loom's palette. 256-colour and truecolor pass through. |
| `keys.rs` | `encode(Key, Mods, app_cursor) -> Option<Vec<u8>>` and `paste(text, bracketed)`. These are the xterm tables. ⌘ chords and ⇧PageUp/⇧PageDown return `None` (Loom's, or the scrollback's). |
| `manager.rs` | `Manager<S: Managed>`: sessions by `ScopeKey` (`coord:<slug>:<repo>`, `thread:<slug>:<tid>`, plus `#<pane>` for split panes). It keeps at most `IDLE_CAP` (16) idle sessions and ends the least recently used first. It never ends a busy session in the LRU. Also `busy()` (for the quit confirm) and `end_all()` (quit). |
| `layout.rs` | `ScopeLayout`, `SplitNode`, `SplitDir`, `NavDir`: pure binary split-pane tree per view scope (`Cmd+D` right, `Cmd+Shift+D` down, capped at `MAX_SPLIT_PANES`), divider ratio clamping/reset, leaf removal with sibling focus handoff, and spatial arrow navigation. |

## Lock discipline

The IO thread parses under `Arc<FairMutex<Term>>`. The UI holds the lock only for `Session::snapshot`, which copies the damaged rows. It shapes those rows after it releases the lock.

## Testing

```sh
./bin/agent-cli test -p loom-term
```

| Target | What it covers |
|---|---|
| unit (`--lib`) | Xterm keys, bracketed paste, ANSI colours, wide cells, OSC 8 links, and soft wraps. Also tests damage rows, coalesced wakes, env scrub, and LRU reaping. |
| `tests/pty.rs` | Real `/bin/sh` PTYs: `printf` snapshots, resize `stty size`, `foreground()` during `sleep`, Ctrl+C, exit status, and SIGHUP. Also tests end-to-end env scrub and a 5 MB scrollback burst. |
