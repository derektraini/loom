//! Local Codex workers use the app-server v2 protocol over the child's standard pipes.
mod events;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

use crate::proc::{self, Proc, SpawnSpec};
use crate::resolve::{self, Resolved};
use crate::{
    AgentEvent, Cancel, Caps, Decision, Delivery, EventSink, Oneshot, Probe, Provider, Session,
    SessionSpec, TurnEnd,
};

pub struct Codex {
    bin: Option<Resolved>,
}

impl Codex {
    pub fn resolve() -> Self {
        Self::resolve_with_config(None)
    }

    pub fn resolve_with_config(config_bin: Option<&Path>) -> Self {
        Self {
            bin: resolve::resolve_bin("codex", "LOOM_CODEX_BIN", config_bin),
        }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            bin: Some(Resolved {
                path: path.into(),
                source: "config".into(),
            }),
        }
    }
}

/// Keep project-wide libraries and sibling repositories outside the extra writable roots.
/// Even in auto mode, Codex runs inside its own sandbox.
fn policies(spec: &SessionSpec) -> Result<(&'static str, &'static str, Value)> {
    let mode = spec.permission_mode.as_str();
    let approval = match mode {
        "plan" | "dontAsk" => "never",
        "auto" => "on-request",
        "" | "manual" | "acceptEdits" => "untrusted",
        _ => bail!("Unknown Codex worker permission mode: {mode}"),
    };
    if matches!(mode, "manual" | "plan") {
        return Ok((
            approval,
            "read-only",
            json!({"type":"readOnly","networkAccess":false}),
        ));
    }
    let mut writable = vec![spec.cwd.clone()];
    if let Some((_, path)) = spec
        .env
        .iter()
        .rev()
        .find(|(name, _)| name == "LOOM_OUTBOX")
    {
        let outbox = PathBuf::from(path);
        if spec.add_dirs.contains(&outbox) && outbox.is_absolute() {
            writable.push(outbox);
        }
    }
    Ok((
        approval,
        "workspace-write",
        json!({
            "type":"workspaceWrite","writableRoots":writable,"networkAccess":false,
            "excludeTmpdirEnvVar":true,"excludeSlashTmp":true
        }),
    ))
}

impl Provider for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn probe(&self) -> Probe {
        crate::codex_probe::probe(self.bin.as_ref())
    }

    fn caps(&self) -> Caps {
        Caps {
            structured_output: false,
            permission_prompts: true,
            steer_mid_turn: true,
            efforts: &["low", "medium", "high", "xhigh"],
            cost_reported: false,
        }
    }

    fn oneshot(
        &self,
        _: &Oneshot,
        _: &mut dyn FnMut(AgentEvent),
        _: &mut dyn FnMut(Arc<dyn Cancel>),
    ) -> Result<TurnEnd> {
        bail!("Codex currently supports worker threads only")
    }

    fn open(&self, spec: &SessionSpec, sink: EventSink) -> Result<Box<dyn Session>> {
        let bin = self
            .bin
            .as_ref()
            .context("Codex CLI not found (set LOOM_CODEX_BIN or install Codex)")?;
        ensure!(
            spec.max_budget_usd.is_none(),
            "Codex cannot enforce the configured dollar budget"
        );
        let (approval, sandbox, turn_policy) = policies(spec)?;
        let mut params = json!({"cwd":spec.cwd,"approvalPolicy":approval,"approvalsReviewer":"user","sandbox":sandbox});
        if !spec.model.is_empty() {
            params["model"] = json!(spec.model);
        }
        if let Some(path) = &spec.brief_file {
            params["developerInstructions"] =
                json!(std::fs::read_to_string(path).context("reading Codex thread brief")?);
        }
        if spec.resume {
            params["threadId"] = json!(spec.native_id);
            // Resuming uses server-side history. Avoid returning the entire transcript over stdout.
            params["excludeTurns"] = json!(true);
        }
        let child = proc::spawn(&SpawnSpec {
            bin: bin.path.clone(),
            args: vec!["app-server".into()],
            cwd: Some(spec.cwd.clone()),
            env: spec.env.clone(),
            ..SpawnSpec::default()
        })?;
        let writer = Arc::new(Mutex::new(Some(child.stdin)));
        let (replies, rx) = mpsc::channel();
        let handler = events::Handler::new(replies, writer.clone());
        let approvals = handler.approvals.clone();
        let pending_steer = handler.pending_steer.clone();
        let reader = proc::pump(
            child.proc.clone(),
            child.stdout,
            child.stderr,
            Box::new(handler),
            sink,
        );
        let mut session = CodexSession {
            proc: child.proc,
            writer,
            reader: Some(reader),
            replies: rx,
            sequence: 0,
            thread: String::new(),
            turn: String::new(),
            turn_policy,
            effort: spec.effort.clone(),
            approvals,
            pending_steer,
        };
        session.call("initialize", json!({"clientInfo":{"name":"loom","title":"Loom","version":env!("CARGO_PKG_VERSION")}}))?;
        write(&session.writer, &json!({"method":"initialized"}))?;
        let result = session.call(
            if spec.resume {
                "thread/resume"
            } else {
                "thread/start"
            },
            params,
        )?;
        let id = result["thread"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Codex returned no thread ID")?;
        ensure!(
            !spec.resume || id == spec.native_id,
            "Codex resumed a different thread"
        );
        session.thread = id.to_owned();
        Ok(Box::new(session))
    }
}

type Writer = Arc<Mutex<Option<ChildStdin>>>;

fn write(writer: &Writer, message: &Value) -> Result<()> {
    let mut guard = writer.lock().unwrap();
    let stdin = guard.as_mut().context("Codex stdin is closed")?;
    serde_json::to_writer(&mut *stdin, message)?;
    stdin.write_all(b"\n")?;
    stdin.flush()?;
    Ok(())
}

struct CodexSession {
    proc: Arc<Proc>,
    writer: Writer,
    reader: Option<JoinHandle<()>>,
    replies: mpsc::Receiver<(u64, Value)>,
    sequence: u64,
    thread: String,
    turn: String,
    turn_policy: Value,
    effort: String,
    approvals: events::Approvals,
    pending_steer: Arc<AtomicU64>,
}

impl CodexSession {
    /// Only the session owner issues requests. Notifications and server requests are dispatched
    /// independently by the reader, including while waiting for one of these acknowledgements.
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.sequence += 1;
        if method == "turn/steer" {
            self.pending_steer.store(self.sequence, Ordering::SeqCst);
        }
        let sent = write(
            &self.writer,
            &json!({"id":self.sequence,"method":method,"params":params}),
        );
        if let Err(error) = sent {
            self.proc.terminate_async();
            return Err(error);
        }
        let (id, mut msg) = self
            .replies
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| {
                self.proc.terminate_async();
                anyhow::anyhow!("Codex {method} did not reply: {e}")
            })?;
        ensure!(
            id == self.sequence,
            "Unexpected Codex response ID for {method}"
        );
        if let Some(err) = msg.get("error") {
            bail!(
                "Codex {method}: {}",
                err["message"].as_str().unwrap_or("request failed")
            );
        }
        msg.get_mut("result")
            .map(Value::take)
            .context("Codex reply has no result")
    }
}

impl Session for CodexSession {
    fn native_id(&self) -> Option<&str> {
        Some(&self.thread)
    }

    fn send(&mut self, text: &str, mode: Delivery) -> Result<()> {
        let input = json!([{"type":"text","text":text}]);
        match mode {
            Delivery::Now => {
                let mut p =
                    json!({"threadId":self.thread,"input":input,"sandboxPolicy":self.turn_policy});
                if !self.effort.is_empty() {
                    p["effort"] = json!(self.effort);
                }
                let result = self.call("turn/start", p)?;
                self.turn = result["turn"]["id"]
                    .as_str()
                    .context("Codex returned no turn ID")?
                    .to_owned();
            }
            Delivery::Steer => {
                self.call(
                    "turn/steer",
                    json!({"threadId":self.thread,"expectedTurnId":self.turn,"input":input}),
                )?;
            }
            Delivery::FollowUp => bail!("Queue Codex follow-ups until the current turn completes"),
        }
        Ok(())
    }

    fn answer_permission(&mut self, req: &str, decision: Decision) -> Result<()> {
        let answer = match decision {
            Decision::AllowOnce => "accept",
            Decision::AllowSession { .. } => "acceptForSession",
            Decision::Deny { .. } => "decline",
            Decision::Answer { .. } => bail!("Codex expected an approval decision"),
        };
        let mut pending = self.approvals.lock().unwrap();
        let approval = pending
            .get(req)
            .context("Codex approval is no longer pending")?;
        ensure!(
            answer != "acceptForSession" || approval.allow_session,
            "Codex requires an individual decision for this request"
        );
        write(
            &self.writer,
            &json!({"id":approval.id, "result":{"decision":answer}}),
        )?;
        pending.remove(req);
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        self.call(
            "turn/interrupt",
            json!({"threadId":self.thread,"turnId":self.turn}),
        )?;
        Ok(())
    }
    fn close(&mut self) {
        self.writer.lock().unwrap().take();
        if self.proc.wait_timeout(Duration::from_secs(5)).is_none() {
            self.proc.terminate();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
    fn pgid(&self) -> i32 {
        self.proc.pgid()
    }
    fn is_alive(&mut self) -> bool {
        self.proc.is_alive()
    }
}

impl Drop for CodexSession {
    fn drop(&mut self) {
        self.writer.lock().unwrap().take();
        self.proc.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_worktree_and_designated_outbox_become_writable() {
        let mut spec = SessionSpec {
            cwd: "/work/tree".into(),
            add_dirs: vec![
                "/data/library".into(),
                "/data/outbox".into(),
                "/repo/sibling".into(),
            ],
            env: vec![("LOOM_OUTBOX".into(), "/data/outbox".into())],
            ..Default::default()
        };
        for (mode, approval) in [
            ("acceptEdits", "untrusted"),
            ("dontAsk", "never"),
            ("auto", "on-request"),
        ] {
            spec.permission_mode = mode.into();
            let (ask, sandbox, policy) = policies(&spec).unwrap();
            assert_eq!((ask, sandbox), (approval, "workspace-write"));
            assert_eq!(
                policy["writableRoots"],
                json!(["/work/tree", "/data/outbox"])
            );
            assert_eq!(policy["networkAccess"], false);
        }
        for mode in ["manual", "plan"] {
            spec.permission_mode = mode.into();
            let (_, sandbox, policy) = policies(&spec).unwrap();
            assert_eq!(sandbox, "read-only");
            assert_eq!(policy, json!({"type":"readOnly","networkAccess":false}));
        }
        spec.permission_mode = "unknown".into();
        assert!(policies(&spec).is_err());
    }
}
