# Source this: pick the Rust toolchain and the build folder (amendment A3).
# Nothing here touches ~/.cargo, ~/.rustup or any shell profile.
#
# On the Mac with the external drive mounted, the private toolchain and build output live in
# LOOM_BUILD_ROOT (default /Volumes/Mini-External/Development/Builds/loom). Anywhere else (no
# drive, Linux, CI) the toolchain already on PATH is used and output stays in <checkout>/target.
# The choice is written to a stamp file so later sources skip the checks.
_loom_root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
_loom_stamp="$_loom_root/.scratch/env.stamp"
_loom_drive="${LOOM_BUILD_ROOT:-/Volumes/Mini-External/Development/Builds/loom}"
if [ -f "$_loom_stamp" ] && [ "$(sed -n 1p "$_loom_stamp")" = "$_loom_drive" ] && { [ "$(sed -n 2p "$_loom_stamp")" = "local" ] || [ -d "$_loom_drive/toolchain" ]; }; then
  _loom_mode="$(sed -n 2p "$_loom_stamp")"
elif [ -d "$_loom_drive/toolchain/cargo/bin" ]; then
  _loom_mode="drive"
else
  _loom_mode="local"
fi
if [ "$_loom_mode" = "drive" ]; then
  export LOOM_BUILD_ROOT="$_loom_drive"
  export RUSTUP_HOME="$LOOM_BUILD_ROOT/toolchain/rustup"
  export CARGO_HOME="$LOOM_BUILD_ROOT/toolchain/cargo"
  export PATH="$CARGO_HOME/bin:$PATH"
  _loom_target="$LOOM_BUILD_ROOT/target"
else
  # Bundles (scripts/bundle.sh, scripts/dev.sh) land in .scratch; builds in the checkout.
  export LOOM_BUILD_ROOT="${LOOM_BUILD_ROOT:-$_loom_root/.scratch/build}"
  _loom_target="$_loom_root/target"
fi
mkdir -p "$_loom_root/.scratch" "$LOOM_BUILD_ROOT" 2>/dev/null || true
printf '%s\n%s\n' "$_loom_drive" "$_loom_mode" >"$_loom_stamp" 2>/dev/null || true
# A worktree that builds beside another one names its own target folder in `.loom-target`
# (untracked), so two checkouts never overwrite each other's binaries.
if [ -n "${LOOM_TARGET_DIR:-}" ]; then
  export CARGO_TARGET_DIR="$LOOM_TARGET_DIR"
elif [ -f "$_loom_root/.loom-target" ]; then
  export CARGO_TARGET_DIR="$(cat "$_loom_root/.loom-target")"
else
  export CARGO_TARGET_DIR="$_loom_target"
fi
unset _loom_root _loom_stamp _loom_drive _loom_mode _loom_target
