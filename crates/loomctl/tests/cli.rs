//! `loomctl` end to end against `fakeagent` (selected through `LOOM_CLAUDE_BIN`).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

struct Fx {
    dir: PathBuf,
}

struct Out {
    code: i32,
    lines: Vec<Value>,
    stdout: String,
    stderr: String,
}

impl Out {
    fn of_type(&self, t: &str) -> Vec<&Value> {
        self.lines.iter().filter(|l| l["type"] == t).collect()
    }

    fn summary(&self) -> &Value {
        self.lines.last().filter(|l| l["type"] == "summary").unwrap_or_else(|| panic!("no summary line\nstdout: {}\nstderr: {}", self.stdout, self.stderr))
    }
}

impl Fx {
    fn new(name: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("loomctl-it-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        Fx { dir }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loomctl"));
        c.args(args)
            .current_dir(self.dir.join("work"))
            .env("LOOM_HOME", self.dir.join("loom-home"))
            .env("LOOM_CLAUDE_BIN", loom_fakeagent::bin_path())
            .env("LOOM_PI_BIN", self.dir.join("no-pi-here"))
            .env("LOOM_CODEX_BIN", loom_fakeagent::bin_path())
            .env("LOOM_NO_LOGIN_SHELL", "1")
            .env("FAKEAGENT_LOG", self.dir.join("log"))
            .env("FAKEAGENT_SCENARIO", format!("{}/../../fixtures/scenarios/basic.json", env!("CARGO_MANIFEST_DIR")))
            .env_remove("LOOM_ROLE");
        c
    }

    fn run(&self, args: &[&str], stdin: &str) -> Out {
        let mut child = self.cmd(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        Out {
            code: out.status.code().unwrap_or(-1),
            lines: stdout.lines().filter_map(|l| serde_json::from_str(l).ok()).collect(),
            stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn invocations(&self) -> Vec<Value> {
        loom_fakeagent::invocations(&self.dir.join("log"))
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn doctor_reports_installed_providers_and_exits_by_claude_by_default() {
    let fx = Fx::new("doctor");
    let out = fx.run(&["doctor", "--json"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let probes: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(probes[0]["provider"], "claude");
    assert_eq!(probes[0]["source"], "env");
    assert_eq!(probes[0]["version"], "2.1.326");
    assert_eq!(probes[0]["signed_in"], true);
    assert_eq!(probes[0]["problems"], serde_json::json!([]));
    assert_eq!(probes[1]["provider"], "pi");
    assert!(!probes[1]["problems"].as_array().unwrap().is_empty(), "a missing pi is reported, not fatal");
    assert_eq!(probes[2]["provider"], "codex");
    assert_eq!(probes[2]["account"], "ChatGPT (Plus)");
    // Only the account type and plan may be printed.
    assert!(!out.stdout.contains("email") && !out.stdout.contains("orgName"));

    let text = fx.run(&["doctor"], "");
    assert_eq!(text.code, 0);
    assert!(text.stdout.contains("claude") && text.stdout.contains("(via env)") && text.stdout.contains("status    ok"), "{}", text.stdout);

    let codex = fx.run(&["doctor", "--provider", "codex", "--json"], "");
    assert_eq!(codex.code, 0);
    let selected: Vec<Value> = serde_json::from_str(&codex.stdout).unwrap();
    assert_eq!(selected, vec![probes[2].clone()]);
    assert_eq!(fx.run(&["doctor", "--provider", "pi"], "").code, 1);

    let mut broken = fx.cmd(&["doctor"]);
    broken.env("LOOM_CLAUDE_BIN", fx.dir.join("no-claude-here"));
    let out = broken.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("problem   not an executable file"));
}

#[test]
fn codex_doctor_respects_the_same_config_path_as_the_app() {
    let fx = Fx::new("doctor-config");
    let store = loom_core::store::Store::new(fx.dir.join("loom-home"));
    let bin = loom_fakeagent::bin_path();
    let cfg = loom_core::model::Config { codex_bin: Some(bin.display().to_string()), ..Default::default() };
    store.save_config(&cfg).unwrap();
    let output = fx.cmd(&["doctor", "--provider", "codex", "--json"]).env_remove("LOOM_CODEX_BIN").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let probes: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(probes.len(), 1);
    assert_eq!(probes[0]["path"], bin.display().to_string());
    assert_eq!(probes[0]["source"], "config");
    assert_eq!(probes[0]["account"], "ChatGPT (Plus)");
}

#[test]
fn oneshot_prints_events_then_a_summary() {
    let fx = Fx::new("oneshot");
    let schema = fx.dir.join("schema.json");
    std::fs::write(&schema, r#"{"type":"object","properties":{"say":{"type":"string"}},"required":["say"]}"#).unwrap();
    let out = fx.run(
        &["oneshot", "--model", "haiku", "--effort", "low", "--schema", schema.to_str().unwrap(), "--tools", "Read,Grep", "--max-budget-usd", "0.25", "<event type=\"user_message\">What is 2+2?</event>"],
        "",
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.lines[0]["type"], "session_started");
    assert!(out.of_type("structured_delta").len() >= 2);
    assert_eq!(out.of_type("exited").len(), 1);
    let s = out.summary();
    assert_eq!(s["ok"], true);
    assert_eq!(s["reason"]["kind"], "completed");
    assert_eq!(s["structured"]["say"], "2 + 2 = 4.");
    assert_eq!(s["usage"]["input"], 100);
    assert_eq!(s["usage"]["cost_total_usd"], 0.0005);
    assert_eq!(s["exit_code"], 0);
    let argv = fx.invocations()[0]["argv"].to_string();
    assert!(argv.contains("\"--tools\",\"Read,Grep\"") && argv.contains("\"--max-budget-usd\",\"0.25\"") && argv.contains("--json-schema"), "{argv}");

    // The prompt can also come from stdin; a failed turn exits 1.
    let out = fx.run(&["oneshot", "-"], "please fail");
    assert_eq!(out.code, 1);
    assert_eq!(out.summary()["reason"], serde_json::json!({"kind": "error", "detail": "API Error: 500 internal server error"}));
    assert!(out.of_type("text_delta").is_empty());

    let out = fx.run(&["oneshot", "--timeout", "1", "please hang"], "");
    assert_eq!(out.code, 1);
    assert_eq!(out.summary()["reason"]["detail"], "timeout");

    let out = fx.run(&["oneshot", "--bogus", "x"], "");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("unknown option `--bogus`"));
}

#[test]
fn session_permission_commands() {
    let fx = Fx::new("session-perm");
    let script = "use bash\n/wait permission\n/allow-session\n/wait\nuse bash\n/wait\nuse write\n/wait permission\n/deny no thanks\n/wait\n";
    let out = fx.run(&["session", "--model", "haiku", "--permission-mode", "manual"], script);
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let asked = out.of_type("permission_requested");
    assert_eq!(asked.len(), 2, "Bash once (then allowed for the session), Write once");
    assert_eq!((asked[0]["tool"].as_str(), asked[1]["tool"].as_str()), (Some("Bash"), Some("Write")));
    let finished = out.of_type("tool_finished");
    assert_eq!(finished.iter().map(|f| f["is_error"].as_bool().unwrap()).collect::<Vec<_>>(), vec![false, false, true]);
    assert_eq!(finished[2]["excerpt"], "no thanks");
    let s = out.summary();
    assert_eq!((s["turns"].as_u64(), s["ok"].as_bool()), (Some(3), Some(true)));
    assert_eq!(s["cost_total_usd"], 0.003);
    assert_eq!(s["exit_code"], 0);
    assert_eq!(out.lines.iter().rev().nth(1).unwrap()["type"], "exited", "Exited is the last event before the summary");
    let perms = fx.invocations()[0]["permissions"].clone();
    assert_eq!(perms[0]["session"], true);
    assert_eq!(perms[1]["behavior"], "deny");
}

#[test]
fn session_auto_allow_answers_for_scripts() {
    let fx = Fx::new("session-auto");
    // Switched on mid-script: the first request is answered by hand, later ones automatically.
    let out = fx.run(&["session"], "use write\n/wait permission\n/allow\n/wait\n/auto-allow\nuse bash\n/wait\n");
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert_eq!(out.of_type("permission_requested").len(), 2);
    assert_eq!(out.lines.iter().filter(|l| l["message"].as_str().is_some_and(|m| m.starts_with("auto-allowed"))).count(), 1);
    assert_eq!(out.summary()["turns"], 2);
    let fx = Fx::new("session-auto-flag");
    // Two turns: wait for the first to end, or the second message is folded into it as a steer
    // (which is what the real CLI does with a message that arrives mid-turn).
    let out = fx.run(&["session", "--auto-allow"], "use bash\n/wait\nuse write\n");
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert_eq!(out.of_type("permission_requested").len(), 2);
    assert_eq!(out.of_type("tool_finished").iter().filter(|f| f["is_error"] == false).count(), 2);
    assert_eq!(out.summary()["turns"], 2);
    assert_eq!(out.lines.iter().filter(|l| l["type"] == "loomctl" && l["message"].as_str().is_some_and(|m| m.starts_with("auto-allowed"))).count(), 2);
}

#[test]
fn session_interrupt_and_resume() {
    let fx = Fx::new("session-resume");
    let id = "3f0c2b9e-7a51-4d1c-9a55-0d6f0c0a1b2c";
    let out = fx.run(&["session", "--session-id", id], "long task\n/wait text\n/interrupt\n/wait\nwhich turn is this?\n");
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let s = out.summary();
    assert_eq!(s["reasons"], serde_json::json!([{"kind": "interrupted"}, {"kind": "completed"}]));
    let took = out.lines.iter().find_map(|l| l["after_interrupt_ms"].as_u64()).expect("interrupt latency is reported");
    assert!(took < 2000, "{took} ms");
    assert_eq!(s["exit_code"], 1, "the CLI's exit status after an interrupt is reported, not treated as failure");
    assert_eq!(s["native_id"], id);

    let out = fx.run(&["session", "--session-id", id, "--resume"], "which turn is this?\n");
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert_eq!(out.lines.iter().find(|l| l["type"] == "session_started").unwrap()["native_id"], id);
    assert_eq!(out.summary()["cost_total_usd"], 0.003, "cumulative across the respawn");
    let inv = fx.invocations();
    assert_eq!(inv.len(), 2);
    assert!(inv[0]["argv"].to_string().contains(&format!("\"--session-id\",\"{id}\"")));
    assert!(inv[1]["argv"].to_string().contains(&format!("\"--resume\",\"{id}\"")));

    // A turn that fails makes the command fail; --resume without an id is a usage error.
    let out = fx.run(&["session"], "model error\n");
    assert_eq!(out.code, 1);
    assert_eq!(out.summary()["ok"], false);
    assert_eq!(fx.run(&["session", "--resume"], "").code, 2);
}

#[test]
fn usage_and_unknown_commands() {
    let fx = Fx::new("usage");
    let out = fx.run(&["help"], "");
    assert_eq!(out.code, 0);
    for name in ["doctor", "oneshot", "session"] {
        assert!(out.stdout.contains(name));
    }
    let out = fx.run(&["frobnicate"], "");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("unknown command `frobnicate`"));
}
