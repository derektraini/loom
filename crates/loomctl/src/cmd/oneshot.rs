//! `loomctl oneshot ... "<prompt>"`: one stateless turn; normalized events as JSON lines, then
//! a summary line. Exit 0 when the turn completed.

use loom_engine::{EndReason, Oneshot};
use serde_json::json;

use super::{emit, provider};
use crate::args::Args;

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let provider = provider(args)?;
    let mut spec = Oneshot {
        model: args.opt("--model")?.unwrap_or_default(),
        effort: args.opt("--effort")?.unwrap_or_default(),
        tools: args.opt("--tools")?.map(|t| t.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
        cwd: args.opt("--cwd")?.map(Into::into).unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
        max_budget_usd: args.parsed("--max-budget-usd")?,
        timeout_secs: args.parsed("--timeout")?.unwrap_or(120),
        system_prompt_file: args.opt("--system")?.map(Into::into),
        ..Default::default()
    };
    if let Some(file) = args.opt("--schema")? {
        spec.json_schema = Some(std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("--schema {file}: {e}"))?);
    }
    let rest = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    spec.prompt = match rest.as_slice() {
        [prompt] if prompt != "-" => prompt.clone(),
        [] | [_] => std::io::read_to_string(std::io::stdin())?,
        _ => anyhow::bail!("expected one prompt argument (quote it), got {}", rest.len()),
    };

    let end = provider.oneshot(&spec, &mut |ev| emit(&ev), &mut |_| {})?;
    let ok = end.reason == EndReason::Completed;
    emit(&json!({
        "type": "summary", "ok": ok, "reason": end.reason, "final_text": end.final_text, "structured": end.structured,
        "usage": end.usage, "exit_code": end.exit_code,
    }));
    Ok(if ok { 0 } else { 1 })
}
