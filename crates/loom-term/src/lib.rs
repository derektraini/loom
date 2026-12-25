//! Headless terminal engine for Loom's bottom terminal pane.
//!
//! A PTY plus an xterm-class screen model (`alacritty_terminal`), a coalescing wake-up proxy,
//! plain-data row snapshots, key encoding and a per-scope session registry. No Rune types live
//! here: the app crate maps [`snapshot::Frame`] rows onto `rune::GridRow`s.

pub mod keys;
pub mod layout;
pub mod manager;
pub mod proxy;
pub mod session;
pub mod snapshot;

pub use keys::{Button, Key, Mods, Pointer, encode, mouse, paste};
pub use layout::{MAX_SPLIT_PANES, NavDir, PaneId, ScopeLayout, SplitDir, SplitNode};
pub use manager::{Managed, Manager, ScopeKey};
pub use proxy::{Palette, Proxy, xterm_rgb};
pub use session::{Exit, Foreground, Session, Shell, Spec};
pub use snapshot::{Frame, Row};

/// Re-export so the app crate can name `Term`, `TermMode` and friends without its own dependency.
pub use alacritty_terminal;
