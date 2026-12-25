//! pi's own session store, in its real on-disk format, so true resume can be proved without the
//! real CLI.
//!
//! - pi 1.7.0: `<agent dir>/sessions/--<cwd, leading '/' dropped, '/' '\' ':' as '-'>--/<timestamp>_<id>.jsonl`,
//!   first line `{"type":"session","version":3,"id","timestamp","cwd"}`, then `message` entries.
//!
//! The fake CLI writes here only when the store is named explicitly (`PI_CODING_AGENT_DIR`); it
//! never falls back to the real `~/.pi`.

use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// pi's folder name for a working directory.
pub fn pi_folder(cwd: &str) -> String {
    let trimmed = cwd.strip_prefix('/').or_else(|| cwd.strip_prefix('\\')).unwrap_or(cwd);
    format!("--{}--", trimmed.chars().map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c }).collect::<String>())
}

/// `2026-11-29T18:27:37.442Z` for unix seconds (UTC), without a date library.
pub fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn append(path: &Path, lines: &[Value]) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        for l in lines {
            let _ = writeln!(f, "{l}");
        }
    }
}

// ---- pi -----------------------------------------------------------------------------------------

pub fn pi_dir(root: &Path, cwd: &str) -> PathBuf {
    root.join("sessions").join(pi_folder(cwd))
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
    json!({"type": "message", "id": format!("{role}-{ts}-{}", text.len()), "parentId": null, "timestamp": iso(ts), "message": m})
}

/// One pi turn appended to a session file.
pub fn pi_turn(path: &Path, ts: i64, user: &str, reply: &str, cost: f64) {
    append(path, &[pi_message("user", user, ts, 0.0), pi_message("assistant", reply, ts + 1, cost)]);
}

/// Start a fresh pi session file for a process that was given no `--session` (what the real CLI
/// does in its default store).
pub fn new_pi_session(root: &Path, cwd: &str, id: &str) -> PathBuf {
    let ts = now_secs();
    let path = pi_dir(root, cwd).join(format!("{}_{id}.jsonl", iso(ts).replace([':', '.'], "-")));
    append(&path, &[json!({"type": "session", "version": 3, "id": id, "timestamp": iso(ts), "cwd": cwd})]);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_match_the_real_clis() {
        assert_eq!(pi_folder("/Volumes/Build/loom/scratch/q3-probe/pi"), "--Volumes-Build-loom-scratch-q3-probe-pi--");
        assert_eq!(pi_folder("/a/b_c.d"), "--a-b_c.d--");
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_796_005_657), "2026-11-30T02:27:37.000Z");
    }
}
