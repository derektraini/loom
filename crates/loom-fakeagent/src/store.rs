//! Things that outlive one fakeagent process: the invocation log and per-session state.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

fn write_atomic(path: &Path, value: &Value) {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let ok = fs::File::create(&tmp).and_then(|mut f| f.write_all(serde_json::to_string_pretty(value).unwrap_or_default().as_bytes())).is_ok();
    if ok {
        let _ = fs::rename(&tmp, path);
    }
}

/// `$FAKEAGENT_LOG/<n>.json`, one per invocation, rewritten as input arrives so a test can read
/// it while the process is still running (or after it was killed).
pub struct InvocationLog {
    path: Option<PathBuf>,
    pub n: u64,
    data: Value,
}

impl InvocationLog {
    pub fn open(argv: &[String]) -> InvocationLog {
        // Only the LOOM_* variables Loom sets on purpose.
        let env: serde_json::Map<String, Value> = std::env::vars().filter(|(k, _)| k.starts_with("LOOM_") || k == "AI_AGENT").map(|(k, v)| (k, Value::String(v))).collect();
        let mut log = InvocationLog {
            path: None,
            n: 0,
            data: json!({
                "argv": argv,
                "cwd": std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default(),
                "env": env,
                "pid": std::process::id(),
                "stdin": [],
                "permissions": [],
            }),
        };
        if let Some(dir) = std::env::var_os("FAKEAGENT_LOG").filter(|d| !d.is_empty()).map(PathBuf::from) {
            let _ = fs::create_dir_all(&dir);
            // `create_new` makes the numbering safe when several fakeagents start at once.
            for n in 1..100_000u64 {
                let path = dir.join(format!("{n}.json"));
                if fs::OpenOptions::new().write(true).create_new(true).open(&path).is_ok() {
                    log.n = n;
                    log.path = Some(path);
                    break;
                }
            }
        }
        log.data["n"] = json!(log.n);
        log.flush();
        log
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.data[key] = value;
        self.flush();
    }

    pub fn push(&mut self, key: &str, value: Value) {
        if let Some(list) = self.data[key].as_array_mut() {
            list.push(value);
        } else {
            self.data[key] = json!([value]);
        }
        self.flush();
    }

    fn flush(&self) {
        if let Some(path) = &self.path {
            write_atomic(path, &self.data);
        }
    }
}

/// `$FAKEAGENT_LOG/state`, else a shared temp directory.
pub fn state_dir() -> PathBuf {
    let log = std::env::var_os("FAKEAGENT_LOG").filter(|d| !d.is_empty()).map(PathBuf::from);
    let dir = log.map(|d| d.join("state")).unwrap_or_else(|| std::env::temp_dir().join("fakeagent-state"));
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Per-session counters that survive a respawn with `--resume`.
pub struct SessionState {
    path: PathBuf,
    pub existed: bool,
    /// User messages handled so far.
    pub turns: u64,
    /// Cumulative `total_cost_usd` for the session id.
    pub cost: f64,
}

impl SessionState {
    pub fn load(session_id: &str) -> SessionState {
        let safe: String = session_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let path = state_dir().join(format!("{safe}.json"));
        let v: Option<Value> = fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok());
        SessionState {
            existed: v.is_some(),
            turns: v.as_ref().and_then(|v| v["turns"].as_u64()).unwrap_or(0),
            cost: v.as_ref().and_then(|v| v["cost"].as_f64()).unwrap_or(0.0),
            path,
        }
    }

    pub fn save(&self) {
        write_atomic(&self.path, &json!({"turns": self.turns, "cost": self.cost}));
    }
}

/// How many invocations (this one included) received exactly `text` for `role`.
pub fn bump_attempt(role: &str, text: &str) -> u64 {
    // FNV-1a: stable across runs, unlike the std hasher.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in role.bytes().chain([0u8]).chain(text.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let dir = state_dir().join("attempts");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(format!("{h:016x}"));
    let n = fs::read_to_string(&path).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0) + 1;
    let _ = fs::write(&path, n.to_string());
    n
}

/// Write `content` to `path`, creating parent directories as needed.
pub fn write_file(path: &Path, content: &str) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, content);
}
