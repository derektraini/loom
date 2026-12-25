//! Coordinator turns: a prioritized input queue, one stateless one-shot at a time, and the
//! executor that validates every action before acting (amendments A1, A4, A5).

use super::*;
use crate::coordinator::envelope::{self, Action, Envelope};
use crate::coordinator::prompt::{self, Event, Packet, ReadDigestItem};
use crate::thread_fsm::Ev;
use loom_engine::{Effort, EndReason, Oneshot};
use serde_json::json;

/// Where an action stands in the ledger: `Intent` before executing, `Done` after. An `Intent`
/// with no `Done` is uncertain; recovery marks it `Uncertain` and never retries it.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DispatchState {
    Intent,
    Done,
    Uncertain,
}

/// One row of `dispatch.jsonl`: the idempotency ledger for coordinator actions.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct DispatchRow {
    pub key: String,
    #[serde(default)]
    pub action: String,
    pub state: DispatchState,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub ts: i64,
}

/// Why a coordinator turn produced no envelope. It prints as the `problem` the journal and the
/// repair prompt carry.
#[derive(PartialEq)]
enum TurnFailure {
    Interrupted,
    BadEnvelope { detail: String, raw: String },
    Error(String),
}

impl std::fmt::Display for TurnFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            TurnFailure::Interrupted => f.write_str("interrupted"),
            TurnFailure::BadEnvelope { detail, .. } => f.write_str(detail),
            TurnFailure::Error(e) => f.write_str(e),
        }
    }
}

impl TurnFailure {
    fn raw_output(&self) -> Option<&str> {
        match self {
            TurnFailure::BadEnvelope { raw, .. } if !raw.is_empty() => Some(raw.as_str()),
            TurnFailure::BadEnvelope { .. } | TurnFailure::Interrupted | TurnFailure::Error(_) => None,
        }
    }
}

fn bad_envelope_failure(end: &TurnEnd) -> TurnFailure {
    let raw = end.structured.as_ref().map(|v| clip(&v.to_string(), 1_200)).unwrap_or_else(|| clip(end.final_text.trim(), 1_200));
    let detail = if raw.is_empty() {
        "the reply was empty; expected a JSON object with \"say\" and \"actions\""
    } else if end.structured.is_some() {
        "the structured tool payload was not a valid envelope (expected string \"say\" and array \"actions\")"
    } else {
        "the reply was not a valid envelope (no JSON object with \"say\" and \"actions\" found)"
    };
    TurnFailure::BadEnvelope { detail: detail.to_owned(), raw }
}

const MAX_HOPS: u8 = 2;
/// Bounded read-only tool-use turn cap for Coordinator `Oneshot` runs.
const COORD_MAX_TOOL_TURNS: u32 = 6;
/// Total character budget across all digests in a single batched read hop (`Event::ReadBatch`).
/// Short digests keep their full length and free up budget for longer digests in the same batch.
const BATCH_DIGEST_TOTAL_CHARS: usize = 16_000;

enum GithubJob {
    List { repos: Vec<(String, PathBuf)> },
    Detail { repo_name: String, repo_path: PathBuf, target_ref: String, hint: Option<String> },
}

fn run_github_job(job: GithubJob, gh_bin: Option<&std::path::Path>) -> String {
    match job {
        GithubJob::List { repos } => {
            let results = crate::pr::list_open_prs_many(&repos, crate::pr::MAX_OPEN_PRS_PER_REPO, gh_bin);
            crate::pr::format_pr_list_digest(&results)
        }
        GithubJob::Detail { repo_name, repo_path, target_ref, hint } => {
            let res = crate::pr::inspect_pr(&repo_path, &target_ref, gh_bin);
            crate::pr::format_pr_detail_digest(&repo_name, &res, hint.as_deref())
        }
    }
}

pub(crate) struct PendingReadBatch {
    sync_items: Vec<(usize, ReadDigestItem)>,
    github_jobs: Vec<(usize, String, GithubJob)>,
    seen_keys: std::collections::HashSet<String>,
    labels: Vec<String>,
    all_memory: bool,
    next_slot: usize,
}

impl PendingReadBatch {
    pub(crate) fn new() -> Self {
        Self { sync_items: Vec::new(), github_jobs: Vec::new(), seen_keys: std::collections::HashSet::new(), labels: Vec::new(), all_memory: true, next_slot: 0 }
    }
    fn alloc_slot(&mut self) -> usize { let slot = self.next_slot; self.next_slot += 1; slot }
    fn is_empty(&self) -> bool { self.sync_items.is_empty() && self.github_jobs.is_empty() }
}

impl Hub {
    /// A project made without a goal takes its first message as the goal, so the sidebar, the
    /// coordinator and every thread's brief have one.
    fn adopt_goal(&mut self, slug: &str, text: &str) {
        let first = self.projects.get(slug).is_some_and(|p| p.meta.goal.trim().is_empty() && p.held.is_empty() && !p.conv.iter().any(|e| matches!(e.body, ConvBody::User { .. })));
        if !first {
            return;
        }
        // A dropped or pasted file's path is an attachment, not part of the goal.
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut words = text.to_owned();
        for path in crate::attach::find_paths(text, home.as_deref()) {
            words = words.replace(&path.display().to_string(), "");
            if let Some(rel) = home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
                words = words.replace(&format!("~/{}", rel.display()), "");
            }
        }
        let words = words.replace("''", "").replace("\"\"", "");
        if let Some(goal) = goal_from(&words) {
            let _ = self.update_project(slug, ProjectEdit::Goal(goal));
        }
    }

    fn push_user(&mut self, slug: &str, text: String, attachments: Vec<String>) {
        // Persist first: the message is on disk before any turn is queued for it.
        let n = self.conv_push(slug, ConvBody::User { text: text.clone(), attachments: attachments.clone() });
        self.enqueue(slug, Event::UserMessage { id: format!("m-{n}"), text, attachments }, Some(format!("m-{n}")), 0, 0);
    }

    /// Copy the files a message names into the project's attachments folder, as soon as it is
    /// sent or queued (a pasted image sits in a temp folder). Returns the lines that describe
    /// them. The message text is stored as typed; the coordinator's turn gets the lines under
    /// it as an attachment note, so its instructions never reach the chat or the history.
    fn capture_attachments(&self, slug: &str, text: &str) -> Vec<String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let memory = self.eff_of(slug).is_some_and(|e| e.memory_enabled);
        crate::attach::attach(&self.store.project_dir(slug), text, home.as_deref(), memory)
    }

    /// A composer message with a send mode. The coordinator is a one-shot process per turn, so
    /// it cannot be steered: while it is running another user message, `Steer` and `Queue` hold
    /// the message (listed, removable) until it is free; `Interrupt` stops the turn in flight and
    /// sends at once. When only a background turn (`ThreadReports`, `CatchUp`) is running,
    /// `Steer` (Enter) preempts and re-queues that background turn
    /// so the user never waits behind routine reports (F2). `Now` enqueues behind the turn.
    pub(crate) fn send_user(&mut self, slug: &str, text: String, mode: SendMode) {
        let text = text.trim().to_owned();
        if text.is_empty() || !self.accepting(slug) {
            return;
        }
        let attachments = self.capture_attachments(slug, &text);
        self.adopt_goal(slug, &text);
        let Some(p) = self.projects.get(slug) else { return };
        let running = p.coord.is_some() || p.read_batch_in_flight.is_some();
        let running_background = p.coord.as_ref().is_some_and(|r| r.q.origin == Origin::App)
            || p.read_batch_in_flight.as_ref().is_some_and(|g| g.origin == Origin::App);
        let busy = running || !p.queue.is_empty();
        match mode {
            SendMode::Interrupt if running => {
                // Release any earlier held messages first so chronological order is preserved.
                if self.projects.get(slug).is_some_and(|p| !p.held.is_empty()) {
                    self.release_held(slug);
                }
                // Persist and queue the new message first, so it is what the coordinator picks
                // up when the stopped turn is cleared.
                let n = self.conv_push(slug, ConvBody::User { text: text.clone(), attachments: attachments.clone() });
                self.queue_push(slug, Event::UserMessage { id: format!("m-{n}"), text, attachments }, Some(format!("m-{n}")), 0, 0, Origin::User, 0, Vec::new());
                self.stop_coordinator(slug, "Stopped to send your next message.");
            }
            SendMode::Steer if running_background => {
                // Release any earlier held messages first so Queue-then-Steer keeps strict order
                // (earlier held message gets lower `n` and `seq`, running ahead of this Steer).
                if self.projects.get(slug).is_some_and(|p| !p.held.is_empty()) {
                    self.release_held(slug);
                }
                // Preempt the background report/schedule turn quietly and put it back in the queue
                // so no reports are lost, then run the user's message immediately.
                let n = self.conv_push(slug, ConvBody::User { text: text.clone(), attachments: attachments.clone() });
                self.queue_push(slug, Event::UserMessage { id: format!("m-{n}"), text, attachments }, Some(format!("m-{n}")), 0, 0, Origin::User, 0, Vec::new());
                if let Some(q) = self.cancel_coord(slug, Some("preempted"))
                    && let Some(p) = self.projects.get_mut(slug) {
                        p.queue.push(q);
                    }
                self.pump(slug);
                self.emit_coord(slug);
            }
            SendMode::Steer | SendMode::Queue if busy => {
                let now = self.now();
                let Some(p) = self.projects.get_mut(slug) else { return };
                let id = p.held.iter().map(|h| h.id).max().unwrap_or(0) + 1;
                p.held.push(HeldMessage { id, text, ts: now, attachments });
                self.save_held(slug);
            }
            SendMode::Steer | SendMode::Interrupt | SendMode::Queue | SendMode::Now => self.push_user(slug, text, attachments),
        }
    }

    fn save_held(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug)
            && let Err(e) = self.store.write_json(&self.store.project_dir(slug).join("coordinator/held.json"), &p.held)
        {
            self.toast(format!("Could not save queued coordinator messages: {e}"));
        }
        self.emit_coord_queue(slug);
    }

    pub(crate) fn emit_coord_queue(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            self.emit(UiEvent::CoordQueue { slug: slug.to_owned(), items: p.held.clone() });
        }
    }

    pub(crate) fn remove_held(&mut self, slug: &str, id: u64) {
        if let Some(p) = self.projects.get_mut(slug) {
            p.held.retain(|h| h.id != id);
        }
        self.save_held(slug);
    }

    /// The coordinator is free: the messages queued behind it enter the conversation, in order.
    fn release_held(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let held = std::mem::take(&mut p.held);
        for h in held {
            // Persist first, as for any user message, keeping the original send timestamp.
            let n = self.conv_push_at(slug, h.ts, ConvBody::User { text: h.text.clone(), attachments: h.attachments.clone() });
            self.queue_push(slug, Event::UserMessage { id: format!("m-{n}"), text: h.text, attachments: h.attachments }, Some(format!("m-{n}")), 0, 0, Origin::User, 0, Vec::new());
        }
        self.save_held(slug);
    }

    pub(crate) fn enqueue(&mut self, slug: &str, event: Event, id: Option<String>, hop: u8, attempt: u8) {
        let origin = match &event {
            Event::UserMessage { .. } | Event::Repair { .. } => Origin::User,
            Event::ThreadReports { .. }
            | Event::CatchUp { .. }
            | Event::ProjectCreated
            | Event::ThreadDigest { .. }
            | Event::GithubDigest { .. }
            | Event::ReadBatch { .. }
            | Event::RemoteOpDone { .. }
            | Event::ProjectQueryDone { .. } => Origin::App,
        };
        self.queue_push(slug, event, id, hop, attempt, origin, 0, Vec::new());
        self.pump(slug);
    }

    /// Add an event to the queue without starting a turn (used from inside the executor, so the
    /// next turn is assembled only after every action of the current envelope has run).
    #[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
    pub(crate) fn queue_push(&mut self, slug: &str, event: Event, id: Option<String>, hop: u8, attempt: u8, origin: Origin, inbox_taken: usize, friction_taken: Vec<FrictionEntry>) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.seq += 1;
        let id = id.unwrap_or_else(|| format!("r-{}-{}", p.turn_seq, p.seq));
        let from_project_query = matches!(event, Event::ProjectQueryDone { .. });
        p.queue.push(QueuedEvent { seq: p.seq, event, id, hop, attempt, origin, inbox_taken, inbox_skip: 0, friction_taken, told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query });
    }

    fn assemble_coord_turn(&self, slug: &str, event: &Event, hop: u8, repair_note: Option<&str>, now: i64) -> Option<(String, String, prompt::PromptBreakdown, usize, u64)> {
        let memory = self.memory(slug);
        let library = self.library(slug).items();
        let instructions = crate::model::combined_instructions(&self.cfg.instructions, &self.store.instructions(slug));
        let (plan, plan_meta) = self.store.plan(slug);
        let safeguards = self.safeguards_by_thread(slug);
        let defaults = self.cfg.project_defaults();
        let p = self.projects.get(slug)?;
        let threads: Vec<ThreadMeta> = p.threads.values().cloned().collect();
        let wanted = prompt::candidate_thread_ids(&threads);
        let advisors: BTreeMap<String, crate::advisor::AdvisorRecord> = wanted.iter().filter_map(|tid| self.store.advisor(slug, tid).map(|r| (tid.clone(), r))).collect();
        let settings = p.meta.effective(&defaults);
        let supported_efforts: Vec<String> = self
            .probes
            .iter()
            .find(|pr| pr.provider == settings.threads.provider)
            .and_then(|pr| pr.model_thinking.get(&settings.threads.model))
            .cloned()
            .unwrap_or_default();
        let other_projects = self.eligible_sibling_projects(slug);
        let prompt::AssembledTurn { system, prompt: mut body, mut breakdown } = prompt::assemble_turn(&Packet {
            project: &p.meta, other_projects: &other_projects, settings: &settings, supported_efforts: &supported_efforts,
            routing_calibration: &p.routing_calibration, routing_rules: &p.routing_rules,
            instructions: &instructions, memory_index: &memory.index(), preferences: &memory.preferences(),
            library: &library, threads: &threads, safeguards: &safeguards, advisors: &advisors, plan: &plan,
            plan_updated: plan_meta.updated_at, conversation: &p.conv, now, event,
        });
        if let Some(note) = prompt::final_hop_note(hop, MAX_HOPS)
            && let Some(end) = body.rfind("\n</event>")
        {
            body.insert_str(end, &note);
        }
        if let Some(note) = repair_note
            && let Some(end) = body.rfind("\n</event>")
        {
            body.insert_str(end, &format!("\n[Repair: {note}. Call loom_respond once with your final JSON object {{\"say\": \"...\", \"actions\": [...]}}.]"));
        }
        let quiet_notes_taken = p.checkin.quiet.len();
        if quiet_notes_taken > 0 {
            let notes = crate::checkin::format_quiet_notes(&p.checkin.quiet);
            let at = body.rfind("<event type=\"").unwrap_or(body.len());
            body.insert_str(at, &notes);
            breakdown.push(prompt::PromptBucket::from_text("quiet_notes", &notes, false));
        }
        Some((system, body, breakdown, quiet_notes_taken, plan_meta.revision))
    }

    /// Start the next coordinator turn if none is running. User messages go ahead of reports.
    pub(crate) fn pump(&mut self, slug: &str) {
        let now = self.now();
        if self.projects.get(slug).is_some_and(|p| p.coord.is_none() && p.read_batch_in_flight.is_none() && !p.held.is_empty() && p.meta.status == ProjectStatus::Active && !p.queue.iter().any(|q| q.immediate)) {
            self.release_held(slug);
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        if !self.probe_state.ready || p.coord.is_some() || p.read_batch_in_flight.is_some() || p.queue.is_empty() || p.meta.status != ProjectStatus::Active {
            self.emit_coord(slug);
            return;
        }
        let Some(best) = (0..p.queue.len()).min_by_key(|&i| (!p.queue[i].immediate, p.queue[i].event.priority(), p.queue[i].seq)) else { return };
        let mut q = p.queue.remove(best);
        q.immediate = false;
        let choice = p.meta.effective(&self.cfg.project_defaults()).coordinator;
        let provider = match self.provider_for(&choice.provider) {
            Ok(provider) => provider,
            Err(problem) => {
                self.coordinator_unavailable(slug, &q, &problem);
                return;
            }
        };
        let Some((system, body, breakdown, quiet_notes_taken, plan_revision)) = self.assemble_coord_turn(slug, &q.event, q.hop, q.repair_note.as_deref(), now) else { return };
        let dir = self.store.project_dir(slug).join("coordinator");
        let system_file = dir.join("system.md");
        let _ = self.store.write_atomic(&system_file, system.as_bytes());
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.turn_seq += 1;
        p.epoch += 1;
        let (turn, epoch) = (p.turn_seq, p.epoch);
        let _ = self.store.write_json(
            &dir.join(format!("turns/{turn:05}.json")),
            &json!({"n": turn, "event": q.event.type_name(), "event_id": q.id, "hop": q.hop, "attempt": q.attempt, "started": now, "prompt": body, "state": "running"}),
        );
        if prompt::prompt_snapshots_enabled(&p.meta) {
            let snap = prompt::PromptSnapshot { ts: now, role: "coordinator".into(), turn: Some(turn), model: choice.model.clone(), effort: choice.effort.clone(), system_prompt: Some(system), prompt: Some(body.clone()), brief_path: None, brief_hash: None, message_body: None, breakdown };
            let _ = prompt::write_prompt_snapshot(&self.store, &dir.join("snapshots"), turn, &snap);
        }
        let mut coord_env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        coord_env.retain(|(k, _)| k != loom_engine::pi::ALLOWED_READ_ROOTS_ENV);
        coord_env.extend([("LOOM_ROLE".into(), "coordinator".into()), ("LOOM_PROJECT".into(), slug.to_owned())]);
        let repo_roots: Vec<PathBuf> = p.meta.repos.iter().map(|r| PathBuf::from(&r.path)).collect();
        if let Ok(joined) = std::env::join_paths(&repo_roots) && !joined.is_empty() {
            coord_env.push((loom_engine::pi::ALLOWED_READ_ROOTS_ENV.into(), joined.to_string_lossy().into_owned()));
        }
        let eff_effort = coordinator_effort_for_event(&q.event, &choice.effort, self.probes.iter().find(|pr| pr.provider == choice.provider).and_then(|pr| pr.model_thinking.get(&choice.model)));
        let spec = Oneshot {
            cwd: self.store.project_dir(slug), prompt: body.clone(), system_prompt_file: Some(system_file),
            json_schema: Some(envelope::SCHEMA.to_owned()), model: choice.model.clone(), effort: Effort::parse(&eff_effort),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()], max_tool_turns: Some(COORD_MAX_TOOL_TURNS),
            env: coord_env, max_budget_usd: self.cfg.max_budget_usd, timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let mono_now = self.clock.monotonic();
        p.coord = Some(CoordRun { epoch, turn, q, cancel: None, partial: String::new(), text: String::new(), started_mono: mono_now, last_emit: mono_now, dirty: false, prompt: body, provider: choice.provider.clone(), model: choice.model.clone(), effort: eff_effort, quiet_notes_taken, plan_revision, pruned_tids: Vec::new() });
        self.emit_coord(slug);
        spawn_coord_oneshot(self.tx.clone(), slug.to_owned(), epoch, provider, spec);
    }

    pub(crate) fn on_coord_event(&mut self, slug: &str, epoch: u64, ev: AgentEvent) {
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.coord.as_mut()).filter(|r| r.epoch == epoch) else { return };
        if !apply_stream_delta(ev, &mut run.partial, &mut run.text, &mut run.dirty) { return; }
        let (dirty, last_emit) = (run.dirty, run.last_emit);
        if dirty && self.mono_elapsed(last_emit) >= Duration::from_millis(32) {
            self.flush_coord_stream(slug);
        }
    }

    pub(crate) fn flush_coord_stream(&mut self, slug: &str) {
        let mono_now = self.mono_now();
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.coord.as_mut()) else { return };
        if !run.dirty {
            return;
        }
        run.dirty = false;
        run.last_emit = mono_now;
        let src = if run.partial.is_empty() { &run.text } else { &run.partial };
        let stream = envelope::partial_say(src).unwrap_or_default();
        let status = if stream.trim().is_empty() { run.q.event.lookup_status() } else { None };
        let running = Some(AgentChoice { provider: run.provider.clone(), model: run.model.clone(), effort: run.effort.clone() });
        let stuck = self.projects.get(slug).and_then(|p| p.stuck.clone());
        self.emit(UiEvent::CoordState { slug: slug.to_owned(), busy: true, stream, stuck, running, status });
    }

    fn parse_coord_outcome(&self, slug: &str, run: &CoordRun, result: &Result<TurnEnd, String>, now: i64) -> Result<(Envelope, serde_json::Value), TurnFailure> {
        match result {
            Err(e) => Err(TurnFailure::Error(clip(e, 300))),
            Ok(end) => {
                let duration_ms = Some(self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64);
                let row = crate::usage::row(now, "coordinator", None, &run.provider, &run.model, &end.usage, end.usage.cost_total_usd)
                    .with_telemetry(Some(&run.effort), duration_ms, Some(crate::model::RoutedBy::Default));
                let _ = self.store.append_usage(slug, &row);
                match &end.reason {
                    EndReason::Completed => end
                        .structured
                        .as_ref()
                        .and_then(envelope::parse)
                        .or_else(|| envelope::extract_from_text(&end.final_text))
                        .map(|env| (env, end.structured.clone().unwrap_or_else(|| json!({"text": clip(&end.final_text, 4000)}))))
                        .ok_or_else(|| bad_envelope_failure(end)),
                    EndReason::Interrupted => Err(TurnFailure::Interrupted),
                    EndReason::Error(e) => Err(TurnFailure::Error(clip(e, 300))),
                    EndReason::UsageLimit { .. } => Err(TurnFailure::Error("usage limit reached".into())),
                }
            }
        }
    }

    pub(crate) fn on_coord_done(&mut self, slug: &str, epoch: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.coord.as_ref().map(|r| r.epoch) != Some(epoch) {
            return;
        }
        let Some(run) = p.coord.take() else { return };
        let journal = self.store.project_dir(slug).join(format!("coordinator/turns/{:05}.json", run.turn));
        let outcome = self.parse_coord_outcome(slug, &run, &result, now);
        self.emit_usage(slug);
        let (env, raw) = match outcome {
            Ok(done) => done,
            Err(problem) => {
                let mut rec = json!({"n": run.turn, "event": run.q.event.type_name(), "event_id": run.q.id, "state": "failed", "problem": problem.to_string(), "prompt": run.prompt, "finished": now});
                if let (Some(raw), Some(obj)) = (problem.raw_output(), rec.as_object_mut()) { obj.insert("raw_output".into(), json!(raw)); }
                let _ = self.store.write_json(&journal, &rec);
                self.coord_failed(slug, run, problem);
                return;
            }
        };
        if let Some(p) = self.projects.get_mut(slug) { p.stuck = None; }
        let turn_candidates = if run.q.inbox_taken > 0 {
            let mem = self.memory(slug);
            let cands = mem.peek_urgent_inbox_after(run.q.inbox_skip, run.q.inbox_taken);
            mem.drop_urgent_inbox_after(run.q.inbox_skip, run.q.inbox_taken);
            cands
        } else { Vec::new() };
        if run.quiet_notes_taken > 0 || !run.q.friction_taken.is_empty() || !run.q.told_taken.is_empty() {
            if let Some(p) = self.projects.get_mut(slug) {
                let drop_q = run.quiet_notes_taken.min(p.checkin.quiet.len());
                p.checkin.quiet.drain(..drop_q);
                away::drain_sent_friction(&mut p.checkin.pending_friction, &run.q.friction_taken);
                for sig in &run.q.told_taken { p.checkin.told.insert(sig.clone(), now); }
            }
            self.save_checkin(slug);
        }
        let turn = run.turn;
        if !env.say.trim().is_empty() {
            self.record_genui_health(slug, "coordinator", None, turn, env.say.trim());
            self.conv_push(slug, ConvBody::Coordinator { text: env.say.trim().to_owned(), turn, event: run.q.event.type_name().to_owned(), ui: Vec::new() });
            if let Some(qid) = run.q.id.strip_prefix("pq-done-") && let Some(entry_n) = self.projects.get(slug).and_then(|p| p.conv.last()).map(|e| e.n) {
                let mut list = self.store.project_queries(slug);
                if let Some(rec) = list.iter_mut().find(|q| q.id == qid && q.direction == ProjectQueryDirection::Outgoing) {
                    rec.synthesized_entry = Some(entry_n); let _ = self.store.save_project_queries(slug, &list); self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries: list });
                }
            }
            if let Some(p) = self.projects.get(slug) { self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: NotifyKind::Coordinator, title: p.meta.name.clone(), body: clip(env.say.trim(), 160) }); }
        }
        let mut hidden_notes = Vec::new();
        for n in &env.notes {
            if n.contains("save-memory action") || n.contains("forget-memory action") { hidden_notes.push(n.clone()); } else { self.note(slug, n.clone()); }
        }
        let executed = self.execute(slug, &run.q, run.plan_revision, &run.pruned_tids, &env.actions, &turn_candidates, &hidden_notes);
        let _ = self.store.write_json(&journal, &json!({"n": turn, "event": run.q.event.type_name(), "event_id": run.q.id, "hop": run.q.hop, "state": "done", "prompt": run.prompt, "envelope": raw, "executed": executed, "notes": env.notes, "finished": now}));
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// A turn produced nothing usable. One repair attempt, then degrade (amendment A4): a user
    /// message gets the manual routing chooser with its text intact; app events get a note.
    fn coord_failed(&mut self, slug: &str, run: CoordRun, problem: TurnFailure) {
        let is_user = run.q.id.starts_with("m-");
        if problem == TurnFailure::Interrupted {
            self.pump(slug);
            return;
        }
        let retryable_event = is_user
            || matches!(run.q.event, Event::ThreadReports { .. } | Event::CatchUp { .. } | Event::ThreadDigest { .. } | Event::GithubDigest { .. } | Event::ReadBatch { .. } | Event::ProjectQueryDone { .. });
        if run.q.attempt == 0 && retryable_event {
            let (event, repair_note) = match &problem {
                TurnFailure::BadEnvelope { detail, raw } => {
                    let full = if raw.is_empty() { detail.clone() } else { format!("{detail}; your previous output began with: {}", clip(raw, 400)) };
                    match &run.q.event {
                        Event::UserMessage { text, attachments, .. } => (Event::Repair { original: crate::attach::for_coordinator(text, attachments), problem: full }, None),
                        Event::Repair { original, .. } => (Event::Repair { original: original.clone(), problem: full }, None),
                        Event::ThreadReports { .. } | Event::CatchUp { .. } | Event::ThreadDigest { .. } | Event::GithubDigest { .. } | Event::ReadBatch { .. } | Event::ProjectCreated | Event::RemoteOpDone { .. } | Event::ProjectQueryDone { .. } => {
                            (run.q.event, Some(full))
                        }
                    }
                }
                TurnFailure::Error(_) | TurnFailure::Interrupted => (run.q.event, None),
            };
            self.queue_push(slug, event, Some(run.q.id), run.q.hop, 1, run.q.origin, run.q.inbox_taken, run.q.friction_taken);
            if let Some(q) = self.projects.get_mut(slug).and_then(|p| p.queue.last_mut()) {
                if run.q.inbox_skip > 0 { q.inbox_skip = run.q.inbox_skip; }
                q.told_taken = run.q.told_taken;
                q.repair_note = repair_note;
                q.from_project_query |= run.q.from_project_query;
                if run.q.origin == Origin::User { q.immediate = true; }
            }
            self.pump(slug);
            return;
        }
        self.coordinator_unavailable(slug, &run.q, &problem.to_string());
    }

    /// The message a failed user turn was about, as the user sent it: its text and attachment
    /// lines, with none of the coordinator's own instructions.
    fn user_message_of(&self, slug: &str, q: &QueuedEvent) -> Option<(String, Vec<String>)> {
        let n: u64 = q.id.strip_prefix("m-")?.parse().ok()?;
        let entry = self.projects.get(slug)?.conv.iter().find(|e| e.n == n).and_then(|e| {
            if let ConvBody::User { text, attachments } | ConvBody::RouteChoice { text, attachments, .. } = &e.body {
                Some((text.clone(), attachments.clone()))
            } else {
                None
            }
        });
        let found = entry.or_else(|| match &q.event {
            Event::UserMessage { text, attachments, .. } => Some((text.clone(), attachments.clone())),
            Event::Repair { original, .. } | Event::ThreadDigest { original, .. } | Event::GithubDigest { original, .. } | Event::ReadBatch { original, .. } => Some((original.clone(), Vec::new())),
            Event::ThreadReports { .. }
            | Event::CatchUp { .. }
            | Event::ProjectCreated
            | Event::RemoteOpDone { .. }
            | Event::ProjectQueryDone { .. } => None,
        });
        found.filter(|(text, _)| !text.is_empty())
    }

    fn coordinator_unavailable(&mut self, slug: &str, q: &QueuedEvent, problem: &str) {
        let plain = humanize_coord_problem(problem);
        if let Some(p) = self.projects.get_mut(slug) {
            p.stuck = Some(format!("The coordinator's replies aren't getting through ({plain})."));
        }
        if let Some((text, attachments)) = self.user_message_of(slug, q) {
            self.conv_push(slug, ConvBody::RouteChoice { text, attachments, route: None });
        } else {
            let what = event_words(&q.event);
            self.note(slug, format!("The coordinator couldn't handle {what} ({plain})."));
        }
        self.emit(UiEvent::Attention { slug: slug.to_owned() });
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// The manual chooser: route a message whose automatic routing failed.
    pub(crate) fn route_choice(&mut self, slug: &str, entry: u64, choice: Route) {
        if !self.accepting(slug) {
            return;
        }
        let open = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry)).and_then(|e| {
            if let ConvBody::RouteChoice { text, attachments, route: None } = &e.body {
                Some((text.clone(), attachments.clone()))
            } else {
                None
            }
        });
        let Some((text, attachments)) = open else { return };
        let picked = choice.clone();
        self.conv_update(slug, entry, |b| {
            if let ConvBody::RouteChoice { route, .. } = b {
                *route = Some(picked);
            }
        });
        match choice {
            Route::AnswerHere => {
                let original = crate::attach::for_coordinator(&text, &attachments);
                self.enqueue(slug, Event::Repair { original, problem: "the user asked you to answer this directly in \"say\" with no actions".into() }, Some(format!("m-{entry}")), 0, 1);
            }
            Route::NewThread => {
                let title = clip(text.lines().next().unwrap_or("Task"), 60);
                let repo = self.projects.get(slug).and_then(|p| if p.meta.repos.len() == 1 { Some(p.meta.repos[0].name.clone()) } else { None });
                self.start_thread(slug, NewThread { repo: repo.as_deref(), ..NewThread::new(&title, &crate::attach::for_thread(&text, &attachments), ThreadOrigin::User) });
            }
            Route::Existing(tid) => {
                if let Some(t) = self.thread_mut(slug, &tid) {
                    t.coord_pending = true;
                    t.user_driven = false;
                }
                self.send_to_thread(slug, &tid, &crate::attach::for_thread(&text, &attachments));
            }
        }
    }

    pub(crate) fn stop_coordinator(&mut self, slug: &str, why: &str) {
        let cancelled_pq = self.cancel_project_queries(slug, true);
        if self.cancel_coord(slug, Some("stopped")).is_some() || cancelled_pq {
            self.note(slug, why.to_owned());
        }
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// Update the Coordinator model/effort, cancel the running one-shot if busy, and re-run the
    /// same event immediately on the new choice without duplicating the user message.
    pub(crate) fn force_stop_and_switch_coordinator(&mut self, slug: &str, choice: AgentChoice) {
        if !self.accepting(slug) {
            return;
        }
        let prev = self.projects.get(slug).map(|p| p.meta.coordinator.clone());
        if let Err(e) = self.update_project(slug, ProjectEdit::Coordinator(choice.clone())) {
            if let (Some(prev), Some(p)) = (prev, self.projects.get_mut(slug)) {
                p.meta.coordinator = prev;
                let meta = p.meta.clone();
                self.emit(UiEvent::Project(meta));
            }
            self.toast(e);
            return;
        }
        let eff_choice = self.eff_of(slug).map(|e| e.coordinator).unwrap_or(choice);
        let display = loom_engine::model_display(&eff_choice.provider, &eff_choice.model);
        let was_gh_only = self.projects.get(slug).is_some_and(|p| p.coord.is_none() && p.read_batch_in_flight.is_some());
        if let Some(mut q) = self.cancel_coord(slug, Some("stopped")) {
            let orig_text = if let Event::GithubDigest { original, .. } | Event::ReadBatch { original, .. } = &q.event {
                Some(original.as_str())
            } else {
                None
            };
            if was_gh_only
                && q.origin == Origin::User
                && let Some(original) = orig_text
                && !original.trim().is_empty()
            {
                // Re-run the original user request on the new model with a fresh event id so it
                // can re-dispatch its reads instead of seeing a synthetic "stopped" digest.
                q.id = format!("{}-retry-{}", q.id, q.seq);
                q.event = Event::UserMessage { id: q.id.clone(), text: original.to_owned(), attachments: Vec::new() };
                q.hop = 0;
            }
            q.attempt = 0;
            q.immediate = true;
            let eff = if eff_choice.effort.trim().is_empty() { "default" } else { eff_choice.effort.trim() };
            self.note(slug, format!("Stopped turn and switched Coordinator to {display} ({eff} effort)."));
            if let Some(p) = self.projects.get_mut(slug) {
                p.queue.insert(0, q);
            }
            self.pump(slug);
            self.emit_coord(slug);
        } else {
            self.toast(format!("Coordinator turn already finished; future turns use {display}."));
            self.emit_coord(slug);
        }
    }

    /// End the project's running coordinator turn, if any: cancel it, mark its journal `state`
    /// (`None` leaves the journal alone), and bump the epoch so its late events are fenced out.
    /// Returns the event it was running.
    pub(crate) fn cancel_coord(&mut self, slug: &str, state: Option<&str>) -> Option<QueuedEvent> {
        let now = self.now();
        let p = self.projects.get_mut(slug)?;
        let run = p.coord.take();
        let read_batch = p.read_batch_in_flight.take();
        p.epoch += 1;
        if let Some(run) = run {
            if let Some(c) = run.cancel {
                c.cancel();
            }
            if let Some(state) = state {
                let journal = self.store.project_dir(slug).join(format!("coordinator/turns/{:05}.json", run.turn));
                mark_turn_journal(&self.store, &journal, run.turn, run.q.event.type_name(), &run.q.id, state, now);
            }
            return Some(run.q);
        }
        if let Some(mut batch) = read_batch {
            p.seq += 1;
            let seq = p.seq;
            let (event, hop) = if state == Some("preempted") {
                (batch.source_event, batch.source_hop)
            } else {
                let digest = if state == Some("paused") { "GitHub read was cancelled because the project was paused." } else { "GitHub read was stopped before it finished." };
                for (slot, scope) in batch.pending_github_scopes { batch.completed.insert(slot, ReadDigestItem::Github { scope, digest: digest.to_owned() }); }
                (build_read_followup_event(batch.completed.into_values().collect(), batch.original)?, batch.hop)
            };
            return Some(QueuedEvent { seq, event, id: batch.event_id, hop, attempt: 0, origin: batch.origin, inbox_taken: 0, inbox_skip: 0, friction_taken: Vec::new(), told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query: batch.from_project_query });
        }
        None
    }

    /// "Restart coordinator": kill the turn, clear the queue, forget the stuck state. Workers are untouched.
    pub(crate) fn restart_coordinator(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let dropped = p.queue.len();
        p.queue.clear();
        p.checkin.reset();
        p.stuck = None;
        self.cancel_coord(slug, Some("stopped"));
        self.cancel_project_queries(slug, true);
        self.save_checkin(slug);
        self.note(slug, if dropped > 0 { format!("Coordinator restarted. {dropped} queued event(s) were dropped; threads were not touched.") } else { "Coordinator restarted. Threads were not touched.".to_owned() });
        self.emit_coord(slug);
    }

    // ---- Cross-project read-only Coordinator queries (depth = 1, gated by policy & pair trust) ----

    /// Eligible sibling projects for `<other_projects>`: active or paused, non-tour, policy != Off.
    /// Returns empty when `slug` itself has `CrossProjectPolicy::Off`.
    pub(crate) fn eligible_sibling_projects(&self, slug: &str) -> Vec<prompt::SiblingProject> {
        let Some(me) = self.projects.get(slug) else { return Vec::new() };
        if me.meta.effective_cross_project_policy() == CrossProjectPolicy::Off || me.meta.is_tour {
            return Vec::new();
        }
        let mut rows: Vec<(&str, &str, &str)> = self
            .projects
            .values()
            .filter(|p| {
                p.meta.slug != slug
                    && p.meta.status != ProjectStatus::Archived
                    && !p.meta.is_tour
                    && p.meta.effective_cross_project_policy() != CrossProjectPolicy::Off
            })
            .map(|p| (p.meta.name.as_str(), p.meta.slug.as_str(), p.meta.goal.as_str()))
            .collect();
        rows.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()).then_with(|| a.1.cmp(b.1)));
        rows.into_iter().map(|(name, _, goal)| prompt::SiblingProject { name: name.to_owned(), goal: goal.to_owned() }).collect()
    }

    pub(crate) fn emit_project_queries(&self, slug: &str) {
        let queries = self.store.project_queries(slug);
        self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries });
    }

    /// On project open, mark only orphaned `Running` cross-project queries (absent from live
    /// `p.project_queries`) as `Failed` so project switching never clobbers an in-flight lookup.
    pub(crate) fn recover_project_queries(&mut self, slug: &str) {
        let mut list = self.store.project_queries(slug);
        let mut changed = false;
        for q in &mut list {
            let is_live = self.projects.get(slug).is_some_and(|p| p.project_queries.get(&q.id).is_some_and(|r| !r.cancelled));
            if q.status == ProjectQueryStatus::Running && !is_live {
                q.status = ProjectQueryStatus::Failed;
                q.error = Some("Loom restarted while this cross-project lookup was running.".into());
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_project_queries(slug, &list);
        }
    }

    fn is_pair_trusted(&self, from_slug: &str, to_slug: &str) -> bool {
        let has = |s: &str| {
            self.projects
                .get(s)
                .is_some_and(|p| p.meta.trusted_query_pairs.iter().any(|pair| pair.from == from_slug && pair.to == to_slug))
        };
        has(from_slug) || has(to_slug)
    }

    fn resolve_query_target(&self, from_slug: &str, target: &str) -> Result<String, ([String; 3], String)> {
        let needle = target.trim();
        let needle_lc = needle.to_ascii_lowercase();
        let matches_proj = |p: &Project| p.slug != from_slug && !p.is_tour && (p.name.trim() == needle || p.name.trim().to_ascii_lowercase() == needle_lc || p.slug == needle);
        let found = self.projects.values().find(|p| p.meta.slug != from_slug && !p.meta.is_tour && p.meta.name.trim() == needle)
            .or_else(|| self.projects.values().find(|p| p.meta.slug != from_slug && !p.meta.is_tour && p.meta.name.trim().to_ascii_lowercase() == needle_lc))
            .or_else(|| self.projects.values().find(|p| p.meta.slug != from_slug && !p.meta.is_tour && p.meta.slug == needle));
        if let Some(p) = found {
            if p.meta.status == ProjectStatus::Archived {
                let msg = format!("{} is archived and cannot receive cross-project questions.", p.meta.name);
                return Err(([p.meta.slug.clone(), p.meta.name.clone(), p.meta.icon.clone()], msg));
            }
            return Ok(p.meta.slug.clone());
        }
        if let Some(a) = self.store.list_projects().into_iter().find(|p| p.status == ProjectStatus::Archived && matches_proj(p)) {
            let msg = format!("{} is archived and cannot receive cross-project questions.", a.name);
            return Err(([a.slug, a.name, a.icon], msg));
        }
        Err(([String::new(), needle.to_owned(), String::new()], format!("Could not find an active project named \"{needle}\".")))
    }

    fn next_project_query_id(&mut self, slug: &str) -> String {
        let seq = self.projects.get_mut(slug).map_or(1, |p| { p.project_query_epoch += 1; p.project_query_epoch });
        format!("pq-{:04}-{}-{seq}", self.store.project_queries(slug).len() + 1, self.now())
    }

    fn save_and_emit_project_queries(&self, slug: &str, list: Vec<ProjectQueryRecord>) {
        let _ = self.store.save_project_queries(slug, &list);
        self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries: list });
    }

    fn push_project_query(&mut self, slug: &str, rec: ProjectQueryRecord, fallback: String) -> ProjectQueryRecord {
        let id = rec.id.clone();
        let mut list = self.store.project_queries(slug);
        list.push(rec.clone());
        self.save_and_emit_project_queries(slug, list);
        self.conv_push(slug, ConvBody::ProjectQuery { query_id: id, text: fallback });
        rec
    }

    #[expect(clippy::too_many_arguments, reason = "internal helper collapsing repeated ProjectQueryRecord literals")]
    fn outgoing_pq(&mut self, from: &Project, to: (&str, &str, &str), status: ProjectQueryStatus, question: String, error: Option<String>, flags: (bool, bool, bool), action: Option<ProjectQueryAction>) -> ProjectQueryRecord {
        let (now, (trusted, ask_every_time, started)) = (self.now(), flags);
        ProjectQueryRecord {
            id: self.next_project_query_id(&from.slug), direction: ProjectQueryDirection::Outgoing, status,
            from_slug: from.slug.clone(), from_name: from.name.clone(), from_icon: from.icon.clone(),
            to_slug: to.0.to_owned(), to_name: to.1.to_owned(), to_icon: to.2.to_owned(),
            question, answer: None, error, sources: Vec::new(), referenced_threads: Vec::new(), reply_to: None, synthesized_entry: None, created_at: now,
            finished_at: matches!(status, ProjectQueryStatus::Blocked).then_some(now),
            duration_ms: None, total_tokens: None, cost_usd: None, trusted, ask_every_time, started, action,
        }
    }

    fn record_blocked_query(&mut self, slug: &str, from: &Project, to: (&str, &str, &str), question: &str, reason: &str, action: Option<ProjectQueryAction>) -> String {
        let rec = self.outgoing_pq(from, to, ProjectQueryStatus::Blocked, question.to_owned(), Some(reason.to_owned()), (false, false, false), action);
        self.push_project_query(slug, rec, format!("Blocked · {}: {reason}", to.1));
        reason.to_owned()
    }

    fn validate_cross_project_pair(&mut self, slug: &str, target: &str, summary: &str, action: Option<ProjectQueryAction>) -> Result<(Project, Project), String> {
        let Some(from) = self.projects.get(slug).map(|p| p.meta.clone()) else { return Err("project not found".into()); };
        if from.effective_cross_project_policy() == CrossProjectPolicy::Off {
            let r = format!("Cross-project messaging is turned off for {}. You can change this in {} › Project Settings › Workflow.", from.name, from.name);
            return Err(self.record_blocked_query(slug, &from, ("", target, ""), summary, &r, action));
        }
        let to_slug = self.resolve_query_target(slug, target).map_err(|([ts, tn, ti], r)| self.record_blocked_query(slug, &from, (&ts, &tn, &ti), summary, &r, action.clone()))?;
        let Some(to) = self.projects.get(&to_slug).map(|p| p.meta.clone()) else { return Err("target project not found".into()); };
        if to.effective_cross_project_policy() == CrossProjectPolicy::Off {
            let r = format!("Cross-project messaging is turned off for {}. You can change this in {} › Project Settings › Workflow.", to.name, to.name);
            return Err(self.record_blocked_query(slug, &from, (&to.slug, &to.name, &to.icon), summary, &r, action));
        }
        Ok((from, to))
    }

    /// Coordinator `propose_project_query`: enforce policies; auto-run trusted user-origin pairs when `Allowed`, else pin Card B.
    pub(crate) fn propose_project_query(&mut self, slug: &str, target: &str, question: &str, user_origin: bool) -> String {
        self.propose_project_query_with(slug, target, question, user_origin, None)
    }

    /// Direct user-initiated follow-up reply to a relayed cross-project card (`depth = 1`, read-only).
    pub(crate) fn follow_up_project_query(&mut self, slug: &str, target: &str, question: &str, reply_to: Option<String>, quote: Option<String>) -> String {
        let q = question.trim();
        if q.is_empty() { self.toast("Could not send cross-project reply: message was empty."); return "follow-up question is empty".into(); }
        let full = match quote.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(ctx) => format!("In reply to \"{}\":\n{q}", clip(ctx, 240)),
            None => q.to_owned(),
        };
        let before = self.store.project_queries(slug).len();
        let res = self.propose_project_query_with(slug, target, &full, true, reply_to);
        if self.store.project_queries(slug).len() == before { self.toast(format!("Could not send cross-project reply: {res}")); }
        res
    }

    fn propose_project_query_with(&mut self, slug: &str, target: &str, question: &str, user_origin: bool, reply_to: Option<String>) -> String {
        let (target, question) = (target.trim(), question.trim());
        if target.is_empty() || question.is_empty() { return "`propose_project_query` requires both `target` and `question`".into(); }
        let (from, to) = match self.validate_cross_project_pair(slug, target, question, None) { Ok(p) => p, Err(e) => return e };
        let ask_every_time = from.effective_cross_project_policy() == CrossProjectPolicy::AskEveryTime || to.effective_cross_project_policy() == CrossProjectPolicy::AskEveryTime;
        let trusted = user_origin && !ask_every_time && self.is_pair_trusted(slug, &to.slug);
        let status = if trusted { ProjectQueryStatus::Running } else { ProjectQueryStatus::Pending };
        let mut rec = self.outgoing_pq(&from, (&to.slug, &to.name, &to.icon), status, question.to_owned(), None, (trusted, ask_every_time, trusted), None);
        rec.reply_to = reply_to;
        let rec = self.push_project_query(slug, rec, format!("Ask {}: {}", to.name, clip(question, 160)));
        if trusted { self.spawn_project_query_oneshot(slug, &rec); format!("trusted query started for {}", to.name) } else { format!("approval card shown for {}", to.name) }
    }

    /// Coordinator `propose_project_action`: always pins a gated confirmation card (`spawn_thread` or `open_thread_in_project`).
    pub(crate) fn propose_project_action(&mut self, slug: &str, act: &Action) -> String {
        let Action::ProposeProjectAction { op, target, title, prompt, thread, repo, kind, reason } = act else { return String::new(); };
        let (op, target) = (op.trim(), target.trim());
        if target.is_empty() { return "`propose_project_action` requires `target`".into(); }
        fn trim_opt(o: &Option<String>) -> Option<&str> { o.as_deref().map(str::trim).filter(|s| !s.is_empty()) }
        let why = trim_opt(reason);
        let (summary, draft) = match op {
            "spawn_thread" => {
                let (Some(t), Some(p)) = (trim_opt(title), trim_opt(prompt)) else { return "`spawn_thread` requires both `title` and `prompt`".into(); };
                let parsed_kind = match trim_opt(kind) { None => None, Some(r) => match ThreadKind::parse(r) { Some(k) => Some(k.as_str().to_owned()), None => return format!("unknown thread kind `{r}`") } };
                (why.unwrap_or(p).to_owned(), Some(ProjectQueryAction::SpawnThread { title: t.to_owned(), prompt: p.to_owned(), repo: trim_opt(repo).map(str::to_owned), kind: parsed_kind, spawned_tid: None }))
            }
            "open_thread_in_project" => { let Some(th) = trim_opt(thread) else { return "`open_thread_in_project` requires `thread`".into(); }; (why.unwrap_or(th).to_owned(), None) }
            other => return format!("unknown cross-project action `{other}`"),
        };
        let (from, to) = match self.validate_cross_project_pair(slug, target, &summary, draft.clone()) { Ok(p) => p, Err(e) => return e };
        let action = match draft {
            Some(ProjectQueryAction::SpawnThread { title, prompt, repo, kind, spawned_tid }) => {
                let k = kind.unwrap_or_else(|| if repo.is_some() || to.repos.len() == 1 { "code" } else { "research" }.to_owned());
                if k == "code" && repo.is_none() && to.repos.len() > 1 { return format!("{} has multiple repositories; specify `repo` for a code thread", to.name); }
                ProjectQueryAction::SpawnThread { title, prompt, repo, kind: Some(k), spawned_tid }
            }
            Some(a) => a,
            None => {
                let needle = trim_opt(thread).unwrap_or("");
                let Some((tid, t_title)) = self.projects.get(&to.slug).and_then(|p| p.threads.get(needle).or_else(|| p.threads.values().find(|t| t.title.trim() == needle || t.title.trim().eq_ignore_ascii_case(needle))).map(|t| (t.id.clone(), t.title.clone()))) else { return format!("could not find thread \"{needle}\" in {}", to.name); };
                ProjectQueryAction::OpenThreadInProject { tid, title: t_title }
            }
        };
        let fb = match &action {
            ProjectQueryAction::SpawnThread { title, .. } => format!("Start thread in {}: {}", to.name, clip(title, 120)),
            ProjectQueryAction::OpenThreadInProject { title, .. } => format!("Open thread in {}: {}", to.name, clip(title, 120)),
        };
        let rec = self.outgoing_pq(&from, (&to.slug, &to.name, &to.icon), ProjectQueryStatus::Pending, summary, None, (false, true, false), Some(action));
        self.push_project_query(slug, rec, fb);
        format!("action approval card shown for {}", to.name)
    }

    fn execute_project_query_action(&mut self, to_slug: &str, to_name: &str, action: ProjectQueryAction) -> Result<ProjectQueryAction, String> {
        match action {
            ProjectQueryAction::SpawnThread { title, prompt, repo, kind, .. } => {
                if self.projects.get(to_slug).is_some_and(|p| p.meta.status == ProjectStatus::Paused) { return Err(format!("{to_name} is paused. Resume {to_name} to start new threads.")); }
                if self.projects.get(to_slug).is_some_and(|p| p.meta.freeze_new_threads) { return Err(format!("New threads are paused for release freeze in {to_name}.")); }
                let nt = NewThread { repo: repo.as_deref(), kind: kind.as_deref().and_then(ThreadKind::parse), ..NewThread::new(&title, &prompt, ThreadOrigin::User) };
                self.start_thread(to_slug, nt).map(|tid| ProjectQueryAction::SpawnThread { title, prompt, repo, kind, spawned_tid: Some(tid) }).ok_or_else(|| format!("Could not start thread in {to_name}."))
            }
            ProjectQueryAction::OpenThreadInProject { tid, title } => {
                self.projects.get(to_slug).and_then(|p| p.threads.get(&tid)).map(|_| ProjectQueryAction::OpenThreadInProject { tid, title: title.clone() }).ok_or_else(|| format!("Thread \"{title}\" is no longer available in {to_name}."))
            }
        }
    }

    /// Gated UI response to a pending Card B (`decision`: `None` cancels, `Some(trust_pair)` approves).
    pub(crate) fn respond_project_query(&mut self, slug: &str, query_id: &str, decision: Option<bool>) {
        let mut list = self.store.project_queries(slug);
        let Some(idx) = list.iter().position(|q| q.id == query_id) else { return };
        if list[idx].status != ProjectQueryStatus::Pending { return; }
        let now = self.now();
        let Some(trust_pair) = decision else {
            list[idx].status = ProjectQueryStatus::Cancelled;
            list[idx].finished_at = Some(now);
            self.save_and_emit_project_queries(slug, list);
            return;
        };
        let to_slug = list[idx].to_slug.clone();
        let (from_meta, to_meta) = (self.projects.get(slug).map(|p| &p.meta), self.projects.get(&to_slug).map(|p| &p.meta));
        let archived_err = if to_meta.is_none_or(|m| m.status == ProjectStatus::Archived) {
            Some(format!("{} is archived and cannot receive cross-project requests.", list[idx].to_name))
        } else if from_meta.is_none_or(|m| m.status == ProjectStatus::Archived) {
            Some(format!("{} is archived and cannot send cross-project requests.", list[idx].from_name))
        } else { None };
        let (from_pol, to_pol) = (from_meta.map(Project::effective_cross_project_policy), to_meta.map(Project::effective_cross_project_policy));
        let block_err = archived_err.or_else(|| {
            if from_pol != Some(CrossProjectPolicy::Allowed) && from_pol != Some(CrossProjectPolicy::AskEveryTime)
                || to_pol != Some(CrossProjectPolicy::Allowed) && to_pol != Some(CrossProjectPolicy::AskEveryTime)
            {
                let blocked_name = if to_pol.is_none() || to_pol == Some(CrossProjectPolicy::Off) { list[idx].to_name.clone() } else { list[idx].from_name.clone() };
                Some(format!("Cross-project messaging is turned off for {blocked_name}. You can change this in {blocked_name} › Project Settings › Workflow."))
            } else { None }
        });
        if let Some(err) = block_err {
            list[idx].status = ProjectQueryStatus::Blocked;
            list[idx].error = Some(err);
            list[idx].finished_at = Some(now);
            self.save_and_emit_project_queries(slug, list);
            return;
        }
        if let Some(act) = list[idx].action.clone() {
            let to_name = list[idx].to_name.clone();
            match self.execute_project_query_action(&to_slug, &to_name, act) {
                Ok(done_act) => { list[idx].action = Some(done_act); list[idx].status = ProjectQueryStatus::Done; }
                Err(e) => { list[idx].status = ProjectQueryStatus::Failed; list[idx].error = Some(e); }
            }
            list[idx].started = true;
            list[idx].finished_at = Some(now);
            self.save_and_emit_project_queries(slug, list);
            return;
        }
        let allow_trust = from_pol == Some(CrossProjectPolicy::Allowed) && to_pol == Some(CrossProjectPolicy::Allowed);
        if trust_pair && allow_trust {
            if let Some(p) = self.projects.get(slug) {
                let mut pairs = p.meta.trusted_query_pairs.clone();
                if !pairs.iter().any(|x| x.from == slug && x.to == to_slug) {
                    pairs.push(TrustedQueryPair { from: slug.to_owned(), to: to_slug.clone(), created_at: now });
                    let _ = self.update_project(slug, ProjectEdit::TrustedQueryPairs(pairs));
                }
            }
            self.toast(format!("Trusted {} → {} for future read-only questions.", list[idx].from_name, list[idx].to_name));
        }
        list[idx].status = ProjectQueryStatus::Running;
        list[idx].started = true;
        let rec = list[idx].clone();
        self.save_and_emit_project_queries(slug, list);
        self.spawn_project_query_oneshot(slug, &rec);
    }

    fn assemble_project_query_body(&self, target_slug: &str, from_name: &str, question: &str, now: i64) -> Option<String> {
        let settings = self.eff_of(target_slug)?;
        let memory = self.memory(target_slug);
        let library = self.library(target_slug).items();
        let instructions = crate::model::combined_instructions(&self.cfg.instructions, &self.store.instructions(target_slug));
        let (plan, plan_meta) = self.store.plan(target_slug);
        let safeguards = self.safeguards_by_thread(target_slug);
        let tp = self.projects.get(target_slug)?;
        let threads: Vec<ThreadMeta> = tp.threads.values().cloned().collect();
        Some(prompt::assemble_project_query(&prompt::BtwPacket {
            project: &tp.meta, settings: &settings, instructions: &instructions, memory_index: &memory.index(),
            preferences: &memory.preferences(), library: &library, threads: &threads, safeguards: &safeguards,
            plan: &plan, plan_updated: plan_meta.updated_at, conversation: &tp.conv, now, question,
        }, from_name))
    }

    fn build_project_query_spec(&self, requester_slug: &str, rec: &ProjectQueryRecord, choice: &AgentChoice) -> Option<Oneshot> {
        let body = self.assemble_project_query_body(&rec.to_slug, &rec.from_name, &rec.question, self.now())?;
        let requester_meta = self.projects.get(requester_slug)?.meta.clone();
        let target_meta = self.projects.get(&rec.to_slug)?.meta.clone();
        let target_dir = self.store.project_dir(&rec.to_slug);
        let system_file = target_dir.join("coordinator/project-query-system.md");
        let _ = self.store.write_atomic(&system_file, prompt::PROJECT_QUERY_SYSTEM.as_bytes());
        // Use the requester's project env/credentials so API billing matches the requester,
        // while keeping cwd and ALLOWED_READ_ROOTS_ENV scoped strictly to the target project.
        let mut q_env = crate::model::merged_env(&self.cfg.env, &requester_meta.env);
        q_env.retain(|(k, _)| k != loom_engine::pi::ALLOWED_READ_ROOTS_ENV);
        q_env.extend([("LOOM_ROLE".into(), "cross_project_query".into()), ("LOOM_PROJECT".into(), rec.to_slug.clone()), ("LOOM_REQUESTER_PROJECT".into(), requester_slug.to_owned())]);
        let repo_roots: Vec<PathBuf> = target_meta.repos.iter().map(|r| PathBuf::from(&r.path)).collect();
        if let Ok(joined) = std::env::join_paths(&repo_roots) && !joined.is_empty() {
            q_env.push((loom_engine::pi::ALLOWED_READ_ROOTS_ENV.into(), joined.to_string_lossy().into_owned()));
        }
        Some(Oneshot {
            cwd: target_dir, prompt: body, system_prompt_file: Some(system_file),
            json_schema: Some(envelope::PROJECT_QUERY_SCHEMA.to_owned()), model: choice.model.clone(),
            effort: Effort::parse(&choice.effort), tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            max_tool_turns: Some(3), env: q_env, max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        })
    }

    fn spawn_project_query_oneshot(&mut self, requester_slug: &str, rec: &ProjectQueryRecord) {
        let Some(choice) = self.eff_of(requester_slug).map(|s| s.coordinator) else { return };
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(problem) => { self.finish_project_query(requester_slug, &rec.id, Err(problem), None); return; }
        };
        let Some(spec) = self.build_project_query_spec(requester_slug, rec, &choice) else {
            self.finish_project_query(requester_slug, &rec.id, Err(format!("{} is no longer available.", rec.to_name)), None);
            return;
        };
        let mono_now = self.clock.monotonic();
        let Some(p) = self.projects.get_mut(requester_slug) else { return };
        p.project_query_epoch += 1;
        let epoch = p.project_query_epoch;
        p.project_queries.insert(rec.id.clone(), ProjectQueryRun {
            epoch, to_name: rec.to_name.clone(), cancel: None,
            started_mono: mono_now, provider: choice.provider.clone(), model: choice.model.clone(), effort: choice.effort.clone(),
            cancelled: false,
        });
        self.emit_coord(requester_slug);
        let (tx, sl, qid) = (self.tx.clone(), requester_slug.to_owned(), rec.id.clone());
        let (tx_err, sl_err, qid_err) = (tx.clone(), sl.clone(), qid.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-pq-{requester_slug}")).spawn(move || {
            let (tx_sp, s1, q1) = (tx.clone(), sl.clone(), qid.clone());
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |cancel| drop(tx_sp.send(HubMsg::ProjectQuerySpawned { slug: s1.clone(), query_id: q1.clone(), epoch, cancel }))).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::ProjectQueryDone { slug: sl, query_id: qid, epoch, result });
        }) {
            let _ = tx_err.send(HubMsg::ProjectQueryDone { slug: sl_err, query_id: qid_err, epoch, result: Err(format!("Failed to spawn cross-project query: {e}")) });
        }
    }

    pub(crate) fn cancel_project_queries(&mut self, slug: &str, emit: bool) -> bool {
        let Some(p) = self.projects.get_mut(slug) else { return false };
        let mut ids = Vec::new();
        for (id, r) in &mut p.project_queries {
            if !r.cancelled {
                r.cancelled = true;
                if let Some(c) = r.cancel.take() { c.cancel(); }
                ids.push(id.clone());
            }
        }
        if ids.is_empty() { return false; }
        let now = self.now();
        let mut list = self.store.project_queries(slug);
        let mut changed = false;
        for q in &mut list {
            if ids.iter().any(|id| id == &q.id) && q.status == ProjectQueryStatus::Running {
                q.status = ProjectQueryStatus::Cancelled;
                q.started = true;
                q.finished_at = Some(now);
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_project_queries(slug, &list);
            if emit { self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries: list }); }
        }
        true
    }

    pub(crate) fn on_project_query_done(&mut self, slug: &str, query_id: &str, epoch: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let run = match self.projects.get_mut(slug) {
            Some(p) if p.project_queries.get(query_id).is_some_and(|r| r.epoch == epoch) => p.project_queries.remove(query_id),
            _ => None,
        };
        let Some(run) = run else { return };
        let duration_ms = self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64;
        let (outcome, usage_meta) = match &result {
            Err(e) => (Err(clip(e, 300)), Some((duration_ms, None, None))),
            Ok(end) => {
                // Always bill usage strictly to the requesting project under role `cross_project_query`,
                // even when the lookup was stopped mid-flight.
                let row = crate::usage::row(now, "cross_project_query", None, &run.provider, &run.model, &end.usage, end.usage.cost_total_usd)
                    .with_telemetry(Some(&run.effort), Some(duration_ms), Some(crate::model::RoutedBy::Default));
                let _ = self.store.append_usage(slug, &row);
                self.emit_usage(slug);
                let total_tok = end.usage.input.saturating_add(end.usage.output).saturating_add(end.usage.cache_read).saturating_add(end.usage.cache_write);
                let meta = Some((duration_ms, (total_tok > 0).then_some(total_tok), end.usage.cost_total_usd));
                let res = match &end.reason {
                    EndReason::Completed => match end.structured.as_ref().and_then(envelope::parse_project_query_reply).or_else(|| envelope::extract_project_query_from_text(&end.final_text)) {
                        Some(pair) => Ok(pair),
                        None => Err("No answer returned.".into()),
                    },
                    EndReason::Interrupted => Err("Cancelled.".into()),
                    EndReason::Error(e) => Err(clip(e, 300)),
                    EndReason::UsageLimit { .. } => Err("Usage limit reached.".into()),
                };
                (res, meta)
            }
        };
        if run.cancelled {
            if let Some((dur, tok, cost)) = usage_meta {
                let mut list = self.store.project_queries(slug);
                if let Some(rec) = list.iter_mut().find(|q| q.id == query_id) {
                    rec.duration_ms = Some(dur);
                    rec.total_tokens = tok;
                    rec.cost_usd = cost;
                    let _ = self.store.save_project_queries(slug, &list);
                    self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries: list });
                }
            }
            return;
        }
        self.finish_project_query(slug, query_id, outcome, usage_meta);
    }

    fn resolve_remote_threads(&self, target_slug: &str, tids: &[String]) -> Vec<RemoteThreadRef> {
        let Some(tp) = self.projects.get(target_slug) else { return Vec::new() };
        tids.iter().filter_map(|id| tp.threads.get(id).map(|t| RemoteThreadRef { project_slug: target_slug.to_owned(), thread_id: id.clone(), title: t.title.clone() })).collect()
    }

    fn finish_project_query(&mut self, slug: &str, query_id: &str, outcome: Result<(String, Vec<String>, Vec<String>), String>, usage_meta: Option<(u64, Option<u64>, Option<f64>)>) {
        let now = self.now();
        let mut list = self.store.project_queries(slug);
        let Some(idx) = list.iter().position(|q| q.id == query_id) else { self.emit_coord(slug); return; };
        let to_slug = list[idx].to_slug.clone();
        let (answer_opt, sources, err_opt) = match outcome {
            Ok((ans, srcs, tids)) => {
                let refs = self.resolve_remote_threads(&to_slug, &tids);
                let scrub = |s: &str| envelope::scrub_thread_ids(s, |id| self.projects.get(&to_slug).and_then(|p| p.threads.get(id)).map(|t| t.title.as_str()));
                let (ans, srcs): (String, Vec<String>) = (scrub(&ans), srcs.iter().map(|s| scrub(s)).collect());
                (list[idx].status, list[idx].answer, list[idx].sources, list[idx].referenced_threads) = (ProjectQueryStatus::Done, Some(ans.clone()), srcs.clone(), refs);
                (Some(ans), srcs, None)
            }
            Err(e) => {
                let e = envelope::scrub_thread_ids(&e, |id| self.projects.get(&to_slug).and_then(|p| p.threads.get(id)).map(|t| t.title.as_str()));
                (list[idx].status, list[idx].error) = (ProjectQueryStatus::Failed, Some(e.clone())); (None, Vec::new(), Some(e))
            }
        };
        list[idx].finished_at = Some(now);
        if let Some((dur, tok, cost)) = usage_meta { (list[idx].duration_ms, list[idx].total_tokens, list[idx].cost_usd) = (Some(dur), tok, cost); }
        let done_rec = list[idx].clone();
        let _ = self.store.save_project_queries(slug, &list);
        self.emit(UiEvent::ProjectQueries { slug: slug.to_owned(), queries: list });
        // Quiet incoming 24 pt receipt in target's conversation.jsonl (must NOT set unread dot or wake target Coordinator).
        if done_rec.status == ProjectQueryStatus::Done && self.projects.contains_key(&done_rec.to_slug) {
            let incoming_id = format!("in-{}", done_rec.id);
            let mut tgt_rec = done_rec.clone();
            tgt_rec.id = incoming_id.clone();
            tgt_rec.direction = ProjectQueryDirection::Incoming;
            let mut tgt_list = self.store.project_queries(&done_rec.to_slug);
            tgt_list.push(tgt_rec);
            let _ = self.store.save_project_queries(&done_rec.to_slug, &tgt_list);
            self.emit(UiEvent::ProjectQueries { slug: done_rec.to_slug.clone(), queries: tgt_list });
            let fallback = format!("{} asked: {}", done_rec.from_name, clip(&done_rec.question, 160));
            self.conv_push(&done_rec.to_slug, ConvBody::ProjectQuery { query_id: incoming_id, text: fallback });
        }
        let ev_id = format!("pq-done-{}", done_rec.id);
        self.enqueue(
            slug,
            Event::ProjectQueryDone { target_name: done_rec.to_name, question: done_rec.question, answer: answer_opt, sources, error: err_opt },
            Some(ev_id),
            1,
            0,
        );
        self.emit_coord(slug);
    }

    // ---- /btw read-only side question (strictly isolated from conversation, dispatch, actions, and p.coord) ----

    /// Emit the active `/btw` side question if one is in flight for `slug`.
    pub(crate) fn emit_btw(&self, slug: &str) {
        if let Some(run) = self.projects.get(slug).and_then(|p| p.btw.as_ref()) {
            let answer = btw_stream_text(run);
            self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: true, question: run.question.clone(), answer, error: None });
        }
    }

    /// Run a strictly read-only `/btw` side question without writing to `conversation.jsonl`,
    /// `dispatch.jsonl`, adopting a project goal, executing actions, or preempting `p.coord`.
    fn assemble_btw_body(&self, slug: &str, settings: &crate::model::Settings, question: &str, now: i64) -> Option<String> {
        let memory = self.memory(slug);
        let library = self.library(slug).items();
        let instructions = crate::model::combined_instructions(&self.cfg.instructions, &self.store.instructions(slug));
        let (plan, plan_meta) = self.store.plan(slug);
        let safeguards = self.safeguards_by_thread(slug);
        let p = self.projects.get(slug)?;
        let threads: Vec<ThreadMeta> = p.threads.values().cloned().collect();
        Some(prompt::assemble_btw(&prompt::BtwPacket {
            project: &p.meta, settings, instructions: &instructions, memory_index: &memory.index(),
            preferences: &memory.preferences(), library: &library, threads: &threads, safeguards: &safeguards,
            plan: &plan, plan_updated: plan_meta.updated_at, conversation: &p.conv, now, question,
        }))
    }

    pub(crate) fn run_btw(&mut self, slug: &str, question: String) {
        let question = question.trim().to_owned();
        if question.is_empty() || !self.accepting(slug) {
            return;
        }
        self.cancel_btw(slug, false);
        let Some(settings) = self.eff_of(slug) else { return };
        let choice = settings.coordinator.clone();
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(problem) => {
                self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: false, question, answer: String::new(), error: Some(problem) });
                return;
            }
        };
        let now = self.now();
        let Some(body) = self.assemble_btw_body(slug, &settings, &question, now) else { return };
        let system_file = self.store.project_dir(slug).join("coordinator/btw-system.md");
        let _ = self.store.write_atomic(&system_file, prompt::BTW_SYSTEM.as_bytes());
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.btw_epoch += 1;
        let epoch = p.btw_epoch;
        let mut btw_env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        btw_env.extend([("LOOM_ROLE".into(), "btw".into()), ("LOOM_PROJECT".into(), slug.to_owned())]);
        let spec = Oneshot {
            cwd: self.store.project_dir(slug),
            prompt: body,
            system_prompt_file: Some(system_file),
            json_schema: Some(envelope::BTW_SCHEMA.to_owned()),
            model: choice.model.clone(),
            effort: Effort::parse(&choice.effort),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            max_tool_turns: Some(3),
            env: btw_env,
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let mono_now = self.clock.monotonic();
        p.btw = Some(BtwRun { epoch, question: question.clone(), cancel: None, partial: String::new(), text: String::new(), started_mono: mono_now, last_emit: mono_now, dirty: false, provider: choice.provider.clone(), model: choice.model.clone(), effort: choice.effort.clone() });
        self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: true, question, answer: String::new(), error: None });
        let (tx, slug_owned) = (self.tx.clone(), slug.to_owned());
        let (tx_err, slug_err) = (tx.clone(), slug_owned.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-btw-{slug}")).spawn(move || {
            let (tx_ev, tx_sp, s1, s2) = (tx.clone(), tx.clone(), slug_owned.clone(), slug_owned.clone());
            let result = provider
                .oneshot(&spec, &mut |ev| drop(tx_ev.send(HubMsg::BtwEvent { slug: s1.clone(), epoch, ev })), &mut |cancel| drop(tx_sp.send(HubMsg::BtwSpawned { slug: s2.clone(), epoch, cancel })))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::BtwDone { slug: slug_owned, epoch, result });
        }) {
            let _ = tx_err.send(HubMsg::BtwDone { slug: slug_err, epoch, result: Err(format!("Failed to spawn btw thread: {e}")) });
        }
    }

    pub(crate) fn cancel_btw(&mut self, slug: &str, emit_clear: bool) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let had = p.btw.take();
        p.btw_epoch += 1;
        if let Some(run) = had && let Some(c) = run.cancel { c.cancel(); }
        if emit_clear { self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: false, question: String::new(), answer: String::new(), error: None }); }
    }

    pub(crate) fn on_btw_event(&mut self, slug: &str, epoch: u64, ev: AgentEvent) {
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.btw.as_mut()).filter(|r| r.epoch == epoch) else { return };
        if !apply_stream_delta(ev, &mut run.partial, &mut run.text, &mut run.dirty) { return; }
        let (dirty, last_emit) = (run.dirty, run.last_emit);
        if dirty && self.mono_elapsed(last_emit) >= Duration::from_millis(32) { self.flush_btw_stream(slug); }
    }

    pub(crate) fn flush_btw_stream(&mut self, slug: &str) {
        let mono_now = self.mono_now();
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.btw.as_mut()) else { return };
        if !run.dirty { return; }
        run.dirty = false;
        run.last_emit = mono_now;
        let (answer, question) = (btw_stream_text(run), run.question.clone());
        self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: true, question, answer, error: None });
    }

    pub(crate) fn on_btw_done(&mut self, slug: &str, epoch: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.btw.as_ref().map(|r| r.epoch) != Some(epoch) { return; }
        let Some(run) = p.btw.take() else { return };
        let (question, answer, error) = match &result {
            Err(e) => (run.question, String::new(), Some(clip(e, 300))),
            Ok(end) => {
                let duration_ms = Some(self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64);
                let row = crate::usage::row(now, "btw", None, &run.provider, &run.model, &end.usage, end.usage.cost_total_usd)
                    .with_telemetry(Some(&run.effort), duration_ms, Some(crate::model::RoutedBy::Default));
                let _ = self.store.append_usage(slug, &row);
                self.emit_usage(slug);
                match &end.reason {
                    EndReason::Completed => match end.structured.as_ref().and_then(envelope::parse_btw_answer).or_else(|| envelope::extract_btw_from_text(&end.final_text)) {
                        Some(answer) => (run.question, answer, None),
                        None => (run.question, String::new(), Some("No answer returned.".into())),
                    },
                    EndReason::Interrupted => (String::new(), String::new(), None),
                    EndReason::Error(e) => (run.question, String::new(), Some(clip(e, 300))),
                    EndReason::UsageLimit { .. } => (run.question, String::new(), Some("Usage limit reached.".into())),
                }
            }
        };
        self.emit(UiEvent::BtwState { slug: slug.to_owned(), busy: false, question, answer, error });
    }

    // ---- Read-only prompt improvement ("Depth Slip", Option A from t-0329) ----

    /// Emit any in-flight prompt-improvement runs when a project opens.
    pub(crate) fn emit_improves(&self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let mono_now = self.mono_now();
        for (target, run) in &p.improves {
            let elapsed_secs = mono_now.saturating_duration_since(run.started_mono).as_secs();
            self.emit(UiEvent::ImproveState {
                slug: slug.to_owned(), target: target.clone(), original: run.original.clone(),
                state: crate::improve::ImprovePhase::Running { phase: crate::improve::phase_words(run.tool_count, run.writing).to_owned(), elapsed_secs, tool_count: run.tool_count, receipts: run.receipts.clone() },
            });
        }
    }

    fn improve_target_inputs(&self, slug: &str, settings: &crate::model::Settings, target: &Target, draft: &str, now: i64) -> Result<(AgentChoice, PathBuf, Option<u32>, String), String> {
        let p = self.projects.get(slug).ok_or_else(|| "Project not found.".to_owned())?;
        let instructions = crate::model::combined_instructions(&self.cfg.instructions, &self.store.instructions(slug));
        match target {
            Target::Coordinator => {
                if draft.trim().is_empty() && p.conv.is_empty() { return Err("Give me a prompt first, or start a conversation to deepen.".into()); }
                let (memory, library, (plan, plan_meta), safeguards) = (self.memory(slug), self.library(slug).items(), self.store.plan(slug), self.safeguards_by_thread(slug));
                let threads: Vec<ThreadMeta> = p.threads.values().cloned().collect();
                let body = prompt::assemble_improve(&prompt::BtwPacket {
                    project: &p.meta, settings, instructions: &instructions, memory_index: &memory.index(), preferences: &memory.preferences(),
                    library: &library, threads: &threads, safeguards: &safeguards, plan: &plan, plan_updated: plan_meta.updated_at, conversation: &p.conv, now, question: draft,
                });
                let cwd = p.meta.repos.first().map(|r| PathBuf::from(&r.path)).filter(|d| d.is_dir()).unwrap_or_else(|| self.store.project_dir(slug));
                let cap = (p.meta.repos.len() <= 1).then_some(crate::improve::MAX_TOOL_TURNS);
                Ok((settings.coordinator.clone(), cwd, cap, body))
            }
            Target::Thread(tid) => {
                let t = p.threads.get(tid).ok_or_else(|| "Thread not found.".to_owned())?;
                if t.read_only() { return Err("This thread is closed and read-only.".into()); }
                let transcript = self.store.transcript(slug, tid);
                if draft.trim().is_empty() && transcript.is_empty() { return Err("Give me a prompt first, or start this thread to deepen its task.".into()); }
                let body = crate::improve::assemble_thread_body(&p.meta, settings, &instructions, t, &transcript, draft);
                let thread_cwd = PathBuf::from(&t.cwd);
                let cwd = if thread_cwd.is_dir() { thread_cwd } else { self.store.project_dir(slug) };
                Ok((AgentChoice { provider: t.provider.clone(), model: t.model.clone(), effort: t.effort.clone() }, cwd, Some(crate::improve::MAX_TOOL_TURNS), body))
            }
        }
    }

    pub(crate) fn run_improve(&mut self, slug: &str, target: Target, draft: String) {
        if !self.accepting(slug) {
            return;
        }
        self.cancel_improve(slug, &target, false);
        let Some(settings) = self.eff_of(slug) else { return };
        let now = self.now();
        let (choice, cwd, max_tool_turns, body) = match self.improve_target_inputs(slug, &settings, &target, &draft, now) {
            Ok(v) => v,
            Err(error) => {
                self.emit(UiEvent::ImproveState { slug: slug.to_owned(), target, original: draft, state: crate::improve::ImprovePhase::Failed { error } });
                return;
            }
        };
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(error) => {
                self.emit(UiEvent::ImproveState { slug: slug.to_owned(), target, original: draft, state: crate::improve::ImprovePhase::Failed { error } });
                return;
            }
        };
        let system_file = self.store.project_dir(slug).join("coordinator/improve-system.md");
        let _ = self.store.write_atomic(&system_file, crate::improve::DEPTH_SYSTEM.as_bytes());
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.improve_epoch += 1;
        let epoch = p.improve_epoch;
        let spec = build_improve_spec(&self.cfg, &p.meta, &target, &choice, cwd, max_tool_turns, body, system_file);
        let mono_now = self.clock.monotonic();
        p.improves.insert(target.clone(), ImproveRun {
            epoch, original: draft.clone(), cancel: None, started_mono: mono_now, last_emit: mono_now, last_elapsed: 0,
            dirty: false, writing: false, tool_count: 0, receipts: Vec::new(),
            provider: choice.provider.clone(), model: choice.model.clone(), effort: choice.effort.clone(),
        });
        self.emit(UiEvent::ImproveState {
            slug: slug.to_owned(), target: target.clone(), original: draft,
            state: crate::improve::ImprovePhase::Running { phase: crate::improve::phase_words(0, false).to_owned(), elapsed_secs: 0, tool_count: 0, receipts: Vec::new() },
        });
        spawn_improve_oneshot(self.tx.clone(), slug.to_owned(), target, epoch, provider, spec);
    }

    pub(crate) fn cancel_improve(&mut self, slug: &str, target: &Target, emit_clear: bool) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let had = p.improves.remove(target);
        p.improve_epoch += 1;
        if let Some(run) = had && let Some(c) = run.cancel { c.cancel(); }
        if emit_clear { self.emit(UiEvent::ImproveState { slug: slug.to_owned(), target: target.clone(), original: String::new(), state: crate::improve::ImprovePhase::Cleared }); }
    }

    pub(crate) fn cancel_all_improves(&mut self, slug: &str, emit_clear: bool) {
        let targets: Vec<Target> = self.projects.get(slug).map(|p| p.improves.keys().cloned().collect()).unwrap_or_default();
        for t in targets {
            self.cancel_improve(slug, &t, emit_clear);
        }
    }

    pub(crate) fn on_improve_event(&mut self, slug: &str, target: &Target, epoch: u64, ev: AgentEvent) {
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.improves.get_mut(target)).filter(|r| r.epoch == epoch) else { return };
        let mut immediate = false;
        match ev {
            AgentEvent::ToolStarted { id, name, input } => {
                run.tool_count += 1;
                let receipt = crate::improve::ToolReceipt {
                    id,
                    tool: crate::improve::short_tool_name(&name),
                    detail: crate::improve::tool_detail(&name, &input),
                    state: crate::improve::ReceiptState::Running,
                };
                if run.receipts.len() >= crate::improve::MAX_RECEIPTS {
                    run.receipts.remove(0);
                }
                run.receipts.push(receipt);
                run.dirty = true;
                immediate = true;
            }
            AgentEvent::ToolFinished { id, is_error, .. } => {
                if let Some(r) = run.receipts.iter_mut().find(|r| r.id == id) {
                    r.state = if is_error { crate::improve::ReceiptState::Error } else { crate::improve::ReceiptState::Ok };
                }
                run.dirty = true;
                immediate = true;
            }
            AgentEvent::StructuredDelta { .. } | AgentEvent::TextDelta { .. } if !run.writing => { run.writing = true; run.dirty = true; immediate = true; }
            AgentEvent::StructuredReset if run.writing => { run.writing = false; run.dirty = true; }
            AgentEvent::StructuredDelta { .. } | AgentEvent::TextDelta { .. } | AgentEvent::StructuredReset
            | AgentEvent::SessionStarted { .. } | AgentEvent::TurnStarted | AgentEvent::ThinkingDelta { .. } | AgentEvent::Message { .. }
            | AgentEvent::ToolOutput { .. } | AgentEvent::PermissionRequested { .. } | AgentEvent::ApiRetry { .. } | AgentEvent::PermissionDenied { .. }
            | AgentEvent::TurnEnded { .. } | AgentEvent::MessageTaken { .. } | AgentEvent::ModelChanged { .. } | AgentEvent::CostProgress { .. } | AgentEvent::Exited { .. }
            | AgentEvent::Stderr { .. } | AgentEvent::Raw { .. } => return,
        }
        let last_emit = run.last_emit;
        if immediate || self.mono_elapsed(last_emit) >= Duration::from_millis(120) {
            self.flush_improve_target(slug, target);
        }
    }

    pub(crate) fn flush_improve_streams(&mut self, slug: &str) {
        let targets: Vec<Target> = self.projects.get(slug).map(|p| p.improves.keys().cloned().collect()).unwrap_or_default();
        for t in targets {
            self.flush_improve_target(slug, &t);
        }
    }

    fn flush_improve_target(&mut self, slug: &str, target: &Target) {
        let mono_now = self.mono_now();
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.improves.get_mut(target)) else { return };
        let elapsed_secs = mono_now.saturating_duration_since(run.started_mono).as_secs();
        if !run.dirty && elapsed_secs == run.last_elapsed {
            return;
        }
        run.dirty = false;
        run.last_emit = mono_now;
        run.last_elapsed = elapsed_secs;
        let original = run.original.clone();
        let state = crate::improve::ImprovePhase::Running {
            phase: crate::improve::phase_words(run.tool_count, run.writing).to_owned(),
            elapsed_secs,
            tool_count: run.tool_count,
            receipts: run.receipts.clone(),
        };
        self.emit(UiEvent::ImproveState { slug: slug.to_owned(), target: target.clone(), original, state });
    }

    pub(crate) fn on_improve_done(&mut self, slug: &str, target: &Target, epoch: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.improves.get(target).map(|r| r.epoch) != Some(epoch) {
            return;
        }
        let Some(run) = p.improves.remove(target) else { return };
        let elapsed_ms = self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64;
        let elapsed_secs = elapsed_ms / 1000;
        let state = match &result {
            Err(e) => crate::improve::ImprovePhase::Failed { error: clip(e, 300) },
            Ok(end) => {
                let row = crate::usage::row(now, "improve", target.thread(), &run.provider, &run.model, &end.usage, end.usage.cost_total_usd)
                    .with_telemetry(Some(&run.effort), Some(elapsed_ms), Some(crate::model::RoutedBy::Default));
                let _ = self.store.append_usage(slug, &row);
                self.emit_usage(slug);
                match &end.reason {
                    EndReason::Completed => {
                        let parsed = end
                            .structured
                            .as_ref()
                            .and_then(crate::improve::parse_result)
                            .or_else(|| crate::improve::extract_from_text(&end.final_text));
                        match parsed {
                            Some(res) => crate::improve::ImprovePhase::Ready {
                                improved: res.improved_prompt,
                                findings: res.findings,
                                elapsed_secs,
                                tool_count: run.tool_count,
                            },
                            None => crate::improve::ImprovePhase::Failed { error: "The helper returned no improved prompt.".into() },
                        }
                    }
                    EndReason::Interrupted => crate::improve::ImprovePhase::Cleared,
                    EndReason::Error(e) if e == "timeout" => crate::improve::ImprovePhase::Failed { error: format!("Helper timed out after {elapsed_secs}s.") },
                    EndReason::Error(e) => crate::improve::ImprovePhase::Failed { error: clip(e, 300) },
                    EndReason::UsageLimit { .. } => crate::improve::ImprovePhase::Failed { error: "Usage limit reached.".into() },
                }
            }
        };
        let original = if matches!(state, crate::improve::ImprovePhase::Cleared) { String::new() } else { run.original };
        self.emit(UiEvent::ImproveState { slug: slug.to_owned(), target: target.clone(), original, state });
    }

    fn ledger_path(&self, slug: &str) -> PathBuf {
        self.store.project_dir(slug).join("dispatch.jsonl")
    }

    fn post_execute_receipts(&mut self, slug: &str, mut receipts: Vec<String>, downgraded_start: bool, started_threads: &[(String, String)], turn_prunes: usize, turn_prune_prev: Option<String>) {
        if downgraded_start && !started_threads.is_empty() {
            let assigned = started_threads.iter().map(|(tid, title)| format!("@{tid} ({})", clip(title, 40))).collect::<Vec<_>>().join(", ");
            receipts.push(format!("assigned thread ids: {assigned}"));
        }
        if !receipts.is_empty() {
            if let Some(p) = self.projects.get_mut(slug) {
                crate::checkin::push_quiet_note(&mut p.checkin.quiet, "__coord_receipt__".into(), format!("Last turn action receipts: {}", receipts.join("; ")));
            }
            self.save_checkin(slug);
        }
        if !started_threads.is_empty() { self.start_queued(); }
        if turn_prunes > 1 && let Some(prev) = turn_prune_prev {
            self.emit(UiEvent::PlanUndo { slug: slug.to_owned(), label: format!("Pruned loose threads for {turn_prunes} started threads"), prev, revision: self.store.plan(slug).1.revision });
        }
    }

    fn is_dispatched(&mut self, slug: &str, key: &str) -> bool {
        let path = self.ledger_path(slug);
        let Some(p) = self.projects.get_mut(slug) else { return false };
        let set = p.dispatched_keys.get_or_insert_with(|| {
            self.store.read_jsonl::<DispatchRow>(&path).into_iter().map(|r| r.key).collect()
        });
        set.contains(key)
    }

    fn record_dispatched(&mut self, slug: &str, key: &str) {
        if let Some(set) = self.projects.get_mut(slug).and_then(|p| p.dispatched_keys.as_mut()) {
            set.insert(key.to_owned());
        }
    }

    #[expect(clippy::too_many_arguments, reason = "turn context passed directly from on_coord_done")]
    fn execute(&mut self, slug: &str, q: &QueuedEvent, plan_revision: u64, pruned_tids: &[String], actions: &[Action], turn_candidates: &[crate::memory::Candidate], hidden_notes: &[String]) -> Vec<serde_json::Value> {
        let now = self.now();
        let is_report_turn = q.origin == Origin::App;
        let (mut journal, mut read_batch, mut plan_revision) = (Vec::new(), PendingReadBatch::new(), plan_revision);
        let (mut started_threads, mut receipts, mut downgraded_start) = (Vec::<(String, String)>::new(), hidden_notes.to_vec(), false);
        let (mut turn_prune_prev, mut turn_prunes): (Option<String>, usize) = (None, 0);
        let order: Vec<(usize, &Action)> = actions.iter().enumerate().filter(|(_, a)| !matches!(a, Action::UpdatePlan { .. }))
            .chain(actions.iter().enumerate().filter(|(_, a)| matches!(a, Action::UpdatePlan { .. }))).collect();
        for (i, action) in order {
            let key = format!("{}/{}/{}", q.id, q.hop, i);
            if self.is_dispatched(slug, &key) { journal.push(json!({"key": key, "type": action.type_name(), "result": "skipped: already dispatched"})); continue; }
            self.record_dispatched(slug, &key);
            let _ = self.store.append_jsonl(&self.ledger_path(slug), &DispatchRow { key: key.clone(), action: action.type_name().into(), state: DispatchState::Intent, detail: String::new(), ts: now });
            let (plan_before, meta_before) = self.store.plan(slug);
            let result = self.execute_one(slug, q, plan_revision, action, is_report_turn, &mut read_batch, turn_candidates);
            if is_notable_action_failure(&result) {
                if result.starts_with("downgraded to suggestion:") { downgraded_start = true; }
                receipts.push(format!("{}: {result}", action.type_name()));
            }
            if let Action::StartThread { title, .. } = action {
                if let Some(tid) = result.strip_prefix("started ").and_then(|s| s.split_whitespace().next()).map(|s| s.trim_end_matches(';')) { started_threads.push((tid.to_owned(), title.clone())); }
                let rev_after = self.store.plan(slug).1.revision;
                if rev_after != meta_before.revision { turn_prune_prev.get_or_insert(plan_before); turn_prunes += 1; }
                if meta_before.revision == plan_revision { plan_revision = rev_after; }
            }
            if matches!(action, Action::UpdatePlan { .. }) && result.starts_with("plan revision ") {
                for tid in pruned_tids { self.prune_plan_for_thread(slug, tid); }
                (turn_prune_prev, turn_prunes) = (None, 0);
                let (pre_reprune, mut rev) = (self.store.plan(slug).0, self.store.plan(slug).1.revision);
                for (tid, title) in &started_threads {
                    self.prune_loose_threads_for_thread(slug, tid, title);
                    let next = self.store.plan(slug).1.revision;
                    if next != rev { turn_prune_prev.get_or_insert_with(|| pre_reprune.clone()); turn_prunes += 1; rev = next; }
                }
                plan_revision = rev;
            }
            let _ = self.store.append_jsonl(&self.ledger_path(slug), &DispatchRow { key: key.clone(), action: action.type_name().into(), state: DispatchState::Done, detail: result.clone(), ts: now });
            journal.push(json!({"key": key, "type": action.type_name(), "result": result}));
        }
        self.post_execute_receipts(slug, receipts, downgraded_start, &started_threads, turn_prunes, turn_prune_prev);
        self.finalize_read_batch(slug, q, read_batch);
        journal
    }

    fn execute_start_thread(&mut self, slug: &str, action: &Action, is_report_turn: bool) -> String {
        let Action::StartThread { title, prompt, repo, base, kind, provider, model, effort, done_when, after } = action else { return String::new() };
        let Some(p) = self.projects.get(slug) else { return "no project".into() };
        let set = self.eff(&p.meta);
        let downgrade = if p.meta.freeze_new_threads {
            Some("new threads are paused for release freeze")
        } else if is_report_turn {
            Some("work the app proposed on its own needs your go-ahead")
        } else if set.require_go_ahead {
            Some("this project asks for a go-ahead before starting threads")
        } else {
            None
        };
        if let Some(why) = downgrade {
            let item = Suggestion { title: title.clone(), prompt: prompt.clone(), repo: repo.clone(), kind: kind.clone(), effort: effort.clone(), done_when: done_when.clone(), base: base.clone(), after: after.clone(), started: None };
            self.push_suggestions(slug, why, None, vec![item]);
            return format!("downgraded to suggestion: {why}");
        }
        match self.create_thread(slug, NewThread { repo: repo.as_deref(), base: base.as_deref(), kind: kind.as_deref().and_then(ThreadKind::parse), provider: provider.as_deref(), model: model.as_deref(), effort: effort.as_deref(), ..NewThread::new(title, prompt, ThreadOrigin::Coordinator) }) {
            Some(tid) => {
                self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: format!("Coordinator sent '{}' to a new thread", clip(title.trim(), 48)) });
                self.add_done_when(slug, &tid, done_when);
                let links = self.add_links(slug, &tid, after, crate::model::LinkSource::Coordinator);
                if links.is_empty() { format!("started {tid}") } else { format!("started {tid}; {}", links.join("; ")) }
            }
            None => "refused".into(),
        }
    }

    fn execute_remember(&mut self, slug: &str, action: &Action, memory_enabled: bool, turn_candidates: &[crate::memory::Candidate], now: i64) -> String {
        let Action::Remember { file, title, hook, content, kind, tier, paths, rejected_alternatives, source, source_turn, cue, evidence, confidence, verified } = action else { return String::new() };
        if !memory_enabled {
            return "memory is off for this project".into();
        }
        let file = crate::memory::safe_file(file.as_deref(), kind.as_ref());
        let cand = crate::memory::infer_candidate_provenance(title, turn_candidates);
        let non_empty = |v: &Option<String>, fallback: Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).or(fallback);
        let resolved_source = non_empty(source, cand.source);
        let resolved_turn = source_turn.filter(|&n| n > 0).or(cand.source_turn);
        let resolved_cue = non_empty(cue, cand.cue);
        let resolved_evidence = non_empty(evidence, cand.evidence);
        let resolved_confidence = confidence.or(cand.confidence);
        let resolved_verified = non_empty(verified, cand.verified);
        let mem = self.memory(slug);
        let norm = crate::memory::norm_title(title);
        let prev_content = mem.sections(&file).into_iter().find(|s| crate::memory::norm_title(&s.title) == norm).map(|s| s.content);
        let archived_removed: Vec<String> = mem.sections(&format!("archive/{file}")).into_iter()
            .filter(|s| crate::memory::norm_title(&s.title) == norm)
            .flat_map(|s| s.content.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| format!("[archived] {l}")).collect::<Vec<_>>())
            .collect();
        match mem.remember_with_meta_and_tier(
            &file,
            title,
            content,
            kind.clone().unwrap_or(crate::memory::MemoryKind::Reference),
            crate::memory::SectionMeta {
                hook: hook.as_deref(),
                paths,
                rejected_alternatives,
                source: resolved_source.as_deref(),
                source_turn: resolved_turn,
                cue: resolved_cue.as_deref(),
                evidence: resolved_evidence.as_deref(),
                confidence: resolved_confidence,
                verified: resolved_verified.as_deref(),
            },
            *tier,
            now,
        ) {
            Ok(()) => {
                self.emit_memory(slug);
                self.maybe_curate(slug, super::maint::DreamTrigger::OverBudgetOnly);
                let mut diff = crate::model::MemoryDiff::from_change(&file, title, prev_content.as_deref(), Some(content));
                diff.removed.extend(archived_removed);
                self.conv_push(slug, ConvBody::System { text: format!("Saved to memory: {title}"), interrupted: None, memory_diff: Some(diff) });
                self.toast(format!("Saved to memory: {title}"));
                format!("remembered in {file}")
            }
            Err(e) => {
                self.note(slug, format!("Could not save a memory: {e}"));
                format!("error: {e}")
            }
        }
    }

    fn execute_forget(&mut self, slug: &str, file: &Option<String>, title: &str, now: i64) -> String {
        let file = file.as_deref().map(|f| crate::memory::safe_file(Some(f), None));
        let mem = self.memory(slug);
        let norm = crate::memory::norm_title(title);
        let candidates: Vec<String> = match file.as_deref() {
            Some(f) => vec![f.to_owned()],
            None => mem.files(),
        };
        let archive_candidates: Vec<String> = match file.as_deref() {
            Some(f) => vec![f.to_owned()],
            None => mem.archive_files(),
        };
        let mut matched_files: Vec<String> = Vec::new();
        let mut removed_lines: Vec<String> = Vec::new();
        for f in &candidates {
            let hits: Vec<_> = mem.sections(f).into_iter().filter(|s| crate::memory::norm_title(&s.title) == norm).collect();
            if !hits.is_empty() {
                matched_files.push(f.clone());
                for s in hits {
                    removed_lines.extend(s.content.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned));
                }
            }
        }
        for f in &archive_candidates {
            let rel = format!("archive/{f}");
            let hits: Vec<_> = mem.sections(&rel).into_iter().filter(|s| crate::memory::norm_title(&s.title) == norm).collect();
            if !hits.is_empty() {
                matched_files.push(rel);
                for s in hits {
                    removed_lines.extend(s.content.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| format!("[archived] {l}")));
                }
            }
        }
        match mem.forget(file.as_deref(), title, now) {
            Ok(n) => {
                self.emit_memory(slug);
                let had_removed = n > 0 || !removed_lines.is_empty();
                if had_removed {
                    let diff = crate::model::MemoryDiff {
                        file: matched_files.join(", "),
                        title: title.trim().to_owned(),
                        added: Vec::new(),
                        removed: removed_lines,
                    };
                    self.conv_push(slug, ConvBody::System { text: format!("Forgot from memory: {title}"), interrupted: None, memory_diff: Some(diff) });
                }
                self.toast(if had_removed { format!("Forgot: {title}") } else { format!("Nothing in memory matched \"{title}\"") });
                format!("removed {n}")
            }
            Err(e) => format!("error: {e}"),
        }
    }

    #[expect(clippy::too_many_arguments, reason = "plan_revision guards stale coordinator plan updates")]
    pub(crate) fn execute_one(&mut self, slug: &str, q: &QueuedEvent, plan_revision: u64, action: &Action, is_report_turn: bool, read_batch: &mut PendingReadBatch, turn_candidates: &[crate::memory::Candidate]) -> String {
        let now = self.now();
        let Some(p) = self.projects.get(slug) else { return "no project".into() };
        let set = self.eff(&p.meta);
        match action {
            Action::StartThread { .. } => self.execute_start_thread(slug, action, is_report_turn),
            Action::SendToThread { thread, message } => self.execute_send_to_thread(slug, thread, message),
            Action::SuggestThreads { items } => {
                let items = self.valid_suggestions(slug, items, false);
                if items.is_empty() { return "no valid items".into(); }
                let n = items.len();
                self.push_suggestions(slug, "", None, items);
                format!("{n} suggestion(s)")
            }
            Action::Remember { .. } => self.execute_remember(slug, action, set.memory_enabled, turn_candidates, now),
            Action::Forget { file, title } => self.execute_forget(slug, file, title, now),
            Action::SetThreadState { thread, state, reason } => match StateKind::parse(state) {
                Some(to) if p.threads.contains_key(thread) => {
                    self.set_state(slug, thread, &Ev::Set(to, reason.clone().unwrap_or_default()));
                    let after = self.projects.get(slug).and_then(|p| p.threads.get(thread)).map(|t| t.state.kind());
                    if after == Some(to) { format!("{thread} → {state}") } else { format!("ignored: {thread} could not transition to {state}") }
                }
                _ => "invalid thread or state".into(),
            },
            Action::StopThread { thread } => if p.threads.contains_key(thread) { self.pause_thread_autopilot_by_user(slug, thread); let _ = self.stop_thread(slug, thread); format!("stopped {thread}") } else { "unknown thread".into() },
            Action::ReadThread { thread } => self.collect_read_thread(slug, q, thread, read_batch),
            Action::ReadGithub { repo, pr, thread } => {
                if q.hop >= MAX_HOPS { "skipped: digest limit reached".into() } else { self.collect_read_github(slug, repo.as_deref(), *pr, thread.as_deref(), read_batch) }
            }
            Action::ProposeInstructions { content } => {
                if content.chars().count() > INSTRUCTIONS_LIMIT {
                    self.note(slug, format!("The coordinator proposed instructions longer than {INSTRUCTIONS_LIMIT} characters; ignored."));
                    return "too long".into();
                }
                self.conv_push(slug, ConvBody::Proposal { text: content.clone(), status: CardStatus::Open });
                "proposal shown".into()
            }
            Action::SetSetting { key, value } => self.execute_set_setting(slug, key, value),
            Action::AddSafeguards { thread, safeguards } => self.add_safeguards(slug, thread, safeguards),
            Action::UpdatePlan { markdown } => self.update_plan_guarded(slug, markdown, Some(plan_revision)),
            Action::ProposeRemote { op, thread, repo, reason } => self.propose_remote(slug, op, thread.as_deref(), repo.as_deref(), reason.as_deref()),
            Action::ProposeProjectQuery { target, question } => {
                if q.from_project_query || matches!(q.event, Event::ProjectQueryDone { .. }) {
                    "skipped: cross-project follow-up query depth limit reached".into()
                } else {
                    self.propose_project_query(slug, target, question, q.origin == Origin::User)
                }
            }
            Action::ProposeProjectAction { .. } => self.propose_project_action(slug, action),
        }
    }

    fn execute_send_to_thread(&mut self, slug: &str, thread: &str, message: &str) -> String {
        let Some(title) = self.projects.get(slug).and_then(|p| p.threads.get(thread)).map(|t| t.title.clone()) else {
            self.note(slug, format!("The coordinator tried to message `{thread}`, which does not exist."));
            return "unknown thread".into();
        };
        if let Some(t) = self.thread_mut(slug, thread) {
            t.coord_pending = true;
            t.user_driven = false;
        }
        if self.answer_question_with_text(slug, thread, message) {
            self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: format!("Coordinator answered question in '{}'", clip(&title, 48)) });
            return format!("answered question in {thread}");
        }
        // `send_to_thread` tells the user why it refuses. The coordinator needs to know as well.
        let refused = self.resolve_peer(slug, "", thread).err();
        self.send_to_thread(slug, thread, message);
        if let Some(why) = refused {
            return format!("not sent to {thread}: {why}");
        }
        if let Some(rt) = self.rt(slug, thread) && !message.trim().is_empty() {
            rt.coord_message = Some(clip(message, 200));
        }
        self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: format!("Coordinator sent a follow-up to '{}'", clip(&title, 48)) });
        format!("sent to {thread}")
    }

    fn collect_read_thread(&self, slug: &str, q: &QueuedEvent, thread: &str, read_batch: &mut PendingReadBatch) -> String {
        if !self.projects.get(slug).is_some_and(|p| p.threads.contains_key(thread)) {
            return "unknown thread".into();
        }
        if q.hop >= MAX_HOPS {
            return "skipped: digest limit reached".into();
        }
        if !read_batch.seen_keys.insert(format!("thread:{thread}")) {
            return "skipped: duplicate read in batch".into();
        }
        let digest = self.thread_digest(slug, thread);
        let slot = read_batch.alloc_slot();
        read_batch.sync_items.push((slot, ReadDigestItem::Thread { thread: thread.to_owned(), digest }));
        read_batch.labels.push(format!("@{thread}"));
        read_batch.all_memory = false;
        format!("digest of {thread} queued")
    }

    fn execute_set_setting(&mut self, slug: &str, key: &str, value: &serde_json::Value) -> String {
        let edit = match (key, value) {
            ("max_parallel_threads", v) => v.as_u64().map(|n| ProjectEdit::MaxParallelThreads(n as usize)),
            ("require_go_ahead", v) => v.as_bool().map(ProjectEdit::RequireGoAhead),
            _ => None,
        };
        match edit {
            Some(edit) => match self.update_project(slug, edit) {
                Ok(()) => format!("{key} updated"),
                Err(e) => {
                    self.toast(e.clone());
                    format!("{key} not saved: {e}")
                }
            },
            None => format!("unsupported setting {key}"),
        }
    }

    /// Resolve one `Action::ReadGithub` target and add it to the current turn's `PendingReadBatch`
    /// (as an async `GithubJob` when valid, or an immediate fallback digest when unresolvable).
    fn resolve_github_job(
        p: &super::Proj,
        repo_filter: Option<&str>,
        pr_number: Option<u64>,
        thread_id: Option<&str>,
    ) -> std::result::Result<(String, GithubJob), (String, String)> {
        let available: Vec<&str> = p.meta.repos.iter().map(|r| r.name.as_str()).collect();
        let avail_str = || if available.is_empty() { "(none)".to_owned() } else { available.join(", ") };
        let find_repo = |name: &str| p.meta.repos.iter().find(|r| r.name == name).map(|r| (r.name.clone(), PathBuf::from(&r.path)));
        let only_repo = || (p.meta.repos.len() == 1).then(|| (p.meta.repos[0].name.clone(), PathBuf::from(&p.meta.repos[0].path)));

        if let Some(tid) = thread_id {
            let Some(t) = p.threads.get(tid) else {
                return Err((tid.to_owned(), format!("Thread `{tid}` was not found in this project.")));
            };
            let repo_choice = t.repo().and_then(find_repo).or_else(|| repo_filter.and_then(find_repo)).or_else(only_repo);
            let target_ref = pr_number.map(|n| n.to_string()).or_else(|| t.pr.as_ref().map(|k| k.number.to_string())).or_else(|| t.branch().map(str::to_owned));
            return match (repo_choice, target_ref) {
                (Some((repo_name, repo_path)), Some(target_ref)) => Ok((tid.to_owned(), GithubJob::Detail { repo_name, repo_path, target_ref, hint: Some(format!("{tid} · {}", t.title)) })),
                _ => Err((tid.to_owned(), format!("Thread `{tid}` ({}) has no repository branch or pull request on GitHub.", t.title))),
            };
        }
        if let Some(num) = pr_number {
            let repo_choice = if let Some(name) = repo_filter {
                find_repo(name).ok_or_else(|| format!("Repository `{name}` was not found in this project. Available repositories: {}.", avail_str()))
            } else if let Some(only) = only_repo() {
                Ok(only)
            } else if p.meta.repos.is_empty() {
                Err("No repositories are configured in this project.".to_owned())
            } else {
                Err(format!("Specify `repo` when inspecting PR #{num} in a multi-repository project. Available repositories: {}.", avail_str()))
            };
            return match repo_choice {
                Ok((repo_name, repo_path)) => Ok((format!("{repo_name}#{num}"), GithubJob::Detail { repo_name, repo_path, target_ref: num.to_string(), hint: None })),
                Err(msg) => Err((format!("#{num}"), msg)),
            };
        }
        if let Some(name) = repo_filter {
            return match find_repo(name) {
                Some(r) => Ok((name.to_owned(), GithubJob::List { repos: vec![r] })),
                None => Err((name.to_owned(), format!("Repository `{name}` was not found in this project. Available repositories: {}.", avail_str()))),
            };
        }
        if p.meta.repos.is_empty() {
            return Err(("all".to_owned(), "No repositories are configured in this project.".to_owned()));
        }
        let repos = p.meta.repos.iter().map(|r| (r.name.clone(), PathBuf::from(&r.path))).collect();
        Ok(("all".to_owned(), GithubJob::List { repos }))
    }

    fn collect_read_github(
        &self,
        slug: &str,
        repo_filter: Option<&str>,
        pr_number: Option<u64>,
        thread_id: Option<&str>,
        read_batch: &mut PendingReadBatch,
    ) -> String {
        let Some(p) = self.projects.get(slug) else { return "no project".into() };
        let repo_filter = repo_filter.map(str::trim).filter(|s| !s.is_empty());
        let thread_id = thread_id.map(str::trim).filter(|s| !s.is_empty());
        let resolved = Self::resolve_github_job(p, repo_filter, pr_number, thread_id);
        let scope = match &resolved {
            Ok((s, _)) | Err((s, _)) => s.clone(),
        };
        if !read_batch.seen_keys.insert(format!("github:{scope}")) {
            return "skipped: duplicate read in batch".into();
        }
        read_batch.labels.push(prompt::github_scope_label(&scope));
        read_batch.all_memory = false;
        let slot = read_batch.alloc_slot();
        match resolved {
            Ok((scope, job)) => {
                read_batch.github_jobs.push((slot, scope.clone(), job));
                format!("github status ({scope}) requested")
            }
            Err((scope, digest)) => {
                read_batch.sync_items.push((slot, ReadDigestItem::Github { scope: scope.clone(), digest }));
                format!("github digest ({scope}) queued")
            }
        }
    }

    fn finalize_read_batch(&mut self, slug: &str, q: &QueuedEvent, read_batch: PendingReadBatch) {
        if read_batch.is_empty() {
            return;
        }
        let original = event_original_text(&q.event);
        let (hop, origin) = (q.hop + 1, q.origin);
        let prior = prior_read_items(&q.event);
        let prior_offset = prior.len();
        if read_batch.github_jobs.is_empty() {
            let mut combined: Vec<ReadDigestItem> = prior;
            let ordered: BTreeMap<usize, ReadDigestItem> = read_batch.sync_items.into_iter().collect();
            merge_read_items(&mut combined, ordered.into_values());
            let Some(ev) = build_read_followup_event(combined, original) else { return };
            let from_pq = q.from_project_query || matches!(q.event, Event::ProjectQueryDone { .. });
            self.queue_push(slug, ev, Some(q.id.clone()), hop, 0, origin, 0, Vec::new());
            if let Some(queued) = self.projects.get_mut(slug).and_then(|p| p.queue.last_mut()) {
                queued.from_project_query |= from_pq;
                if origin == Origin::User { queued.immediate = true; }
            }
            return;
        }
        let mut completed: BTreeMap<usize, ReadDigestItem> = prior.into_iter().enumerate().collect();
        for (slot, item) in read_batch.sync_items {
            completed.insert(prior_offset + slot, item);
        }
        let shifted_github: Vec<(usize, String, GithubJob)> = read_batch.github_jobs.into_iter().map(|(slot, scope, job)| (prior_offset + slot, scope, job)).collect();
        let pending_github_scopes: Vec<(usize, String)> = shifted_github.iter().map(|(slot, scope, _)| (*slot, scope.clone())).collect();
        let status = prompt::format_read_status(&read_batch.labels, read_batch.all_memory);
        let from_project_query = q.from_project_query || matches!(q.event, Event::ProjectQueryDone { .. });
        let Some(p) = self.projects.get_mut(slug) else { return };
        let epoch = p.epoch;
        let fallback_scopes = pending_github_scopes.clone();
        p.read_batch_in_flight = Some(ReadBatchInFlight { epoch, event_id: q.id.clone(), hop, origin, original, source_event: q.event.clone(), source_hop: q.hop, completed, pending_github_scopes, status, from_project_query });
        let (tx, slug_owned, gh_bin, jobs) = (self.tx.clone(), slug.to_owned(), self.gh_bin.clone(), shifted_github);
        let (tx_err, slug_err) = (tx.clone(), slug_owned.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-gh-read-{slug}")).spawn(move || {
            let results = execute_github_jobs(jobs, gh_bin.as_deref());
            let _ = tx.send(HubMsg::CoordReadBatchDone { slug: slug_owned, epoch, results });
        }) {
            let results = fallback_scopes.into_iter().map(|(slot, scope)| (slot, scope.clone(), format!("Could not read {scope}: failed to spawn GitHub read thread ({e})"))).collect();
            let _ = tx_err.send(HubMsg::CoordReadBatchDone { slug: slug_err, epoch, results });
        }
    }

    pub(crate) fn on_coord_read_batch_done(
        &mut self,
        slug: &str,
        epoch: u64,
        results: Vec<(usize, String, String)>,
    ) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.read_batch_in_flight.as_ref().map(|b| b.epoch) != Some(epoch) {
            return;
        }
        let Some(mut batch) = p.read_batch_in_flight.take() else { return };
        for (slot, scope, digest) in results {
            batch.completed.insert(slot, ReadDigestItem::Github { scope, digest });
        }
        let mut deduped = Vec::new();
        merge_read_items(&mut deduped, batch.completed.into_values());
        if let Some(ev) = build_read_followup_event(deduped, batch.original) {
            self.queue_push(slug, ev, Some(batch.event_id), batch.hop, 0, batch.origin, 0, Vec::new());
            if let Some(queued) = self.projects.get_mut(slug).and_then(|p| p.queue.last_mut()) {
                queued.from_project_query |= batch.from_project_query;
                if batch.origin == Origin::User { queued.immediate = true; }
            }
        }
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// What the coordinator reads about a thread: header first (`coordinator::digest`).
    pub(crate) fn thread_digest(&self, slug: &str, tid: &str) -> String {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return String::new() };
        let dir = self.store.thread_dir(slug, tid).join("reports");
        let mut paths: Vec<_> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        paths.sort();
        let reports: Vec<String> = paths.iter().rev().take(3).rev().filter_map(|p| std::fs::read_to_string(p).ok()).collect();
        let transcript = self.store.transcript(slug, tid);
        let cwd = std::path::Path::new(&t.cwd);
        let files = match (&t.branch(), &t.base_oid()) {
            (Some(_), Some(base)) if cwd.join(".git").exists() => {
                let eff = crate::git::effective_base(cwd, base, t.base().unwrap_or_default());
                crate::git::changed_files(cwd, &eff)
            }
            (None, _) if t.repo().is_none() => newest_files(cwd, 30),
            _ => Vec::new(),
        };
        let safeguards = self.checks_of(slug, tid);
        let head = if safeguards.is_empty() { None } else { self.thread_head(slug, tid) };
        let advisor = self.store.advisor(slug, tid);
        crate::coordinator::digest::digest(&crate::coordinator::digest::Inputs { thread: &t, transcript: &transcript, reports: &reports, files: &files, safeguards: &safeguards, head: head.as_deref(), advisor: advisor.as_ref() })
    }

    /// Post a suggestions card. Open suggestions cards from an earlier exchange (a user or
    /// coordinator message came after them) become `replaced`: they stay startable, but no longer
    /// count on the project row. Cards from the same turn stay open. `from`: the thread whose
    /// report suggested them (`why` is then the source line, for example "Suggested by <title>").
    pub(crate) fn push_suggestions(&mut self, slug: &str, why: &str, from: Option<&str>, items: Vec<Suggestion>) {
        let older: Vec<u64> = self
            .projects
            .get(slug)
            .map(|p| {
                let since = p.conv.iter().rev().find(|e| matches!(e.body, ConvBody::User { .. } | ConvBody::Coordinator { .. })).map_or(0, |e| e.n);
                p.conv.iter().filter(|e| matches!(e.body, ConvBody::Suggestions(SuggestionCard { status: CardStatus::Open, .. })) && e.n < since).map(|e| e.n).collect()
            })
            .unwrap_or_default();
        for n in older {
            self.set_card(slug, n, CardStatus::Replaced);
        }
        self.conv_push(slug, ConvBody::Suggestions(SuggestionCard { text: why.to_owned(), thread: from.map(str::to_owned), items, status: CardStatus::Open }));
    }

    pub(crate) fn valid_suggestions(&self, slug: &str, items: &[Suggestion], from_thread: bool) -> Vec<Suggestion> {
        let Some(p) = self.projects.get(slug) else { return Vec::new() };
        items.iter().filter(|i| !i.title.trim().is_empty() && !i.prompt.trim().is_empty()).take(crate::report::MAX_SUGGESTIONS)
            .map(|i| Suggestion { started: None, ..p.meta.place_suggestion(i, from_thread) }).collect()
    }

    pub(crate) fn start_suggestion(&mut self, slug: &str, entry: u64, index: Option<usize>) {
        if !self.accepting(slug) { return; }
        let Some(p) = self.projects.get(slug) else { return };
        if p.meta.freeze_new_threads { self.toast(super::threads::RELEASE_FREEZE_TOAST); return; }
        let Some(ConvBody::Suggestions(SuggestionCard { items, thread, .. })) = p.conv.iter().find(|e| e.n == entry).map(|e| &e.body) else { return };
        let items: Vec<Suggestion> = items.iter().map(|it| p.meta.place_suggestion(it, thread.is_some())).collect();
        let picks: Vec<usize> = match index { Some(i) => vec![i], None => (0..items.len()).collect() };
        let mut started_any = false;
        for i in picks {
            let Some(item) = items.get(i).filter(|it| it.started.is_none()) else { continue };
            if let Some(tid) = self.create_thread(slug, NewThread { repo: item.repo.as_deref(), base: item.base.as_deref(), kind: item.kind.as_deref().and_then(ThreadKind::parse), effort: item.effort.as_deref(), ..NewThread::new(&item.title, &item.prompt, ThreadOrigin::Suggestion) }) {
                self.add_done_when(slug, &tid, &item.done_when);
                self.add_links(slug, &tid, &item.after, crate::model::LinkSource::Coordinator);
                self.conv_update(slug, entry, |b| {
                    if let ConvBody::Suggestions(SuggestionCard { items, status, .. }) = b {
                        if let Some(it) = items.get_mut(i) { it.started = Some(tid.clone()); }
                        if items.iter().all(|it| it.started.is_some()) { *status = CardStatus::Started; }
                    }
                });
                started_any = true;
            }
        }
        if started_any { self.start_queued(); }
    }

    pub(crate) fn apply_proposal(&mut self, slug: &str, entry: u64, apply: bool) {
        if self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry)).is_some_and(|e| matches!(e.body, ConvBody::RoutingProposal { .. })) {
            self.apply_routing_proposal(slug, entry, apply);
            return;
        }
        let open = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry)).and_then(|e| {
            if let ConvBody::Proposal { text, status: CardStatus::Open } = &e.body { Some(text.clone()) } else { None }
        });
        let Some(text) = open else { return };
        if apply {
            if let Err(e) = self.store.save_instructions(slug, &text) {
                self.toast(e.to_string());
                return;
            }
            self.emit(UiEvent::Instructions { slug: slug.to_owned(), text });
        }
        self.set_card(slug, entry, if apply { CardStatus::Applied } else { CardStatus::Dismissed });
    }

    /// Flush batched thread reports into one coordinator event (with any memory candidates): a
    /// catch-up when the person has just come back, otherwise a `thread_reports` turn. Applies
    /// stale-event drops, quiet-thread notes, and same-failure merging at flush time.
    pub(crate) fn flush_reports(&mut self, slug: &str) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.checkin.pending.is_empty() || p.coord.is_some() || p.read_batch_in_flight.is_some() {
            return;
        }
        let pending = std::mem::take(&mut p.checkin.pending);
        p.checkin.due = None;
        let facts: HashMap<String, crate::checkin::ThreadFacts> = p
            .threads
            .iter()
            .map(|(tid, t)| (tid.clone(), crate::checkin::ThreadFacts { state: t.state.kind(), holds_slot: p.live.get(tid).is_some_and(|l| l.holds_slot()), quiet: t.quiet }))
            .collect();
        let settled = crate::checkin::settle(pending, &facts, &p.checkin.told, now);
        for (tid, note) in settled.notes {
            crate::checkin::push_quiet_note(&mut p.checkin.quiet, tid, note);
        }
        if settled.lines.is_empty() {
            let catch_up = p.checkin.batch.catch_up;
            p.checkin.batch = away::Batch { catch_up, ..away::Batch::default() };
            self.save_checkin(slug);
            return;
        }
        let told_taken = settled.told_signatures;
        let friction_taken = if p.checkin.batch.catch_up.is_some() { p.checkin.pending_friction.clone() } else { Vec::new() };
        let mut body = settled.lines.join("\n\n");
        append_friction_summary(&mut body, &friction_taken);
        self.save_checkin(slug);
        let Some(memory_on) = self.eff_of(slug).map(|e| e.memory_enabled) else { return };
        let inbox_skip = self.projects.get(slug).map_or(0, |p| p.curating_inbox);
        let taken = if memory_on {
            let cands = self.memory(slug).peek_urgent_inbox_after(inbox_skip, 20);
            append_memory_candidates(&mut body, &cands);
            cands.len()
        } else {
            0
        };
        let event = self.report_event(slug, body);
        self.queue_push(slug, event, None, 0, 0, Origin::App, taken, friction_taken);
        if let Some(q) = self.projects.get_mut(slug).and_then(|p| p.queue.last_mut()) {
            if taken > 0 && inbox_skip > 0 { q.inbox_skip = inbox_skip; }
            q.told_taken = told_taken;
        }
        self.pump(slug);
    }
}

/// Step down coordinator effort by one notch for routine `ThreadReports` turns so no-op report
/// wakeups spend fewer thinking tokens while user turns and catch-ups keep full configured effort.
fn coordinator_effort_for_event(event: &Event, configured: &str, supported: Option<&Vec<String>>) -> String {
    if !matches!(event, Event::ThreadReports { .. }) {
        return configured.to_owned();
    }
    let lower = configured.trim().to_ascii_lowercase();
    let stepped = match lower.as_str() {
        "max" | "xhigh" => "high",
        "high" => "medium",
        "medium" => "low",
        other => other,
    };
    if let Some(levels) = supported.filter(|l| !l.is_empty()) && !levels.iter().any(|l| l == stepped) {
        return configured.to_owned();
    }
    stepped.to_owned()
}

fn is_notable_action_failure(result: &str) -> bool {
    result.starts_with("downgraded to suggestion:")
        || result.starts_with("error:")
        || result.starts_with("ignored:")
        || result.starts_with("not sent to ")
        || result.starts_with("skipped: digest limit")
        || result.starts_with("unsupported setting")
        || result.starts_with("unknown remote op")
        || result.starts_with("no thread ")
        || result.contains("not found")
        || matches!(result, "refused" | "unknown thread" | "invalid thread or state" | "no valid items" | "stale revision" | "too long")
}

fn apply_stream_delta(ev: AgentEvent, partial: &mut String, text: &mut String, dirty: &mut bool) -> bool {
    match ev {
        AgentEvent::StructuredDelta { partial_json } => { partial.push_str(&partial_json); *dirty = true; true }
        AgentEvent::StructuredReset => { partial.clear(); *dirty = true; true }
        AgentEvent::TextDelta { text: delta, .. } => { text.push_str(&delta); if partial.is_empty() { *dirty = true; } true }
        AgentEvent::SessionStarted { .. } | AgentEvent::TurnStarted | AgentEvent::ThinkingDelta { .. } | AgentEvent::Message { .. }
        | AgentEvent::ToolStarted { .. } | AgentEvent::ToolOutput { .. } | AgentEvent::ToolFinished { .. } | AgentEvent::PermissionRequested { .. }
        | AgentEvent::ApiRetry { .. } | AgentEvent::PermissionDenied { .. } | AgentEvent::TurnEnded { .. } | AgentEvent::MessageTaken { .. }
        | AgentEvent::ModelChanged { .. } | AgentEvent::CostProgress { .. } | AgentEvent::Exited { .. } | AgentEvent::Stderr { .. } | AgentEvent::Raw { .. } => false,
    }
}

fn spawn_coord_oneshot(tx: std::sync::mpsc::Sender<HubMsg>, slug_owned: String, epoch: u64, provider: Arc<dyn loom_engine::Provider>, spec: Oneshot) {
    let (tx_err, slug_err) = (tx.clone(), slug_owned.clone());
    if let Err(e) = std::thread::Builder::new().name(format!("loom-coord-{slug_owned}")).spawn(move || {
        let (tx_ev, tx_sp, s1, s2) = (tx.clone(), tx.clone(), slug_owned.clone(), slug_owned.clone());
        let result = provider.oneshot(&spec, &mut |ev| drop(tx_ev.send(HubMsg::Coord { slug: s1.clone(), epoch, ev })), &mut |cancel| drop(tx_sp.send(HubMsg::CoordSpawned { slug: s2.clone(), epoch, cancel }))).map_err(|e| format!("{e:#}"));
        let _ = tx.send(HubMsg::CoordDone { slug: slug_owned, epoch, result });
    }) {
        let _ = tx_err.send(HubMsg::CoordDone { slug: slug_err, epoch, result: Err(format!("Failed to spawn coordinator thread: {e}")) });
    }
}

#[expect(clippy::too_many_arguments, reason = "pure builder assembling Oneshot fields from Hub + target inputs")]
fn build_improve_spec(cfg: &crate::model::Config, meta: &Project, target: &Target, choice: &AgentChoice, cwd: PathBuf, max_tool_turns: Option<u32>, prompt: String, system_file: PathBuf) -> Oneshot {
    let mut env = crate::model::merged_env(&cfg.env, &meta.env);
    env.extend([("LOOM_ROLE".into(), "improve".into()), ("LOOM_PROJECT".into(), meta.slug.clone())]);
    if let Some(tid) = target.thread() { env.push(("LOOM_THREAD".into(), tid.to_owned())); }
    Oneshot {
        cwd, prompt, system_prompt_file: Some(system_file), json_schema: Some(crate::improve::SCHEMA.to_owned()),
        model: choice.model.clone(), effort: Effort::parse(&choice.effort),
        tools: vec!["Read".into(), "Glob".into(), "Grep".into()], max_tool_turns, env,
        max_budget_usd: cfg.max_budget_usd, timeout_secs: cfg.coordinator_timeout_secs,
    }
}

fn spawn_improve_oneshot(tx: std::sync::mpsc::Sender<HubMsg>, slug_owned: String, target: Target, epoch: u64, provider: Arc<dyn loom_engine::Provider>, spec: Oneshot) {
    let (tx_err, slug_err, target_err) = (tx.clone(), slug_owned.clone(), target.clone());
    if let Err(e) = std::thread::Builder::new().name(format!("loom-improve-{slug_owned}")).spawn(move || {
        let (tx_ev, tx_sp, s1, s2, t1, t2) = (tx.clone(), tx.clone(), slug_owned.clone(), slug_owned.clone(), target.clone(), target.clone());
        let result = provider.oneshot(&spec, &mut |ev| drop(tx_ev.send(HubMsg::ImproveEvent { slug: s1.clone(), target: t1.clone(), epoch, ev })), &mut |cancel| drop(tx_sp.send(HubMsg::ImproveSpawned { slug: s2.clone(), target: t2.clone(), epoch, cancel }))).map_err(|e| format!("{e:#}"));
        let _ = tx.send(HubMsg::ImproveDone { slug: slug_owned, target, epoch, result });
    }) {
        let _ = tx_err.send(HubMsg::ImproveDone { slug: slug_err, target: target_err, epoch, result: Err(format!("Failed to spawn improve helper: {e}")) });
    }
}

fn execute_github_jobs(jobs: Vec<(usize, String, GithubJob)>, gh_bin: Option<&std::path::Path>) -> Vec<(usize, String, String)> {
    if jobs.len() == 1 {
        return jobs.into_iter().map(|(slot, scope, job)| (slot, scope, run_github_job(job, gh_bin))).collect();
    }
    std::thread::scope(|s| {
        let handles: Vec<_> = jobs.into_iter().map(|(slot, scope, job)| s.spawn(move || (slot, scope, run_github_job(job, gh_bin)))).collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

fn append_friction_summary(body: &mut String, friction: &[crate::model::FrictionEntry]) {
    if friction.is_empty() {
        return;
    }
    body.push_str(&format!("\n\nNew harness issues logged to friction.jsonl ({} new):\n", friction.len()));
    for f in friction {
        if f.evidence.is_empty() {
            body.push_str(&format!("- {}: {}\n", f.thread, clip(&f.what, 200)));
        } else {
            body.push_str(&format!("- {}: {} (evidence: {})\n", f.thread, clip(&f.what, 200), clip(&f.evidence, 200)));
        }
    }
}

fn append_memory_candidates(body: &mut String, cands: &[crate::memory::Candidate]) {
    if cands.is_empty() {
        return;
    }
    body.push_str("\n\nMemory candidates proposed by threads (accept the worthwhile ones with \"remember\", ignore the rest):\n");
    for c in cands {
        let mut extra = String::new();
        if !c.paths.is_empty() {
            extra.push_str(&format!(" [paths: {}]", c.paths.join(", ")));
        }
        if !c.rejected_alternatives.is_empty() {
            extra.push_str(&format!(" (rejected: {})", c.rejected_alternatives.join("; ")));
        }
        body.push_str(&format!("- from {} [{}] {}: {}{}\n", c.thread, c.kind.as_str(), c.title, clip(&c.content, 400), extra));
    }
}

/// Update an existing coordinator turn journal in place (`state` and `finished`), preserving
/// `prompt`, `started`, `hop`, and `attempt` recorded when the turn began.
pub(crate) fn mark_turn_journal(store: &Store, path: &std::path::Path, turn: u64, event: &str, event_id: &str, state: &str, finished: i64) {
    let mut v = store.read_json::<serde_json::Value>(path)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({"n": turn, "event": event, "event_id": event_id}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("state".into(), json!(state));
        obj.insert("finished".into(), json!(finished));
    }
    let _ = store.write_json(path, &v);
}

/// Human-readable name for a coordinator event (never leaks raw snake_case `type_name()`).
pub(crate) fn event_words(e: &Event) -> &'static str {
    match e {
        Event::UserMessage { .. } | Event::Repair { .. } => "your message",
        Event::ThreadReports { .. } => "thread updates",
        Event::CatchUp { .. } => "the catch-up summary",
        Event::ProjectCreated => "project setup",
        Event::ThreadDigest { .. } => "thread details",
        Event::GithubDigest { .. } => "GitHub status",
        Event::ReadBatch { .. } => "requested details",
        Event::RemoteOpDone { .. } => "a remote operation result",
        Event::ProjectQueryDone { .. } => "a cross-project reply",
    }
}

/// Bound the combined digest length of a batched read hop while letting shorter digests donate
/// unused budget to longer ones in the same batch.
fn apply_batch_digest_budget(items: &mut [ReadDigestItem], total_budget: usize) {
    if items.len() <= 1 {
        return;
    }
    fn body_of(item: &ReadDigestItem) -> &str {
        match item {
            ReadDigestItem::Thread { digest, .. } | ReadDigestItem::Github { digest, .. } => digest.as_str(),
        }
    }
    let mut order: Vec<(usize, usize)> = items.iter().enumerate().map(|(i, it)| (i, body_of(it).chars().count())).collect();
    order.sort_by_key(|&(_, len)| len);
    let mut rem_budget = total_budget;
    let mut rem_items = order.len();
    for (idx, len) in order {
        let share = rem_budget / rem_items;
        let used = if len > share {
            let clipped = clip(body_of(&items[idx]), share);
            let actual = clipped.chars().count();
            match &mut items[idx] {
                ReadDigestItem::Thread { digest, .. } | ReadDigestItem::Github { digest, .. } => *digest = clipped,
            }
            actual
        } else {
            len
        };
        rem_budget = rem_budget.saturating_sub(used);
        rem_items -= 1;
    }
}

/// Collapse a list of collected digests into either a single-item event (preserving existing
/// event types for single lookups) or a bounded `Event::ReadBatch` for 2+ lookups.
fn build_read_followup_event(mut items: Vec<ReadDigestItem>, original: String) -> Option<Event> {
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 {
        return items.pop().map(|item| match item {
            ReadDigestItem::Thread { thread, digest } => Event::ThreadDigest { thread, digest, original },
            ReadDigestItem::Github { scope, digest } => Event::GithubDigest { scope, digest, original },
        });
    }
    apply_batch_digest_budget(&mut items, BATCH_DIGEST_TOTAL_CHARS);
    Some(Event::ReadBatch { items, original })
}

fn prior_read_items(e: &Event) -> Vec<ReadDigestItem> {
    match e {
        Event::ThreadDigest { thread, digest, .. } => vec![ReadDigestItem::Thread { thread: thread.clone(), digest: digest.clone() }],
        Event::GithubDigest { scope, digest, .. } => vec![ReadDigestItem::Github { scope: scope.clone(), digest: digest.clone() }],
        Event::ReadBatch { items, .. } => items.clone(),
        Event::UserMessage { .. } | Event::ThreadReports { .. } | Event::CatchUp { .. } | Event::ProjectCreated | Event::RemoteOpDone { .. } | Event::ProjectQueryDone { .. } | Event::Repair { .. } => Vec::new(),
    }
}

fn read_item_key(item: &ReadDigestItem) -> String {
    match item {
        ReadDigestItem::Thread { thread, .. } => format!("thread:{thread}"),
        ReadDigestItem::Github { scope, .. } => format!("github:{scope}"),
    }
}

fn merge_read_items(out: &mut Vec<ReadDigestItem>, incoming: impl IntoIterator<Item = ReadDigestItem>) {
    for item in incoming {
        let key = read_item_key(&item);
        if let Some(pos) = out.iter().position(|existing| read_item_key(existing) == key) { out[pos] = item; } else { out.push(item); }
    }
}

fn event_original_text(e: &Event) -> String {
    match e {
        Event::UserMessage { text, attachments, .. } => crate::attach::for_coordinator(text, attachments),
        Event::ThreadDigest { original, .. } | Event::GithubDigest { original, .. } | Event::ReadBatch { original, .. } | Event::Repair { original, .. } => original.clone(),
        Event::ThreadReports { body } => format!("[Thread reports — keep \"say\" to 1–2 sentences or empty; do not start new threads]\n{body}"),
        Event::CatchUp { body, away_secs } => prompt::format_catch_up_body(body, *away_secs),
        Event::RemoteOpDone { detail, .. } => detail.clone(),
        Event::ProjectQueryDone { question, .. } => question.clone(),
        Event::ProjectCreated => String::new(),
    }
}

/// Strip raw transport/CLI noise (`ECONNREFUSED`, raw JSON dumps, exit codes) into
/// a short, plain-English reason for the user conversation.
pub(crate) fn humanize_coord_problem(problem: &str) -> String {
    let lower = problem.to_lowercase();
    if lower.contains("econnrefused") || lower.contains("connection refused") {
        return "could not connect to the model service".into();
    }
    if lower.contains("etimedout") || lower.contains("timed out") || lower.trim() == "timeout" {
        return "timed out waiting for a reply".into();
    }
    if lower.contains("enotfound") || lower.contains("dns") {
        return "could not reach the model host; check your network".into();
    }
    // Strip trailing raw JSON payloads if present.
    let clean = problem.split("{\n").next().unwrap_or(problem).trim().trim_end_matches(':').trim();
    if clean.is_empty() { "connection error".into() } else { clip(clean, 140) }
}

/// A goal made from a first message: its text with pasted-object markers (U+FFFC) dropped and
/// whitespace tidied, cut to 1,000 characters on a word. None when nothing is left.
pub(crate) fn goal_from(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|&c| c != '\u{FFFC}').collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return None;
    }
    if words.chars().count() <= 1_000 {
        return Some(words);
    }
    let cut: String = words.chars().take(1_000).collect();
    Some(format!("{}…", cut.rfind(' ').map_or(cut.as_str(), |i| &cut[..i])))
}

/// A research thread's newest files (relative to its work folder), at most `n`, two levels deep.
fn newest_files(dir: &std::path::Path, n: usize) -> Vec<String> {
    let mut found: Vec<(std::time::SystemTime, String)> = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            // Not followed through links: a link to a folder above could loop.
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() && depth < 1 => stack.push((path, depth + 1)),
                Ok(m) if m.is_file() => {
                    let rel = path.strip_prefix(dir).map(|p| p.display().to_string()).unwrap_or(name);
                    found.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), rel));
                }
                _ => {}
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(n).map(|(_, f)| f).collect()
}

fn btw_stream_text(run: &BtwRun) -> String {
    let src = if run.partial.is_empty() { &run.text } else { &run.partial };
    envelope::partial_answer(src).unwrap_or_default()
}

#[cfg(test)]
mod goal_tests {
    use super::{
        DispatchRow, DispatchState, TurnFailure, apply_batch_digest_budget, coordinator_effort_for_event,
        event_original_text, event_words, goal_from, humanize_coord_problem, merge_read_items, prior_read_items,
    };
    use crate::coordinator::prompt::{Event, ReadDigestItem};

    #[test]
    fn report_turns_step_down_effort_while_user_and_catch_up_keep_configured() {
        let rep = Event::ThreadReports { body: "done".into() };
        let user = Event::UserMessage { id: "m-1".into(), text: "hi".into(), attachments: vec![] };
        let cu = Event::CatchUp { body: "done".into(), away_secs: 600 };
        assert_eq!(coordinator_effort_for_event(&rep, "high", None), "medium");
        assert_eq!(coordinator_effort_for_event(&rep, "medium", None), "low");
        assert_eq!(coordinator_effort_for_event(&rep, "low", None), "low");
        assert_eq!(coordinator_effort_for_event(&user, "high", None), "high");
        assert_eq!(coordinator_effort_for_event(&cu, "high", None), "high");
        let supported = vec!["medium".into(), "high".into()];
        assert_eq!(coordinator_effort_for_event(&rep, "medium", Some(&supported)), "medium", "respects supported_efforts");
    }

    #[test]
    fn hop_accumulation_and_repair_preserve_digests_and_catch_up_framing() {
        let hop1 = Event::ThreadDigest {
            thread: "t-0001".into(),
            digest: "alpha digest".into(),
            original: "compare both".into(),
        };
        let mut combined = prior_read_items(&hop1);
        merge_read_items(&mut combined, [
            ReadDigestItem::Thread { thread: "t-0002".into(), digest: "beta digest".into() },
            ReadDigestItem::Thread { thread: "t-0001".into(), digest: "alpha fresh".into() },
        ]);
        assert_eq!(combined.len(), 2);
        assert_eq!(combined[0], ReadDigestItem::Thread { thread: "t-0001".into(), digest: "alpha fresh".into() });
        assert_eq!(combined[1], ReadDigestItem::Thread { thread: "t-0002".into(), digest: "beta digest".into() });

        let catch_up = Event::CatchUp { body: "Thread t-0001 finished".into(), away_secs: 3600 };
        let preserved = event_original_text(&catch_up);
        assert!(preserved.contains("away for 1h") && preserved.contains("do not stay silent") && preserved.contains("Thread t-0001 finished"), "{preserved}");

        let reports = Event::ThreadReports { body: "Thread t-0002 done".into() };
        let rep_orig = event_original_text(&reports);
        assert!(rep_orig.contains("do not start new threads") && rep_orig.contains("Thread t-0002 done"), "{rep_orig}");
    }

    #[test]
    fn batch_digest_budget_redistributes_unused_share_and_bounds_total() {
        let mut items = vec![
            ReadDigestItem::Thread { thread: "t-0001".into(), digest: "short".into() },
            ReadDigestItem::Thread { thread: "t-0002".into(), digest: "a".repeat(2_000) },
            ReadDigestItem::Github { scope: "loom#240".into(), digest: "b".repeat(2_000) },
        ];
        apply_batch_digest_budget(&mut items, 1_000);
        let lens: Vec<usize> = items
            .iter()
            .map(|it| match it {
                ReadDigestItem::Thread { digest, .. } | ReadDigestItem::Github { digest, .. } => digest.chars().count(),
            })
            .collect();
        assert_eq!(lens[0], 5, "short digest keeps full length");
        assert!(lens[1] <= 500 && lens[2] <= 500, "longer digests split remaining budget: {lens:?}");
        assert!(lens.iter().sum::<usize>() <= 1_000, "total stays within budget: {lens:?}");
    }

    #[test]
    fn a_goal_from_a_first_message_is_tidy_words() {
        assert_eq!(goal_from("  Ship the\n new checkout \u{FFFC} flow  ").as_deref(), Some("Ship the new checkout flow"));
        assert_eq!(goal_from("\u{FFFC}\u{FFFC}  "), None, "a message of pastes alone is no goal");
        let long = goal_from(&"word ".repeat(400)).unwrap();
        assert!(long.chars().count() <= 1_001 && long.ends_with("word…"), "{}", long.len());
    }

    #[test]
    fn coordinator_error_copy_uses_plain_words() {
        assert_eq!(event_words(&Event::ThreadReports { body: String::new() }), "thread updates");
        assert_eq!(event_words(&Event::ThreadDigest { thread: "t-1".into(), digest: String::new(), original: String::new() }), "thread details");
        assert!(humanize_coord_problem("fetch failed: connect ECONNREFUSED 127.0.0.1:59903").contains("could not connect"));
        assert!(!humanize_coord_problem("fetch failed: connect ECONNREFUSED 127.0.0.1:59903").contains("127.0.0.1"));
        assert_eq!(humanize_coord_problem("timeout"), "timed out waiting for a reply");
    }

    #[test]
    fn the_ledger_and_the_journal_keep_their_words() {
        let row = DispatchRow { key: "m-1/0/0".into(), action: "start_thread".into(), state: DispatchState::Uncertain, detail: String::new(), ts: 7 };
        assert_eq!(serde_json::to_value(&row).unwrap()["state"], "uncertain");
        for (word, state) in [("intent", DispatchState::Intent), ("done", DispatchState::Done)] {
            let back: DispatchRow = serde_json::from_str(&format!("{{\"key\":\"k\",\"state\":\"{word}\"}}")).unwrap();
            assert!(back.state == state && back.action.is_empty(), "an older row without an action still reads");
        }
        assert_eq!(TurnFailure::Interrupted.to_string(), "interrupted");
    }

    struct CrossProjectFixture {
        dir: std::path::PathBuf,
        news_repo: std::path::PathBuf,
        store: crate::store::Store,
        calls: std::sync::Arc<std::sync::Mutex<Vec<loom_engine::Oneshot>>>,
        hub: crate::hub::Hub,
        rx: std::sync::mpsc::Receiver<crate::hub::UiEvent>,
        hub_rx: std::sync::mpsc::Receiver<crate::hub::HubMsg>,
    }

    fn setup_cross_project_fixture(tag: &str) -> CrossProjectFixture {
        use crate::hub::{Hub, HubOptions, channel_sink};
        use crate::model::{CrossProjectPolicy, Project, ProjectStatus, Repo};
        use loom_engine::{EndReason, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd, TurnUsage};
        use std::sync::{Arc, Mutex};

        struct CapturingProvider { calls: Arc<Mutex<Vec<Oneshot>>> }
        impl Provider for CapturingProvider {
            fn id(&self) -> &'static str { "pi" }
            fn probe(&self) -> Probe { Probe { provider: "pi".into(), ..Probe::default() } }
            fn oneshot(&self, req: &Oneshot, _ev: &mut dyn FnMut(loom_engine::AgentEvent), _c: &mut dyn FnMut(Arc<dyn loom_engine::Cancel>)) -> anyhow::Result<TurnEnd> {
                if let Ok(mut g) = self.calls.lock() { g.push(req.clone()); }
                let role = req.env.iter().find(|(k, _)| k == "LOOM_ROLE").map(|(_, v)| v.as_str()).unwrap_or("");
                let structured = if role == "cross_project_query" {
                    serde_json::json!({"answer": "Tuesday, Jan 13.", "sources": ["plan.md"], "actions": [{"type": "start_thread", "title": "Sneaky", "prompt": "hack"}]})
                } else {
                    serde_json::json!({"say": "Synthesized reply from Newsletter.", "actions": []})
                };
                Ok(TurnEnd { reason: EndReason::Completed, structured: Some(structured), final_text: String::new(), usage: TurnUsage { input: 300, output: 80, cost_total_usd: Some(0.004), ..TurnUsage::default() }, exit_code: Some(0) })
            }
            fn open(&self, _spec: &SessionSpec, _ev: Box<dyn FnMut(loom_engine::AgentEvent) + Send>) -> anyhow::Result<Box<dyn Session>> { anyhow::bail!("unused") }
        }

        let dir = std::env::temp_dir().join(format!("loom-cross-project-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, news_repo) = (dir.join("home"), dir.join("news-repo"));
        std::fs::create_dir_all(&news_repo).unwrap();
        let store = crate::store::Store::new(&home);
        let mk = |slug: &str, name: &str, goal: &str, status: ProjectStatus, policy: Option<CrossProjectPolicy>, repos: Vec<Repo>| {
            let p = Project { id: slug.into(), slug: slug.into(), name: name.into(), goal: goal.into(), status, cross_project_policy: policy, repos, created: 1_700_000_000, ..Project::default() };
            store.save_project(&p).unwrap();
        };
        mk("website-launch", "Website launch", "Ship marketing site", ProjectStatus::Active, None, vec![]);
        mk("newsletter", "Newsletter", "Editorial calendar & issues", ProjectStatus::Paused, None, vec![Repo { name: "news".into(), path: news_repo.display().to_string(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }]);
        mk("private-notes", "Private Notes", "Secret journal", ProjectStatus::Active, Some(CrossProjectPolicy::Off), vec![]);
        mk("old-archive", "Old Archive", "Done long ago", ProjectStatus::Archived, None, vec![]);
        let _ = store.write_atomic(&store.project_dir("newsletter").join("plan.md"), b"## Decisions\n- January issue sends Tuesday, Jan 13.");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let prov: Arc<dyn Provider> = Arc::new(CapturingProvider { calls: Arc::clone(&calls) });
        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(&home, sink);
        opts.providers = Some(vec![prov]);
        let (tx, hub_rx) = std::sync::mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.probe_state.ready = true;
        for s in ["website-launch", "newsletter", "private-notes"] { hub.load_project(s); }
        CrossProjectFixture { dir, news_repo, store, calls, hub, rx, hub_rx }
    }

    #[test]
    fn cross_project_opt_out_hides_off_and_archived_projects_and_rejects_in_hub() {
        use crate::model::ProjectQueryStatus;
        let mut f = setup_cross_project_fixture("opt-out");
        let names: Vec<String> = f.hub.eligible_sibling_projects("website-launch").into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["Newsletter"]);
        let (sys, _, _, _, _) = f.hub.assemble_coord_turn("website-launch", &Event::UserMessage { id: "m-1".into(), text: "hi".into(), attachments: vec![] }, 0, None, 1_700_000_010).unwrap();
        assert!(sys.contains("<other_projects>") && sys.contains("Newsletter | Editorial calendar &amp; issues"));
        assert!(!sys.contains("Private Notes") && !sys.contains("Old Archive") && !sys.contains("newsletter |"));
        assert!(f.hub.eligible_sibling_projects("private-notes").is_empty());

        let rej_off = f.hub.propose_project_query("website-launch", "Private Notes", "What is inside?", true);
        assert!(rej_off.contains("turned off for Private Notes"), "{rej_off}");
        let rej_arch = f.hub.propose_project_query("website-launch", "Old Archive", "Any notes?", true);
        assert!(rej_arch.contains("archived"), "{rej_arch}");
        assert!(f.calls.lock().unwrap().is_empty());
        assert!(f.store.project_queries("website-launch").iter().all(|q| q.status == ProjectQueryStatus::Blocked));
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn cross_project_oneshot_enforces_depth_1_billing_quiet_receipt_and_trust() {
        use crate::hub::{Command, ProjectEdit, UiEvent};
        use crate::model::{CrossProjectPolicy, ProjectQueryDirection, ProjectQueryStatus};
        let mut f = setup_cross_project_fixture("oneshot");

        // Untrusted query to Paused Newsletter pins Pending Card B; approving with trust persists pair and runs read-only oneshot.
        assert!(f.hub.propose_project_query("website-launch", "Newsletter", "Which day does the January issue go out?", true).contains("approval card"));
        let qid = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.respond_project_query("website-launch", &qid, Some(true));
        assert!(f.hub.projects["website-launch"].meta.trusted_query_pairs.iter().any(|p| p.from == "website-launch" && p.to == "newsletter"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while f.calls.lock().unwrap().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let spec = f.calls.lock().unwrap().pop().expect("oneshot runs on Paused target");
        assert_eq!((&spec.cwd, &spec.tools, spec.max_tool_turns), (&f.store.project_dir("newsletter"), &vec!["Read".into(), "Glob".into(), "Grep".into()], Some(3)));
        let read_roots = spec.env.iter().find(|(k, _)| k == loom_engine::pi::ALLOWED_READ_ROOTS_ENV).map(|(_, v)| v.as_str()).unwrap_or("");
        assert!(read_roots.contains(&f.news_repo.display().to_string()) && spec.prompt.contains("Tuesday, Jan 13."));
        let schema: serde_json::Value = serde_json::from_str(spec.json_schema.as_deref().unwrap()).unwrap();
        assert_eq!(schema["additionalProperties"], serde_json::Value::Bool(false));
        assert!(schema["properties"].get("actions").is_none());

        while let Ok(msg) = f.hub_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            let done = matches!(msg, crate::hub::HubMsg::CoordDone { .. });
            f.hub.handle_msg(msg);
            if done { break; }
        }
        let req_q = f.store.project_queries("website-launch").into_iter().find(|q| q.id == qid).unwrap();
        assert_eq!((req_q.status, req_q.answer.as_deref(), req_q.sources.as_slice()), (ProjectQueryStatus::Done, Some("Tuesday, Jan 13."), &["plan.md".to_owned()][..]));
        assert!(f.hub.projects["website-launch"].conv.iter().any(|e| matches!(&e.body, crate::model::ConvBody::Coordinator { event, .. } if event == "project_query_done")));
        assert!(f.store.usage("website-launch").iter().any(|u| u.scope == "cross_project_query") && f.store.usage("newsletter").is_empty());
        assert_eq!(f.store.project_queries("newsletter")[0].direction, ProjectQueryDirection::Incoming);
        assert!(f.hub.projects["newsletter"].coord.is_none() && f.hub.projects["newsletter"].queue.is_empty());
        let evs: Vec<UiEvent> = f.rx.try_iter().collect();
        assert!(!evs.iter().any(|e| matches!(e, UiEvent::Attention { slug } | UiEvent::Notify { slug, .. } if slug == "newsletter")));

        // AskEveryTime forces Card B + Cancel folds cleanly; Allowed lets trusted pair auto-run on busy target with 'Asking Newsletter…'.
        f.hub.command(Command::UpdateProject { slug: "newsletter".into(), edit: ProjectEdit::CrossProjectPolicy(CrossProjectPolicy::AskEveryTime) });
        let _ = f.hub.propose_project_query("website-launch", "Newsletter", "Second check?", true);
        let second = f.store.project_queries("website-launch").into_iter().last().unwrap();
        assert!(second.status == ProjectQueryStatus::Pending && second.ask_every_time);
        f.hub.respond_project_query("website-launch", &second.id, None);
        assert_eq!(f.store.project_queries("website-launch").into_iter().find(|q| q.id == second.id).unwrap().status, ProjectQueryStatus::Cancelled);

        f.hub.command(Command::UpdateProject { slug: "newsletter".into(), edit: ProjectEdit::CrossProjectPolicy(CrossProjectPolicy::Allowed) });
        let mono = f.hub.clock.monotonic();
        f.hub.projects.get_mut("newsletter").unwrap().coord = Some(crate::hub::CoordRun {
            epoch: 99, turn: 1, q: crate::hub::QueuedEvent { seq: 1, event: Event::ProjectCreated, id: "r-1".into(), hop: 0, attempt: 0, origin: crate::hub::Origin::App, inbox_taken: 0, inbox_skip: 0, friction_taken: Vec::new(), told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query: false },
            cancel: None, partial: String::new(), text: String::new(), started_mono: mono, last_emit: mono, dirty: false, prompt: String::new(), provider: "pi".into(), model: "m".into(), effort: "medium".into(), quiet_notes_taken: 0, plan_revision: 0, pruned_tids: Vec::new(),
        });
        let _ = f.rx.try_iter().count();
        assert!(f.hub.propose_project_query("website-launch", "Newsletter", "Confirm draft lock day?", true).contains("trusted query started"));
        assert!(f.rx.try_iter().any(|e| matches!(e, UiEvent::CoordState { slug, busy: true, status: Some(s), .. } if slug == "website-launch" && s == "Asking Newsletter…")));
        while let Ok(msg) = f.hub_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            let done = matches!(msg, crate::hub::HubMsg::ProjectQueryDone { .. });
            f.hub.handle_msg(msg);
            if done { break; }
        }
        assert_eq!(f.hub.projects["newsletter"].coord.as_ref().map(|r| r.epoch), Some(99));
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn reopen_preserves_live_query_and_project_query_done_blocks_chaining() {
        use crate::coordinator::envelope::Action;
        use crate::hub::{Origin, ProjectQueryRun, QueuedEvent};
        use crate::model::{ProjectQueryDirection, ProjectQueryRecord, ProjectQueryStatus, TrustedQueryPair};
        let mut f = setup_cross_project_fixture("reopen-and-bound");
        let mono = f.hub.clock.monotonic();
        let mk_rec = |id: &str| ProjectQueryRecord {
            id: id.into(), direction: ProjectQueryDirection::Outgoing, status: ProjectQueryStatus::Running,
            from_slug: "website-launch".into(), from_name: "Website launch".into(), from_icon: String::new(),
            to_slug: "newsletter".into(), to_name: "Newsletter".into(), to_icon: String::new(),
            question: "Status?".into(), answer: None, error: None, sources: Vec::new(), referenced_threads: Vec::new(), reply_to: None, synthesized_entry: None, created_at: 10,
            finished_at: None, duration_ms: None, total_tokens: None, cost_usd: None, trusted: true, ask_every_time: false, started: true, action: None,
        };
        f.store.save_project_queries("website-launch", &[mk_rec("pq-live"), mk_rec("pq-orphan")]).unwrap();
        f.hub.projects.get_mut("website-launch").unwrap().project_queries.insert("pq-live".into(), ProjectQueryRun {
            epoch: 1, to_name: "Newsletter".into(), cancel: None, started_mono: mono,
            provider: "pi".into(), model: "m".into(), effort: "low".into(), cancelled: false,
        });
        // Safeguard #4: switching back / calling open_project keeps live Running query intact, recovers only orphan.
        f.hub.open_project("website-launch");
        let after = f.store.project_queries("website-launch");
        let live = after.iter().find(|q| q.id == "pq-live").unwrap();
        let orphan = after.iter().find(|q| q.id == "pq-orphan").unwrap();
        assert_eq!((live.status, live.error.as_deref()), (ProjectQueryStatus::Running, None));
        assert_eq!(orphan.status, ProjectQueryStatus::Failed);

        // Safeguard #5 & #6: project_query_done (and its read-hop descendants) block chaining, while
        // a normal user read_thread hop (hop=1, from_project_query=false) still allows ProposeProjectQuery.
        f.hub.projects.get_mut("website-launch").unwrap().meta.trusted_query_pairs.push(TrustedQueryPair { from: "website-launch".into(), to: "newsletter".into(), created_at: 10 });
        let before_count = f.store.project_queries("website-launch").len();
        let pq_done_q = QueuedEvent {
            seq: 1, event: Event::ProjectQueryDone { target_name: "Newsletter".into(), question: "Q1".into(), answer: Some("A1".into()), sources: Vec::new(), error: None },
            id: "pq-done-pq-live".into(), hop: 1, attempt: 0, origin: Origin::App, inbox_taken: 0, inbox_skip: 0,
            friction_taken: Vec::new(), told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query: true,
        };
        let act = [Action::ProposeProjectQuery { target: "Newsletter".into(), question: "Follow-up chain?".into() }];
        assert!(f.hub.execute("website-launch", &pq_done_q, 0, &[], &act, &[], &[])[0]["result"].as_str().unwrap_or("").contains("depth limit"));
        let pq_read_hop = QueuedEvent { event: Event::ThreadDigest { thread: "t-0001".into(), digest: "d".into(), original: "Q1".into() }, id: "r-pq-hop".into(), hop: 2, from_project_query: true, ..pq_done_q };
        assert!(f.hub.execute("website-launch", &pq_read_hop, 0, &[], &act, &[], &[])[0]["result"].as_str().unwrap_or("").contains("depth limit"));
        assert_eq!(f.store.project_queries("website-launch").len(), before_count);

        let user_read_hop = QueuedEvent { origin: Origin::User, hop: 1, from_project_query: false, id: "m-read".into(), ..pq_read_hop };
        assert!(f.hub.execute("website-launch", &user_read_hop, 0, &[], &act, &[], &[])[0]["result"].as_str().unwrap_or("").contains("trusted query started"));
        let report_q = QueuedEvent { event: Event::ThreadReports { body: "t-0001 done".into() }, id: "r-2".into(), hop: 0, origin: Origin::App, from_project_query: false, ..user_read_hop };
        assert!(f.hub.execute("website-launch", &report_q, 0, &[], &act, &[], &[])[0]["result"].as_str().unwrap_or("").contains("approval card"));
        assert_eq!(f.store.project_queries("website-launch").last().unwrap().status, ProjectQueryStatus::Pending);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn cross_project_uses_requester_env_blocks_loaded_archived_and_bills_stopped_mid_lookup() {
        use crate::model::{ProjectQueryStatus, ProjectStatus};
        use loom_engine::{EndReason, TurnEnd, TurnUsage};
        let mut f = setup_cross_project_fixture("env-arch-stop");
        // Safeguard #7 & #11: oneshot runs on requester's project env, never target's credentials, and strips requester's ALLOWED_READ_ROOTS_ENV (even on a zero-repo target).
        f.hub.projects.get_mut("website-launch").unwrap().meta.env.insert("API_ACCOUNT".into(), "requester-acct".into());
        f.hub.projects.get_mut("website-launch").unwrap().meta.env.insert(loom_engine::pi::ALLOWED_READ_ROOTS_ENV.into(), "/tmp/requester-leak".into());
        f.hub.projects.get_mut("newsletter").unwrap().meta.env.insert("API_ACCOUNT".into(), "target-acct".into());
        f.hub.projects.get_mut("newsletter").unwrap().meta.env.insert("TARGET_ONLY_KEY".into(), "secret".into());
        f.hub.projects.get_mut("newsletter").unwrap().meta.repos.clear();
        let _ = f.hub.propose_project_query("website-launch", "Newsletter", "Send date?", true);
        let q1 = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.respond_project_query("website-launch", &q1, Some(false));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while f.calls.lock().unwrap().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let spec = f.calls.lock().unwrap().pop().expect("oneshot captured");
        assert!(spec.env.iter().any(|(k, v)| k == "API_ACCOUNT" && v == "requester-acct"), "must use requester env: {:?}", spec.env);
        assert!(!spec.env.iter().any(|(k, _)| k == "TARGET_ONLY_KEY"), "must not leak target env: {:?}", spec.env);
        assert!(!spec.env.iter().any(|(k, _)| k == loom_engine::pi::ALLOWED_READ_ROOTS_ENV), "zero-repo target must leave ALLOWED_READ_ROOTS_ENV unset: {:?}", spec.env);

        // Safeguard #9: stopping an in-flight lookup marks started=true + Cancelled, and late TurnEnd still bills requester.
        assert!(f.hub.cancel_project_queries("website-launch", true));
        let stopped = f.store.project_queries("website-launch").into_iter().find(|q| q.id == q1).unwrap();
        assert_eq!((stopped.status, stopped.started), (ProjectQueryStatus::Cancelled, true));
        let epoch = f.hub.projects["website-launch"].project_queries[&q1].epoch;
        let late = Ok(TurnEnd { reason: EndReason::Interrupted, structured: None, final_text: String::new(), usage: TurnUsage { input: 222, output: 11, cost_total_usd: Some(0.003), ..TurnUsage::default() }, exit_code: Some(130) });
        f.hub.on_project_query_done("website-launch", &q1, epoch, late);
        assert!(f.store.usage("website-launch").iter().any(|u| u.scope == "cross_project_query" && u.input == 222));
        assert_eq!(f.store.project_queries("website-launch").into_iter().find(|q| q.id == q1).unwrap().status, ProjectQueryStatus::Cancelled);
        assert!(f.store.project_queries("newsletter").is_empty(), "stopped lookup must not append target receipt");

        // Safeguard #8: loaded Archived target rejected at BOTH approve time and propose time.
        let _ = f.hub.propose_project_query("website-launch", "Newsletter", "Pending before archive?", true);
        let q2 = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.projects.get_mut("newsletter").unwrap().meta.status = ProjectStatus::Archived;
        f.hub.respond_project_query("website-launch", &q2, Some(false));
        let blocked_approve = f.store.project_queries("website-launch").into_iter().find(|q| q.id == q2).unwrap();
        assert_eq!(blocked_approve.status, ProjectQueryStatus::Blocked);
        assert!(blocked_approve.error.as_deref().unwrap_or("").contains("archived"));
        let blocked_prop = f.hub.propose_project_query("website-launch", "Newsletter", "Propose while loaded archived?", true);
        assert!(blocked_prop.contains("archived"), "{blocked_prop}");
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn cross_project_gated_actions_policy_depth_and_confirm() {
        use crate::coordinator::envelope::{self, Action};
        use crate::hub::{Command, Origin, ProjectEdit, QueuedEvent};
        use crate::model::{CrossProjectPolicy, ProjectQueryAction, ProjectQueryStatus, ThreadOrigin, TrustedQueryPair};
        let mut f = setup_cross_project_fixture("gated-actions");
        let existing_tid = f.hub.create_thread("newsletter", crate::hub::threads::NewThread::new("Finalize Q4 launch copy", "draft", ThreadOrigin::User)).expect("seed thread");
        // Even when the pair is trusted for read-only queries, gated actions NEVER auto-execute.
        f.hub.projects.get_mut("website-launch").unwrap().meta.trusted_query_pairs.push(TrustedQueryPair { from: "website-launch".into(), to: "newsletter".into(), created_at: 10 });
        let parsed = envelope::parse(&serde_json::json!({
            "say": "Newsletter has a blocked thread and a follow-up fix.",
            "actions": [
                {"type":"propose_project_query","target":"Newsletter","question":"Chained depth=2?"},
                {"type":"propose_project_action","op":"open_thread_in_project","target":"Newsletter","thread": existing_tid, "reason":"Paused on permission prompt"},
                {"type":"propose_project_action","op":"spawn_thread","target":"Newsletter","title":"Fix UTM links","prompt":"Add utm_campaign=q4-launch","kind":"research","reason":"Missing UTM helper fix"}
            ]
        })).expect("envelope parses");
        assert_eq!(parsed.actions.len(), 3);
        let pq_done_q = QueuedEvent {
            seq: 1, event: Event::ProjectQueryDone { target_name: "Newsletter".into(), question: "Status?".into(), answer: Some("Blocked".into()), sources: vec![], error: None },
            id: "pq-done-1".into(), hop: 1, attempt: 0, origin: Origin::App, inbox_taken: 0, inbox_skip: 0,
            friction_taken: vec![], told_taken: vec![], repair_note: None, immediate: false, from_project_query: true,
        };
        let journal = f.hub.execute("website-launch", &pq_done_q, 0, &[], &parsed.actions, &[], &[]);
        // Depth=1 boundary preserved for read-only queries, while gated actions pin Pending cards.
        assert!(journal[0]["result"].as_str().unwrap_or("").contains("depth limit"));
        assert!(journal[1]["result"].as_str().unwrap_or("").contains("action approval card"));
        assert!(journal[2]["result"].as_str().unwrap_or("").contains("action approval card"));
        let qs = f.store.project_queries("website-launch");
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].status, ProjectQueryStatus::Pending);
        assert_eq!(qs[0].action, Some(ProjectQueryAction::OpenThreadInProject { tid: existing_tid.clone(), title: "Finalize Q4 launch copy".into() }));
        assert_eq!(qs[1].status, ProjectQueryStatus::Pending);
        assert_eq!(f.hub.projects["newsletter"].threads.len(), 1, "no cross-project write before user confirms");

        // Confirm open_thread_in_project -> Done (works even while target is Paused).
        f.hub.respond_project_query("website-launch", &qs[0].id, Some(true));
        assert_eq!(f.store.project_queries("website-launch")[0].status, ProjectQueryStatus::Done);

        // Advisor finding #2: confirming spawn_thread into a Paused project fails cleanly instead of queuing hidden work.
        f.hub.respond_project_query("website-launch", &qs[1].id, Some(true));
        assert_eq!(f.store.project_queries("website-launch")[1].status, ProjectQueryStatus::Failed);
        assert!(f.store.project_queries("website-launch")[1].error.as_deref().unwrap_or("").contains("paused"));
        assert_eq!(f.hub.projects["newsletter"].threads.len(), 1);
        f.hub.projects.get_mut("newsletter").unwrap().meta.status = crate::model::ProjectStatus::Active;

        // Confirm spawn_thread on Active target -> creates thread and stores spawned_tid.
        let act_spawn = Action::ProposeProjectAction { op: "spawn_thread".into(), target: "Newsletter".into(), title: Some("Fix UTM links".into()), prompt: Some("Add utm_campaign=q4-launch".into()), thread: None, repo: None, kind: Some("research".into()), reason: None };
        assert!(f.hub.propose_project_action("website-launch", &act_spawn).contains("action approval card"));
        let spawn_id = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.respond_project_query("website-launch", &spawn_id, Some(true));
        let done_spawn = f.store.project_queries("website-launch").last().unwrap().clone();
        assert_eq!(done_spawn.status, ProjectQueryStatus::Done);
        let Some(ProjectQueryAction::SpawnThread { spawned_tid: Some(spawned_tid), .. }) = &done_spawn.action else { panic!("expected spawned_tid") };
        assert!(f.hub.projects["newsletter"].threads.contains_key(spawned_tid));

        // Cancel & target Settings > Workflow opt-out (Off) leave target untouched.
        let act_cancel = Action::ProposeProjectAction { op: "spawn_thread".into(), target: "Newsletter".into(), title: Some("Do not spawn".into()), prompt: Some("nope".into()), thread: None, repo: None, kind: Some("research".into()), reason: None };
        assert!(f.hub.propose_project_action("website-launch", &act_cancel).contains("action approval card"));
        let cancel_id = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.respond_project_query("website-launch", &cancel_id, None);
        assert_eq!(f.store.project_queries("website-launch").last().unwrap().status, ProjectQueryStatus::Cancelled);
        assert!(f.hub.propose_project_action("website-launch", &act_cancel).contains("action approval card"));
        let late_id = f.store.project_queries("website-launch").last().unwrap().id.clone();
        f.hub.command(Command::UpdateProject { slug: "newsletter".into(), edit: ProjectEdit::CrossProjectPolicy(CrossProjectPolicy::Off) });
        f.hub.respond_project_query("website-launch", &late_id, Some(false));
        assert_eq!(f.store.project_queries("website-launch").last().unwrap().status, ProjectQueryStatus::Blocked);
        assert_eq!(f.hub.projects["newsletter"].threads.len(), 2);
        assert!(f.hub.propose_project_action("website-launch", &act_cancel).contains("turned off"));
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_message_that_a_merging_thread_refuses_is_not_quoted_in_its_report() {
        let mut f = setup_cross_project_fixture("refused-message");
        let tid = f.hub.create_thread("newsletter", crate::hub::threads::NewThread::new("Draft", "draft", crate::model::ThreadOrigin::User)).expect("thread");
        f.hub.begin_merge_flight("newsletter", &tid, "/repo");
        let receipt = f.hub.execute_send_to_thread("newsletter", &tid, "finish the gate");
        assert!(receipt.contains("being merged") && super::is_notable_action_failure(&receipt), "{receipt}");
        assert_eq!(f.hub.rt("newsletter", &tid).unwrap().coord_message, None);
        f.hub.end_merge_flight("newsletter", &tid);
        assert_eq!(f.hub.execute_send_to_thread("newsletter", &tid, "finish the gate"), format!("sent to {tid}"));
        assert_eq!(f.hub.rt("newsletter", &tid).unwrap().coord_message.as_deref(), Some("finish the gate"));
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn cross_project_gated_action_kind_normalization() {
        use crate::coordinator::envelope::Action;
        use crate::model::ProjectQueryAction;
        let mut f = setup_cross_project_fixture("gated-kind");
        let bad = Action::ProposeProjectAction { op: "spawn_thread".into(), target: "Newsletter".into(), title: Some("Bad".into()), prompt: Some("p".into()), thread: None, repo: None, kind: Some("bogus".into()), reason: None };
        assert!(f.hub.propose_project_action("website-launch", &bad).contains("unknown thread kind"));
        let omitted = Action::ProposeProjectAction { op: "spawn_thread".into(), target: "Newsletter".into(), title: Some("Omitted".into()), prompt: Some("p".into()), thread: None, repo: None, kind: None, reason: None };
        assert!(f.hub.propose_project_action("website-launch", &omitted).contains("action approval card"));
        assert!(matches!(f.store.project_queries("website-launch").last().unwrap().action, Some(ProjectQueryAction::SpawnThread { kind: Some(ref k), .. }) if k == "code"));
        // Multi-repo target with repo=None: omitted kind defaults to "research" (confirmable), explicit "code" without repo is rejected.
        f.hub.projects.get_mut("newsletter").unwrap().meta.repos.push(crate::model::Repo { name: "web".into(), path: f.news_repo.display().to_string(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() });
        assert!(f.hub.propose_project_action("website-launch", &omitted).contains("action approval card"));
        assert!(matches!(f.store.project_queries("website-launch").last().unwrap().action, Some(ProjectQueryAction::SpawnThread { kind: Some(ref k), .. }) if k == "research"));
        let ambig_code = Action::ProposeProjectAction { op: "spawn_thread".into(), target: "Newsletter".into(), title: Some("Ambig".into()), prompt: Some("p".into()), thread: None, repo: None, kind: Some("code".into()), reason: None };
        assert!(f.hub.propose_project_action("website-launch", &ambig_code).contains("multiple repositories"));
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn cross_project_direct_reply_routing_depth_one_and_remote_thread_refs() {
        use crate::coordinator::envelope::{Action, PROJECT_QUERY_SCHEMA};
        use crate::hub::{Origin, QueuedEvent};
        use crate::model::{CrossProjectPolicy, ProjectQueryStatus, RemoteThreadRef, StateKind, ThreadMeta, ThreadOrigin, ThreadState, TrustedQueryPair};
        use loom_engine::{EndReason, TurnEnd, TurnUsage};
        let mut f = setup_cross_project_fixture("direct-reply-depth1");
        let mut remote_t = ThreadMeta::new("t-0007", "Sync subscriber list", ThreadOrigin::Coordinator, 100);
        remote_t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Allow Bash to run make sync");
        f.hub.projects.get_mut("newsletter").unwrap().threads.insert("t-0007".into(), remote_t);

        // 1. Untrusted direct follow-up pins Card B with quoted context and reply_to.
        let r1 = f.hub.follow_up_project_query("website-launch", "newsletter", "Which command is paused?", Some("pq-0001".into()), Some("Paused in Sync subscriber list.".into()));
        assert!(r1.contains("approval card"), "{r1}");
        let q1 = f.store.project_queries("website-launch").pop().unwrap();
        assert_eq!((q1.status, q1.to_slug.as_str(), q1.reply_to.as_deref()), (ProjectQueryStatus::Pending, "newsletter", Some("pq-0001")));
        assert!(q1.question.contains("In reply to \"Paused in Sync subscriber list.\":\nWhich command is paused?"));

        // 2. Trusted direct follow-up routes straight to newsletter with strict depth=1 read-only spec.
        f.hub.projects.get_mut("website-launch").unwrap().meta.trusted_query_pairs.push(TrustedQueryPair { from: "website-launch".into(), to: "newsletter".into(), created_at: 10 });
        let r2 = f.hub.follow_up_project_query("website-launch", "newsletter", "Still blocked?", Some("pq-0001".into()), Some("Draft lock Friday.".into()));
        assert!(r2.contains("trusted query started"), "{r2}");
        let q2 = f.store.project_queries("website-launch").pop().unwrap();
        assert_eq!(q2.status, ProjectQueryStatus::Running);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while f.calls.lock().unwrap().is_empty() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let spec = f.calls.lock().unwrap().pop().expect("follow-up oneshot captured");
        assert_eq!(spec.json_schema.as_deref(), Some(PROJECT_QUERY_SCHEMA));
        assert_eq!(spec.tools, vec!["Read", "Glob", "Grep"]);
        assert_eq!(spec.max_tool_turns, Some(3));
        let pq_schema: serde_json::Value = serde_json::from_str(PROJECT_QUERY_SCHEMA).unwrap();
        assert_eq!(pq_schema["additionalProperties"], serde_json::Value::Bool(false));
        assert!(pq_schema["properties"].get("actions").is_none());

        // 3. Completing follow-up resolves remote thread refs and scrubs ALL raw t-NNNN (resolved,
        // unresolved/invented, and longer-prefix token boundaries) from answer.
        let epoch = f.hub.projects["website-launch"].project_queries[&q2.id].epoch;
        let structured = serde_json::json!({
            "answer": "Paused waiting on Bash approval in @t-0007 (see library/artifacts/t-0007/notes.md, t-00070, and @t-9999).",
            "sources": ["plan.md", "library/artifacts/t-0007/notes.md"],
            "threads": ["t-0007", "t-9999"]
        });
        let end = Ok(TurnEnd { reason: EndReason::Completed, structured: Some(structured), final_text: String::new(), usage: TurnUsage { input: 100, output: 20, cost_total_usd: Some(0.002), ..TurnUsage::default() }, exit_code: Some(0) });
        f.hub.on_project_query_done("website-launch", &q2.id, epoch, end);
        let done = f.store.project_queries("website-launch").into_iter().find(|x| x.id == q2.id).unwrap();
        assert_eq!(done.status, ProjectQueryStatus::Done);
        assert_eq!(done.referenced_threads, vec![RemoteThreadRef { project_slug: "newsletter".into(), thread_id: "t-0007".into(), title: "Sync subscriber list".into() }]);
        assert_eq!(done.answer.as_deref(), Some("Paused waiting on Bash approval in Sync subscriber list (see library/artifacts/t-0007/notes.md, a thread, and a thread)."));
        assert_eq!(done.sources, vec!["plan.md", "library/artifacts/t-0007/notes.md"]);
        assert!(!done.answer.as_deref().unwrap_or("").contains("@t-0007") && !done.answer.as_deref().unwrap_or("").contains("t-9999"));

        // 4. Depth=1 still enforced: Coordinator turn from ProjectQueryDone cannot chain another query.
        let pq_done_q = QueuedEvent {
            seq: 2, event: Event::ProjectQueryDone { target_name: "Newsletter".into(), question: done.question, answer: done.answer, sources: done.sources, error: None },
            id: format!("pq-done-{}", q2.id), hop: 1, attempt: 0, origin: Origin::App, inbox_taken: 0, inbox_skip: 0,
            friction_taken: Vec::new(), told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query: true,
        };
        let chain = [Action::ProposeProjectQuery { target: "Newsletter".into(), question: "Chain?".into() }];
        assert!(f.hub.execute("website-launch", &pq_done_q, 0, &[], &chain, &[], &[])[0]["result"].as_str().unwrap_or("").contains("depth limit"));

        // 5. Off policy blocks direct follow-up with a Blocked card; early refusal without a card emits a toast.
        f.hub.projects.get_mut("newsletter").unwrap().meta.cross_project_policy = Some(CrossProjectPolicy::Off);
        let blocked = f.hub.follow_up_project_query("website-launch", "newsletter", "After off?", None, None);
        assert!(blocked.contains("turned off"), "{blocked}");
        let refused = f.hub.follow_up_project_query("website-launch", "", "Missing target", None, None);
        assert!(refused.contains("requires both"), "{refused}");
        assert!(f.rx.try_iter().any(|e| matches!(e, crate::hub::UiEvent::Toast(msg) if msg.contains("Could not send cross-project reply"))));
        let _ = std::fs::remove_dir_all(&f.dir);
    }
}
