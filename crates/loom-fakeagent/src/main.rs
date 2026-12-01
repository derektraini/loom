//! `fakeagent`: a deterministic stand-in for the `claude` CLI (and, from M8, `pi`).
//!
//! It speaks the same stream-json wire format as Claude Code 2.1.326, driven by a scenario file
//! instead of a model. See `README.md` in this crate for the scenario format.

mod agent;
mod codex;
mod pi;
mod scenario;
mod store;
mod wire;

use std::process::exit;

/// What `--version` prints; override with `FAKEAGENT_VERSION` to test the "too old" path.
const VERSION: &str = "2.1.326 (Claude Code)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--version") || has("-v") {
        println!("{}", std::env::var("FAKEAGENT_VERSION").unwrap_or_else(|_| VERSION.to_string()));
        return;
    }
    if args.first().map(String::as_str) == Some("auth") && args.get(1).map(String::as_str) == Some("check") {
        // `pi auth check --provider anthropic --json`.
        let ready = std::env::var("FAKEAGENT_LOGGED_IN").map(|v| v != "0").unwrap_or(true);
        println!("{}", serde_json::json!({"status": if ready { "ready" } else { "not_ready" }, "provider": "anthropic", "authType": "oauth"}));
        exit(if ready { 0 } else { 1 });
    }
    if args.first().map(String::as_str) == Some("auth") {
        // `claude auth status --json`. FAKEAGENT_LOGGED_IN=0 simulates a signed-out CLI.
        let logged_in = std::env::var("FAKEAGENT_LOGGED_IN").map(|v| v != "0").unwrap_or(true);
        println!("{}", serde_json::json!({"loggedIn": logged_in, "authMethod": "fakeagent", "apiProvider": "firstParty"}));
        exit(if logged_in { 0 } else { 1 });
    }
    if has("app-server") {
        codex::run();
        return;
    }
    // pi: `--mode rpc` (long-lived) and `--mode json` (one-shot).
    if args.windows(2).any(|w| w[0] == "--mode" && (w[1] == "rpc" || w[1] == "json")) {
        exit(pi::run(&args));
    }
    if has("-p") || has("--print") {
        exit(agent::run(&args));
    }
    eprintln!("fakeagent: expected `-p` (claude stream-json), `--mode rpc|json` (pi), `--version` or `auth ...`");
    exit(2);
}
