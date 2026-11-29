//! `loomctl doctor [--json]`: where are the CLIs, which version, signed in?

use loom_engine::Probe;

use crate::args::Args;

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let json = args.flag("--json");
    let probes: Vec<Probe> = ["claude", "pi"].iter().filter_map(|id| loom_engine::provider(id)).map(|p| p.probe()).collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&probes)?);
    } else {
        for p in &probes {
            println!("{}", describe(p));
        }
    }
    // pi is optional; only claude decides the exit status.
    Ok(if probes.iter().any(|p| p.provider == "claude" && p.usable()) { 0 } else { 1 })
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
        let ok = Probe { provider: "claude".into(), path: Some("/x/claude".into()), source: "path".into(), version: Some("2.1.326".into()), signed_in: Some(true), problems: vec![] };
        let text = describe(&ok);
        assert!(text.contains("/x/claude (via path)") && text.contains("version   2.1.326") && text.contains("signed in yes") && text.contains("status    ok"));
        let missing = Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Default::default() };
        let text = describe(&missing);
        assert!(text.contains("not found") && text.contains("problem   not installed") && !text.contains("status"));
    }
}
