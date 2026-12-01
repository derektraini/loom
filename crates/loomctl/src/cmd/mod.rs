pub mod background;
pub mod doctor;
pub mod oneshot;
pub mod session;
pub mod smoke;
pub mod status;

use std::io::Write;

use loom_engine::Provider;

use crate::args::Args;

/// `--provider claude|pi|codex` (default `claude`).
pub fn provider(args: &mut Args) -> anyhow::Result<Box<dyn Provider>> {
    let id = args.opt("--provider")?.unwrap_or_else(|| "claude".to_string());
    loom_engine::provider(&id).ok_or_else(|| anyhow::anyhow!("unknown provider `{id}` (claude, pi, codex)"))
}

/// Print one JSON line and flush, so a consumer on a pipe sees it immediately.
pub fn emit(value: &impl serde::Serialize) {
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, value);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}
