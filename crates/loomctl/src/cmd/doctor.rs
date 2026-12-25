//! `loomctl doctor [--json]`: where is the `pi` CLI, which version, signed in?

use loom_engine::Probe;

use crate::args::Args;

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let probes: Vec<Probe> = loom_engine::provider("pi").into_iter().map(|p| p.probe()).collect();
    let gh = probe_gh();
    if args.flag("--json") {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({"providers": probes, "gh": gh}))?);
    } else {
        for p in &probes { println!("{}", describe(p)); }
        println!("gh     {gh}");
    }
    // gh is optional; pi decides the exit status.
    Ok(if probes.iter().any(|p| p.provider == "pi" && p.usable()) { 0 } else { 1 })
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

fn probe_gh() -> &'static str {
    if std::env::var_os("LOOM_DOCTOR_SKIP_GH").is_some_and(|v| v == "1") { return "skipped"; }
    match std::process::Command::new("gh").args(["auth", "status", "--hostname", "github.com"]).output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "not installed",
        Ok(out) if out.status.success() => "signed in",
        Err(_) | Ok(_) => "not signed in (optional, needed for Pull requests and loomctl update)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_usable_and_broken_probes() {
        let ok = Probe { provider: "pi".into(), path: Some("/x/pi".into()), source: "path".into(), version: Some("1.7.0".into()), signed_in: Some(true), problems: vec![], models: vec![], model_thinking: Default::default() };
        let text = describe(&ok);
        assert!(text.contains("/x/pi (via path)") && text.contains("version   1.7.0") && text.contains("signed in yes") && text.contains("status    ok"));
        let missing = Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Default::default() };
        let text = describe(&missing);
        assert!(text.contains("not found") && text.contains("problem   not installed") && !text.contains("status"));
    }
}
