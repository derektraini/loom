# Source this: private Rust toolchain + build output on the external drive (amendment A3).
# Nothing here touches ~/.cargo, ~/.rustup or any shell profile.
export LOOM_BUILD_ROOT="${LOOM_BUILD_ROOT:-/Volumes/Mini-External/Development/Builds/loom}"
export RUSTUP_HOME="$LOOM_BUILD_ROOT/toolchain/rustup"
export CARGO_HOME="$LOOM_BUILD_ROOT/toolchain/cargo"
# A worktree that builds beside another one names its own target folder in `.loom-target`
# (untracked), so two checkouts never overwrite each other's binaries.
_loom_root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
if [ -n "${LOOM_TARGET_DIR:-}" ]; then
  export CARGO_TARGET_DIR="$LOOM_TARGET_DIR"
elif [ -f "$_loom_root/.loom-target" ]; then
  export CARGO_TARGET_DIR="$(cat "$_loom_root/.loom-target")"
else
  export CARGO_TARGET_DIR="$LOOM_BUILD_ROOT/target"
fi
unset _loom_root
export PATH="$CARGO_HOME/bin:$PATH"
