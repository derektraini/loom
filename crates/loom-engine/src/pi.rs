//! `pi` adapter. Stub until M8: resolution, probe and caps work; running turns does not.
//!
//! Planned wire format (from pi 1.7.0 docs, unverified live): `pi --mode rpc` long-lived JSONL for
//! threads, `pi --mode json --no-session` for the coordinator. pi has no per-tool permission
//! prompts and no JSON-schema output, hence the caps below.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::event::AgentEvent;
use crate::resolve::{self, Resolved};
use crate::{Cancel, Caps, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd};

pub const BIN_ENV: &str = "LOOM_PI_BIN";
const NOT_IMPLEMENTED: &str = "pi adapter not implemented yet (M8)";

#[derive(Clone, Debug)]
pub struct Pi {
    bin: Option<Resolved>,
}

impl Pi {
    /// `LOOM_PI_BIN` → PATH → login-shell PATH → common prefixes.
    pub fn resolve() -> Self {
        Self::resolve_with_config(None)
    }

    pub fn resolve_with_config(config_bin: Option<&Path>) -> Self {
        Pi { bin: resolve::resolve_bin("pi", BIN_ENV, config_bin) }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Pi { bin: Some(Resolved { path: path.into(), source: "config".into() }) }
    }

    pub fn bin(&self) -> Option<&Resolved> {
        self.bin.as_ref()
    }
}

impl Provider for Pi {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn probe(&self) -> Probe {
        let mut p = Probe { provider: "pi".into(), ..Default::default() };
        let Some(bin) = &self.bin else {
            p.problems.push("not installed".into());
            return p;
        };
        p.path = Some(bin.path.clone());
        p.source = bin.source.clone();
        if !resolve::is_executable(&bin.path) {
            p.problems.push(format!("not an executable file: {}", bin.path.display()));
            return p;
        }
        match crate::proc::run_capture(&bin.path, &["--version"], Duration::from_secs(15)) {
            Ok((_, out)) => p.version = out.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string),
            Err(e) => p.problems.push(format!("--version failed: {e}")),
        }
        // Sign-in is checked in M8 (`pi auth check --provider anthropic --json`).
        p
    }

    fn caps(&self) -> Caps {
        Caps { structured_output: false, permission_prompts: false, steer_mid_turn: true, efforts: &["off", "low", "medium", "high", "max"], cost_reported: true }
    }

    fn oneshot(&self, _spec: &Oneshot, _sink: &mut dyn FnMut(AgentEvent), _on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        anyhow::bail!(NOT_IMPLEMENTED)
    }

    fn open(&self, _spec: &SessionSpec, _sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        anyhow::bail!(NOT_IMPLEMENTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_reports_not_installed_and_refuses_to_run() {
        let pi = Pi { bin: None };
        let probe = pi.probe();
        assert_eq!(probe.problems, vec!["not installed".to_string()]);
        assert!(!probe.usable());
        assert!(!pi.caps().structured_output && !pi.caps().permission_prompts);
        let err = pi.open(&SessionSpec::default(), Box::new(|_| {})).err().unwrap();
        assert_eq!(err.to_string(), NOT_IMPLEMENTED);
        let err = pi.oneshot(&Oneshot::default(), &mut |_| {}, &mut |_| {}).err().unwrap();
        assert_eq!(err.to_string(), NOT_IMPLEMENTED);
    }
}
