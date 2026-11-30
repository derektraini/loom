//! Test support for crates that drive the `fakeagent` binary.
//!
//! Cargo only exposes `CARGO_BIN_EXE_<name>` to the package that owns the binary, so tests in
//! other crates add `loom-fakeagent` as a dev-dependency and call [`bin_path`], then point
//! `LOOM_CLAUDE_BIN` (or `Claude::at`) at the result.

pub mod native;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Absolute path of an up-to-date `fakeagent` binary for the current build profile.
///
/// Runs `cargo build -p loom-fakeagent --bin fakeagent` once per test process (a no-op when it is
/// already fresh) and returns `<target>/<profile>/fakeagent`. Set `LOOM_FAKEAGENT_BIN` to skip the
/// build and use a specific binary.
pub fn bin_path() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = std::env::var_os("LOOM_FAKEAGENT_BIN").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        // A test executable lives at <target>/<profile>/deps/<name>-<hash>.
        let exe = std::env::current_exe().expect("current_exe");
        let profile_dir = exe
            .parent()
            .and_then(|deps| if deps.ends_with("deps") { deps.parent() } else { Some(deps) })
            .expect("test executable has a profile directory")
            .to_path_buf();
        let cargo = std::env::var_os("CARGO").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO")));
        let mut cmd = std::process::Command::new(cargo);
        cmd.args(["build", "--quiet", "--bin", "fakeagent", "--manifest-path"]).arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        if profile_dir.file_name().is_some_and(|n| n == "release") {
            cmd.arg("--release");
        }
        let status = cmd.status().expect("run cargo build for fakeagent");
        assert!(status.success(), "cargo build --bin fakeagent failed");
        let bin = profile_dir.join("fakeagent");
        assert!(bin.is_file(), "fakeagent not found at {} (set LOOM_FAKEAGENT_BIN)", bin.display());
        bin
    })
    .clone()
}

/// Every invocation logged under `FAKEAGENT_LOG`, in order (`1.json`, `2.json`, ...).
pub fn invocations(log_dir: &Path) -> Vec<serde_json::Value> {
    let mut found: Vec<(u64, serde_json::Value)> = std::fs::read_dir(log_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let n: u64 = path.file_stem()?.to_str()?.parse().ok()?;
            if path.extension()? != "json" {
                return None;
            }
            let value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            Some((n, value))
        })
        .collect();
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, v)| v).collect()
}
