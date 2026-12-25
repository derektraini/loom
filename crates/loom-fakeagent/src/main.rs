//! `fakeagent`: a deterministic stand-in for the `pi` CLI.
//!
//! It speaks pi 1.7.0's RPC (`--mode rpc`) and one-shot JSON (`--mode json`) formats, driven by a
//! scenario file instead of a model. See `README.md` in this crate for the scenario format.

mod pi;
mod scenario;
mod store;

use std::process::exit;

/// What `--version` prints; override with `FAKEAGENT_VERSION` to test the "too old" path.
const VERSION: &str = "1.7.0";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--version") || has("-v") {
        println!("{}", std::env::var("FAKEAGENT_VERSION").unwrap_or_else(|_| VERSION.to_string()));
        return;
    }
    if has("--list-models") {
        println!("provider model context max-out thinking images");
        println!("anthropic claude-opus-5-5 1M 128K yes yes");
        println!("anthropic claude-haiku-5-5 1M 128K yes yes");
        return;
    }
    if args.first().map(String::as_str) == Some("auth") && args.get(1).map(String::as_str) == Some("check") {
        // `pi auth check --provider anthropic --json`.
        let ready = std::env::var("FAKEAGENT_LOGGED_IN").map(|v| v != "0").unwrap_or(true);
        println!("{}", serde_json::json!({"status": if ready { "ready" } else { "not_ready" }, "provider": "anthropic", "authType": "oauth"}));
        exit(if ready { 0 } else { 1 });
    }
    // pi: `--mode rpc` (long-lived) and `--mode json` (one-shot).
    if args.windows(2).any(|w| w[0] == "--mode" && (w[1] == "rpc" || w[1] == "json")) {
        exit(pi::run(&args));
    }
    eprintln!("fakeagent: expected `--mode rpc|json`, `--version`, `--list-models` or `auth check`");
    exit(2);
}
