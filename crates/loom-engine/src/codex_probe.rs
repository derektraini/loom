//! Read the installed Codex CLI's account metadata through its local app-server protocol.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::Probe;
use crate::proc::{self, SpawnSpec, Spawned};
use crate::resolve::{self, Resolved};

pub(super) fn probe(bin: Option<&Resolved>) -> Probe {
    let mut p = Probe { provider: "codex".into(), ..Default::default() };
    let Some(bin) = bin else {
        p.problems.push("not installed".into());
        return p;
    };
    p.path = Some(bin.path.clone());
    p.source = bin.source.clone();
    if !resolve::is_executable(&bin.path) {
        p.problems.push(format!("not an executable file: {}", bin.path.display()));
        return p;
    }
    match proc::run_capture(&bin.path, &["--version"], Duration::from_secs(5)) {
        Ok((Some(0), text)) if !text.trim().is_empty() => {
            p.version = text.trim().lines().next().map(str::to_owned);
        }
        _ => {
            p.problems.push("could not read codex --version".into());
            return p;
        }
    }
    match read_account(&bin.path, Duration::from_secs(8)) {
        Ok(Some(label)) => {
            p.account = Some(label);
            p.signed_in = Some(true);
        }
        Ok(None) => {
            p.signed_in = Some(false);
            p.problems.push("not signed in (run `codex login` and choose ChatGPT)".into());
        }
        Err(e) => p.problems.push(format!("could not determine Codex sign-in state: {e}")),
    }
    p
}

fn read_account(bin: &Path, timeout: Duration) -> Result<Option<String>> {
    let spec = SpawnSpec {
        bin: bin.to_owned(),
        args: vec!["app-server".into()],
        ..Default::default()
    };
    let Spawned { proc, stdin, stdout, mut stderr } = proc::spawn(&spec)?;
    // Account probes may run in the background. Never persist raw replies or stderr, which
    // may include email, account IDs, or other identifying information.
    std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = exchange(stdin, stdout);
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(timeout);
    // A completed exchange closed stdin. Give Codex a moment to exit normally, then reap the group.
    if result.is_err() || proc.wait_timeout(Duration::from_millis(300)).is_none() {
        proc.terminate();
    } else {
        proc.clear_group();
    }
    result.context("account check did not complete in time")?
}

fn exchange(mut input: impl Write, output: impl Read) -> Result<Option<String>> {
    // Bound all startup traffic, including unexpected notifications and unterminated records.
    let mut lines = BufReader::new(output.take(512 * 1024)).lines();
    let mut reply = |id: u64| -> Result<Value> {
        for line in lines.by_ref() {
            let msg: Value = serde_json::from_str(&line?).context("invalid app-server response")?;
            if msg.get("method").is_some() || msg["id"].as_u64() != Some(id) {
                continue;
            }
            if msg["result"].is_object() {
                return Ok(msg["result"].clone());
            }
            bail!("Codex rejected the app-server request (check your CLI version)");
        }
        bail!("app-server closed before responding");
    };

    let init = json!({"id": 1, "method": "initialize", "params": {
        "clientInfo": {"name": "loom", "version": env!("CARGO_PKG_VERSION")}
    }});
    writeln!(input, "{init}")?;
    input.flush()?;
    reply(1)?;
    writeln!(input, "{}", json!({"method": "initialized"}))?;
    writeln!(input, "{}", json!({"id": 2, "method": "account/read", "params": {"refreshToken": false}}))?;
    input.flush()?;
    account_label(&reply(2)?)
}

fn account_label(result: &Value) -> Result<Option<String>> {
    let account = &result["account"];
    if account.is_null() {
        return match result["requiresOpenaiAuth"].as_bool() {
            Some(true) => Ok(None),
            Some(false) => anyhow::bail!("the configured provider does not use OpenAI sign-in"),
            None => anyhow::bail!("unexpected account response"),
        };
    }
    let label = match account["type"].as_str() {
        Some("chatgpt") => match account["planType"].as_str() {
            Some(plan) if !plan.is_empty() && !plan.eq_ignore_ascii_case("unknown") => {
                let mut plan = plan.replace('_', " ");
                if let Some(first) = plan.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                format!("ChatGPT ({plan})")
            }
            _ => "ChatGPT".into(),
        },
        Some("apiKey") => "API key".into(),
        Some("amazonBedrock") => "Amazon Bedrock".into(),
        Some("gcp") => "Google Cloud".into(),
        _ => bail!("unrecognized account type"),
    };
    Ok(Some(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_auth_method_and_plan_without_retaining_identity() {
        let result = json!({"account":{"type":"chatgpt","email":"private@example.org","planType":"plus"}});
        assert_eq!(account_label(&result).unwrap().as_deref(), Some("ChatGPT (Plus)"));
        for plan in [Value::Null, json!("unknown")] {
            assert_eq!(account_label(&json!({"account":{"type":"chatgpt","planType":plan}})).unwrap().as_deref(), Some("ChatGPT"));
        }
        assert_eq!(account_label(&json!({"account":{"type":"apiKey"}})).unwrap().as_deref(), Some("API key"));
        assert!(account_label(&json!({"account":null,"requiresOpenaiAuth":true})).unwrap().is_none());
        assert!(account_label(&json!({"account":null,"requiresOpenaiAuth":false})).is_err());
        assert!(account_label(&json!({})).is_err());
    }

    #[test]
    fn probe_sequences_requests_and_ignores_notifications() {
        let replies = b"{\"id\":1,\"result\":{}}\n{\"method\":\"account/updated\"}\n{\"id\":2,\"result\":{\"account\":{\"type\":\"apiKey\"}}}\n";
        let mut input = Vec::new();
        assert_eq!(exchange(&mut input, &replies[..]).unwrap().as_deref(), Some("API key"));
        let lines: Vec<Value> = std::str::from_utf8(&input).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        assert_eq!(lines[0]["method"], "initialize");
        assert_eq!(lines[1]["method"], "initialized");
        assert_eq!(lines[2]["method"], "account/read");
        assert_eq!(lines[2]["params"]["refreshToken"], false);
    }

    #[test]
    fn unresponsive_probe_is_terminated() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;

        let binary = std::env::temp_dir().join(format!("loom-stalled-codex-{}", std::process::id()));
        fs::write(&binary, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let start = Instant::now();
        let result = read_account(&binary, Duration::from_millis(200));
        fs::remove_file(binary).unwrap();
        assert!(result.is_err());
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn failed_handshake_does_not_query_account() {
        let mut sent = Vec::new();
        assert!(exchange(&mut sent, &b"{\"id\":1,\"error\":{\"code\":-32601}}\n"[..]).is_err());
        assert_eq!(std::str::from_utf8(&sent).unwrap().lines().count(), 1);
    }
}
