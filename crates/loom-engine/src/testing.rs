//! Test support shared by `loom-core` and `loom-app` tests: wrap a provider so every process it
//! spawns gets extra environment variables. This is how tests point the real adapter at
//! `fakeagent` with a per-test scenario and log directory without touching the process-global
//! environment (tests run in parallel).

use crate::{AgentEvent, Cancel, Caps, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd};
use std::sync::Arc;

pub struct WithEnv {
    pub inner: Arc<dyn Provider>,
    pub env: Vec<(String, String)>,
}

impl WithEnv {
    pub fn new(inner: Arc<dyn Provider>, env: &[(&str, &str)]) -> WithEnv {
        WithEnv { inner, env: env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect() }
    }
}

impl Provider for WithEnv {
    fn id(&self) -> &'static str {
        self.inner.id()
    }
    fn probe(&self) -> Probe {
        self.inner.probe()
    }
    fn caps(&self) -> Caps {
        self.inner.caps()
    }
    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        let mut spec = spec.clone();
        spec.env.extend(self.env.iter().cloned());
        self.inner.oneshot(&spec, sink, on_spawn)
    }
    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        let mut spec = spec.clone();
        spec.env.extend(self.env.iter().cloned());
        self.inner.open(&spec, sink)
    }
    fn session_store(&self) -> Option<crate::sessions::SessionStore> {
        self.inner.session_store()
    }
}
