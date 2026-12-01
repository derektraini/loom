//! `loomctl doctor [--json]`: where are the CLIs, which version, signed in?

use loom_engine::Probe;

use crate::args::Args;

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let json = args.flag("--json");
    let selected = args.opt("--provider")?;
    let config = loom_core::store::Store::open_default().load_config();
    let providers = loom_core::hub::installed_providers(&config);
    let probes: Vec<Probe> = match selected.as_deref() {
        Some(id) => {
            let provider = providers.iter().find(|p| p.id() == id).ok_or_else(|| anyhow::anyhow!("unknown provider `{id}` (claude, pi, codex)"))?;
            vec![provider.probe()]
        }
        None => providers.iter().map(|p| p.probe()).collect(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&probes)?);
    } else {
        for p in &probes {
            println!("{}", describe(p));
        }
    }
    // Preserve the default doctor status; an explicit probe checks just that provider.
    let required = selected.as_deref().unwrap_or("claude");
    Ok(if probes.iter().any(|p| p.provider == required && p.usable()) { 0 } else { 1 })
}

fn describe(p: &Probe) -> String {
    let mut s = format!("{:<7}", p.provider);
    match &p.path {
        Some(path) => s.push_str(&format!("{} (via {})", path.display(), p.source)),
        None => s.push_str("not found"),
    }
    if let Some(v) = &p.version {
        s.push_str(&format!("\n       version   {v}"));
    }
    if let Some(signed_in) = p.signed_in {
        s.push_str(&format!("\n       signed in {}", if signed_in { "yes" } else { "no" }));
    }
    if let Some(account) = &p.account {
        s.push_str(&format!("\n       account   {account}"));
    }
    if p.usable() {
        s.push_str("\n       status    ok");
    } else {
        for problem in &p.problems {
            s.push_str(&format!("\n       problem   {problem}"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_usable_and_broken_probes() {
        let ok = Probe { provider: "claude".into(), path: Some("/x/claude".into()), source: "path".into(), version: Some("2.1.326".into()), signed_in: Some(true), account: None, problems: vec![] };
        let text = describe(&ok);
        assert!(text.contains("/x/claude (via path)") && text.contains("version   2.1.326") && text.contains("signed in yes") && text.contains("status    ok"));
        let codex = Probe { provider: "codex".into(), account: Some("ChatGPT (Plus)".into()), ..ok };
        assert!(describe(&codex).contains("account   ChatGPT (Plus)"));
        let missing = Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Default::default() };
        let text = describe(&missing);
        assert!(text.contains("not found") && text.contains("problem   not installed") && !text.contains("status"));
    }
}
