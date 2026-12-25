//! pi's own session files, in their real on-disk format, so true resume can be proved without the
//! real CLI: a first line `{"type":"session","version":3,"id","timestamp","cwd"}`, then `message`
//! entries. The fake reads and appends only to a file named by `--session`.

use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn append(path: &Path, lines: &[Value]) {
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        for l in lines {
            let _ = writeln!(f, "{l}");
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct PiRecord {
    pub id: String,
    pub cwd: String,
    pub user_messages: u64,
    /// Sum of the assistant messages' `usage.cost.total`: what `get_session_stats` reports.
    pub cost: f64,
}

pub fn read_pi(path: &Path) -> Option<PiRecord> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let head = lines.next().filter(|h| h["type"] == "session")?;
    let mut r = PiRecord { id: head["id"].as_str()?.to_owned(), cwd: head["cwd"].as_str().unwrap_or("").to_owned(), ..PiRecord::default() };
    for v in lines.filter(|v| v["type"] == "message") {
        match v["message"]["role"].as_str() {
            Some("user") => r.user_messages += 1,
            Some("assistant") => r.cost += v["message"]["usage"]["cost"]["total"].as_f64().unwrap_or(0.0),
            _ => {}
        }
    }
    Some(r)
}

fn pi_message(role: &str, text: &str, ts: i64, cost: f64) -> Value {
    let mut m = json!({"role": role, "content": [{"type": "text", "text": text}], "timestamp": ts * 1000});
    if role == "assistant" {
        m["usage"] = json!({"input": 100, "output": 20, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 120, "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": cost}});
        m["stopReason"] = json!("stop");
        m["model"] = json!("pi-fake-1");
    }
    json!({"type": "message", "id": format!("{role}-{ts}-{}", text.len()), "parentId": null, "timestamp": "2026-11-29T00:00:00.000Z", "message": m})
}

/// One pi turn appended to a session file.
pub fn pi_turn(path: &Path, ts: i64, user: &str, reply: &str, cost: f64) {
    append(path, &[pi_message("user", user, ts, 0.0), pi_message("assistant", reply, ts + 1, cost)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_appended_to_a_session_file_reads_back_and_other_files_do_not() {
        let dir = std::env::temp_dir().join(format!("loom-fakeagent-native-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let path = dir.join("session.jsonl");
        append(&path, &[json!({"type": "session", "version": 3, "id": "s1", "cwd": "/w"})]);
        pi_turn(&path, 10, "hello", "hi", 0.25);
        pi_turn(&path, 20, "again", "yes", 0.5);
        let record = read_pi(&path);
        fs::write(&path, "{\"type\":\"message\"}\n").unwrap();
        let headless = read_pi(&path);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(record, Some(PiRecord { id: "s1".into(), cwd: "/w".into(), user_messages: 2, cost: 0.75 }));
        assert_eq!(headless, None, "a file that does not start with a session line is not a session");
    }
}
