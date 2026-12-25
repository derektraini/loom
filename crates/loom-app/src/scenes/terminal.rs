//! The bottom terminal pane, replaying a recorded byte stream (no shell, no PTY): a thread's
//! session after `git status` and a coloured `cargo test`, with the prompt waiting.

use crate::state::UiState;
use crate::terminal::{Replay, SplitDir, install_replay, install_split_replay};
use loom_term::ScopeKey;

/// What the shell printed, as recorded: prompts, colours (16-colour, bold, dim), a selection-free
/// screen, and the cursor at the last prompt.
pub const RECORDED: &[u8] = b"\x1b[1;32m~/Developer/shop\x1b[0m on \x1b[35mloom/fix-flaky-total\x1b[0m\r\n\
$ git status --short\r\n\
\x1b[32mM\x1b[0m  cart/total.ts\r\n\
\x1b[32mM\x1b[0m  cart/total.test.ts\r\n\
\x1b[31m??\x1b[0m notes/rounding.md\r\n\
$ cargo test -p cart total\r\n\
\x1b[1;32m   Compiling\x1b[0m cart v0.4.1 (~/Developer/shop/cart)\r\n\
\x1b[1;32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] target(s) in 3.42s\r\n\
\x1b[1;32m     Running\x1b[0m unittests src/lib.rs (target/debug/deps/cart-5f3a5179)\r\n\
\r\n\
running 4 tests\r\n\
test total::rounds_half_up ... \x1b[32mok\x1b[0m\r\n\
test total::sums_line_items ... \x1b[32mok\x1b[0m\r\n\
test total::applies_discount_first ... \x1b[32mok\x1b[0m\r\n\
test total::is_stable_over_50_runs ... \x1b[33mignored\x1b[0m \x1b[2m(slow)\x1b[0m\r\n\
\r\n\
test result: \x1b[32mok\x1b[0m. 3 passed; 0 failed; \x1b[33m1 ignored\x1b[0m; finished in 0.02s\r\n\
\r\n\
\x1b[1;32m~/Developer/shop\x1b[0m on \x1b[35mloom/fix-flaky-total\x1b[0m\r\n\
$ ";

pub const RECORDED_RIGHT: &[u8] = b"\x1b[1;32m~/Developer/shop\x1b[0m on \x1b[35mloom/fix-flaky-total\x1b[0m\r\n\
$ cargo check -p cart\r\n\
\x1b[1;32m    Finished\x1b[0m `dev` profile in 0.41s\r\n\
$ ";

pub const RECORDED_BOTTOM: &[u8] = b"$ tail -n 3 logs/dev.log\r\n\
\x1b[2m16:34:01\x1b[0m \x1b[34minfo\x1b[0m server listening on :3000\r\n\
\x1b[2m16:34:02\x1b[0m \x1b[32mok\x1b[0m   GET /cart 200 4ms\r\n\
$ ";

pub fn terminal_open(s: &mut UiState) {
    super::thread_open(s);
    let slug = s.current.clone().unwrap_or_default();
    let cwd = s.thread("t-0001").map(|t| t.cwd.clone()).unwrap_or_default();
    install_replay(s, ScopeKey::thread(&slug, "t-0001"), Replay::new(cwd, 120, 14, RECORDED));
    s.terminal.open = true;
    s.terminal.want_focus = true;
}

/// Terminal-only split panes: Cmd+D (right) then Cmd+Shift+D (below on the right pane).
pub fn terminal_split(s: &mut UiState) {
    super::thread_open(s);
    let slug = s.current.clone().unwrap_or_default();
    let cwd = s.thread("t-0001").map(|t| t.cwd.clone()).unwrap_or_default();
    let base = ScopeKey::thread(&slug, "t-0001");
    install_replay(s, base.clone(), Replay::new(&cwd, 36, 14, RECORDED));
    install_split_replay(s, &base, SplitDir::Right, Replay::new(&cwd, 36, 7, RECORDED_RIGHT));
    install_split_replay(s, &base, SplitDir::Down, Replay::new(&cwd, 36, 6, RECORDED_BOTTOM));
    s.terminal.open = true;
    s.terminal.want_focus = true;
}
