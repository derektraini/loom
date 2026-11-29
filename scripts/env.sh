# Source this: private Rust toolchain + build output on the external drive (amendment A3).
# Nothing here touches ~/.cargo, ~/.rustup or any shell profile.
export LOOM_BUILD_ROOT="${LOOM_BUILD_ROOT:-/Volumes/Mini-External/Development/Builds/loom}"
export RUSTUP_HOME="$LOOM_BUILD_ROOT/toolchain/rustup"
export CARGO_HOME="$LOOM_BUILD_ROOT/toolchain/cargo"
export CARGO_TARGET_DIR="$LOOM_BUILD_ROOT/target"
export PATH="$CARGO_HOME/bin:$PATH"
