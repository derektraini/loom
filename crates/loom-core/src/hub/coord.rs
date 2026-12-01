//! Coordinator turns: a prioritized input queue, one stateless one-shot at a time, and the
//! executor that validates every action before acting (amendments A1, A4, A5).

use super::*;
use crate::coordinator::envelope::{self, Action, Envelope};
use crate::coordinator::prompt::{self, Event, Packet};
use crate::thread_fsm::Ev;
use loom_engine::{EndReason, Oneshot};
use serde_json::json;

/// One row of `dispatch.jsonl`: the idempotency ledger for coordinator actions.
#[derive(serde::Serialize, serde::Deserialize)]
struct DispatchRow {
    key: String,
    action: String,
    /// `intent` before executing, `done` after. An `intent` with no `done` is uncertain.
    state: String,
    #[serde(default)]
    detail: String,
    ts: i64,
}

const MAX_HOPS: u8 = 2;
const DIGEST_CHARS: usize = 6_000;

impl Hub {
    pub(crate) fn send_user(&mut self, slug: &str, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() || !self.accepting(slug) {
            return;
        }
        // Persist first: the message is on disk before any turn is queued for it.
        let n = self.conv_push(slug, "user", text.clone(), |_| {});
        self.enqueue(slug, Event::UserMessage { id: format!("m-{n}"), text }, Some(format!("m-{n}")), 0, 0);
    }

    /// A composer message with a send mode. The coordinator is a one-shot process per turn, so
    /// it cannot be steered: while it is busy, `Steer` and `Queue` both hold the message (listed,
    /// removable) until it is free; `Interrupt` stops the turn in flight and sends at once.
    pub(crate) fn send_user_with(&mut self, slug: &str, text: String, mode: SendMode) {
        let text = text.trim().to_owned();
        if text.is_empty() || !self.accepting(slug) {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        let (running, busy) = (p.coord.is_some(), p.coord.is_some() || !p.queue.is_empty());
        match mode {
            SendMode::Interrupt if running => {
                // Persist and queue the new message first, so it is what the coordinator picks
                // up when the stopped turn is cleared.
                let n = self.conv_push(slug, "user", text.clone(), |_| {});
                self.queue_push(slug, Event::UserMessage { id: format!("m-{n}"), text }, Some(format!("m-{n}")), 0, 0, Origin::User, 0);
                self.stop_coordinator(slug, "Stopped to send your next message.");
            }
            SendMode::Steer | SendMode::Queue if busy => {
                let now = self.now();
                let Some(p) = self.projects.get_mut(slug) else { return };
                let id = p.held.iter().map(|h| h.id).max().unwrap_or(0) + 1;
                p.held.push(HeldMessage { id, text, ts: now });
                self.save_held(slug);
            }
            _ => self.send_user(slug, text),
        }
    }

    fn save_held(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            let _ = store::write_json(&self.store.project_dir(slug).join("coordinator/held.json"), &p.held);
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
            // Persist first, as for any user message.
            let n = self.conv_push(slug, "user", h.text.clone(), |_| {});
            self.queue_push(slug, Event::UserMessage { id: format!("m-{n}"), text: h.text }, Some(format!("m-{n}")), 0, 0, Origin::User, 0);
        }
        self.save_held(slug);
    }

    pub(crate) fn enqueue(&mut self, slug: &str, event: Event, id: Option<String>, hop: u8, attempt: u8) {
        let origin = match &event {
            Event::UserMessage { .. } | Event::Repair { .. } => Origin::User,
            Event::ScheduleFired { .. } => Origin::Schedule,
            _ => Origin::App,
        };
        self.queue_push(slug, event, id, hop, attempt, origin, 0);
        self.pump(slug);
    }

    /// Add an event to the queue without starting a turn (used from inside the executor, so the
    /// next turn is assembled only after every action of the current envelope has run).
    pub(crate) fn queue_push(&mut self, slug: &str, event: Event, id: Option<String>, hop: u8, attempt: u8, origin: Origin, inbox_taken: usize) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.seq += 1;
        let id = id.unwrap_or_else(|| format!("r-{}-{}", p.turn_seq, p.seq));
        p.queue.push(QueuedEvent { seq: p.seq, event, id, hop, attempt, origin, inbox_taken });
    }

    /// Start the next coordinator turn if none is running. User messages go ahead of reports.
    pub(crate) fn pump(&mut self, slug: &str) {
        let now = self.now();
        if self.projects.get(slug).is_some_and(|p| p.coord.is_none() && !p.held.is_empty() && p.meta.status == ProjectStatus::Active) {
            self.release_held(slug);
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.coord.is_some() || p.queue.is_empty() || p.meta.status != ProjectStatus::Active {
            self.emit_coord(slug);
            return;
        }
        let best = (0..p.queue.len()).min_by_key(|&i| (p.queue[i].event.priority(), p.queue[i].seq)).unwrap();
        let q = p.queue.remove(best);
        let choice = p.meta.coordinator.clone();
        let Some(provider) = self.providers.get(&choice.provider).cloned() else {
            let text = match &q.event {
                Event::UserMessage { text, .. } => text.clone(),
                _ => String::new(),
            };
            self.coordinator_unavailable(slug, &q, &text, &format!("The `{}` CLI is not available.", choice.provider));
            return;
        };
        let caps = provider.caps();

        let memory = self.memory(slug);
        let library = self.library(slug).items();
        let instructions = self.store.instructions(slug);
        let p = self.projects.get_mut(slug).unwrap();
        let threads: Vec<ThreadMeta> = p.threads.values().cloned().collect();
        let mut body = prompt::assemble(&Packet {
            project: &p.meta,
            instructions: &instructions,
            memory_index: &memory.index(),
            preferences: &memory.preferences(),
            library: &library,
            threads: &threads,
            conversation: &p.conv,
            now,
            event: &q.event,
        });
        if !caps.structured_output {
            body.push_str("\nReply with exactly one ```json fenced block containing the object {\"say\": \"...\", \"actions\": [...]} and nothing else.\n");
        }

        let dir = self.store.project_dir(slug).join("coordinator");
        let system_file = dir.join("system.md");
        let _ = store::write_atomic(&system_file, prompt::SYSTEM.as_bytes());
        p.turn_seq += 1;
        p.epoch += 1;
        let (turn, epoch) = (p.turn_seq, p.epoch);
        // The turn journal starts as an intent; `finish_turn` completes it.
        let _ = store::write_json(
            &dir.join(format!("turns/{turn:05}.json")),
            &json!({"n": turn, "event": q.event.type_name(), "event_id": q.id, "hop": q.hop, "attempt": q.attempt, "started": now, "prompt": body, "state": "running"}),
        );
        let spec = Oneshot {
            cwd: self.store.project_dir(slug),
            prompt: body.clone(),
            system_prompt_file: Some(system_file),
            json_schema: caps.structured_output.then(|| envelope::SCHEMA.to_owned()),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            env: vec![("LOOM_ROLE".into(), "coordinator".into()), ("LOOM_PROJECT".into(), slug.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        p.coord = Some(CoordRun { epoch, turn, q, cancel: None, partial: String::new(), text: String::new(), last_emit: Instant::now(), dirty: false, prompt: body, provider: choice.provider.clone(), model: choice.model.clone() });
        self.emit_coord(slug);

        let tx = self.tx.clone();
        let slug_owned = slug.to_owned();
        std::thread::Builder::new()
            .name(format!("loom-coord-{slug}"))
            .spawn(move || {
                let (tx_ev, tx_sp, s1, s2) = (tx.clone(), tx.clone(), slug_owned.clone(), slug_owned.clone());
                let result = provider
                    .oneshot(&spec, &mut |ev| drop(tx_ev.send(HubMsg::Coord { slug: s1.clone(), epoch, ev })), &mut |cancel| drop(tx_sp.send(HubMsg::CoordSpawned { slug: s2.clone(), epoch, cancel })))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(HubMsg::CoordDone { slug: slug_owned, epoch, result });
            })
            .expect("spawn coordinator turn");
    }

    pub(crate) fn on_coord_event(&mut self, slug: &str, epoch: u64, ev: AgentEvent) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        // Run fencing: a restarted or stopped turn's late events are dropped.
        let Some(run) = p.coord.as_mut().filter(|r| r.epoch == epoch) else { return };
        match ev {
            AgentEvent::StructuredDelta { partial_json } => {
                run.partial.push_str(&partial_json);
                run.dirty = true;
            }
            AgentEvent::TextDelta { text, .. } => {
                run.text.push_str(&text);
                // A provider without structured output streams the JSON as text.
                if run.partial.is_empty() {
                    run.dirty = true;
                }
            }
            AgentEvent::RateLimit { status, resets_at, five_hour, seven_day, five_hour_resets_at, seven_day_resets_at } => {
                let provider = run.provider.clone();
                self.record_limits(&provider, status, resets_at, five_hour, seven_day, five_hour_resets_at, seven_day_resets_at);
                return;
            }
            _ => return,
        }
        // Coalesce live text to roughly one update per 32 ms; the tick flushes the remainder.
        if run.dirty && run.last_emit.elapsed() >= Duration::from_millis(32) {
            self.flush_coord_stream(slug);
        }
    }

    pub(crate) fn flush_coord_stream(&mut self, slug: &str) {
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.coord.as_mut()) else { return };
        if !run.dirty {
            return;
        }
        run.dirty = false;
        run.last_emit = Instant::now();
        let src = if run.partial.is_empty() { &run.text } else { &run.partial };
        let stream = envelope::partial_say(src).unwrap_or_default();
        let stuck = self.projects.get(slug).and_then(|p| p.stuck.clone());
        self.emit(UiEvent::CoordState { slug: slug.to_owned(), busy: true, stream, stuck });
    }

    pub(crate) fn on_coord_done(&mut self, slug: &str, epoch: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.coord.as_ref().map(|r| r.epoch) != Some(epoch) {
            return;
        }
        let run = p.coord.take().unwrap();
        let dir = self.store.project_dir(slug).join("coordinator");
        let journal = dir.join(format!("turns/{:05}.json", run.turn));

        let (envelope, problem, raw): (Option<Envelope>, String, serde_json::Value) = match &result {
            Err(e) => (None, clip(e, 300), json!(null)),
            Ok(end) => {
                // Usage truth: a one-shot is a fresh native session, so its cumulative cost is this turn's cost.
                let row = crate::usage::row(now, "coordinator", None, &run.provider, &run.model, &end.usage, end.usage.cost_total_usd);
                let _ = self.store.append_usage(slug, &row);
                match &end.reason {
                    // `is_error` beats `subtype == success`: the engine already folded that into the reason.
                    EndReason::Completed => {
                        let env = end.structured.as_ref().and_then(envelope::parse).or_else(|| envelope::extract_from_text(&end.final_text));
                        let problem = if env.is_some() { String::new() } else { "the reply was not a valid envelope".to_owned() };
                        (env, problem, end.structured.clone().unwrap_or_else(|| json!({"text": clip(&end.final_text, 4000)})))
                    }
                    EndReason::Interrupted => (None, "interrupted".into(), json!(null)),
                    EndReason::Error(e) => (None, clip(e, 300), json!(null)),
                    EndReason::MaxTurns => (None, "the coordinator ran out of turns".into(), json!(null)),
                    EndReason::UsageLimit { .. } => (None, "usage limit reached".into(), json!(null)),
                }
            }
        };
        self.emit_usage(slug);

        let Some(env) = envelope else {
            let _ = store::write_json(&journal, &json!({"n": run.turn, "event": run.q.event.type_name(), "event_id": run.q.id, "state": "failed", "problem": problem, "prompt": run.prompt, "finished": now}));
            self.coord_failed(slug, run, &problem);
            return;
        };

        if let Some(p) = self.projects.get_mut(slug) {
            p.stuck = None;
        }
        // The report turn succeeded: only now do the memory candidates it carried leave the inbox.
        if run.q.inbox_taken > 0 {
            self.memory(slug).drop_inbox(run.q.inbox_taken);
        }
        let turn = run.turn;
        if !env.say.trim().is_empty() {
            self.conv_push(slug, "coordinator", env.say.trim(), |e| e.turn = Some(turn));
            if let Some(p) = self.projects.get(slug) {
                self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: "coordinator", title: p.meta.name.clone(), body: clip(env.say.trim(), 160) });
            }
        }
        for n in &env.notes {
            self.note(slug, n.clone());
        }
        let executed = self.execute(slug, &run.q, &env.actions);
        let _ = store::write_json(
            &journal,
            &json!({"n": turn, "event": run.q.event.type_name(), "event_id": run.q.id, "hop": run.q.hop, "state": "done", "prompt": run.prompt, "envelope": raw, "executed": executed, "notes": env.notes, "finished": now}),
        );
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// A turn produced nothing usable. One repair attempt, then degrade (amendment A4): a user
    /// message gets the manual routing chooser with its text intact; app events get a note.
    fn coord_failed(&mut self, slug: &str, run: CoordRun, problem: &str) {
        let original = match &run.q.event {
            Event::UserMessage { text, .. } => text.clone(),
            Event::Repair { original, .. } => original.clone(),
            Event::ThreadDigest { original, .. } => original.clone(),
            _ => String::new(),
        };
        let is_user = run.q.id.starts_with("m-");
        if problem == "interrupted" {
            self.pump(slug);
            return;
        }
        if run.q.attempt == 0 && (is_user || matches!(run.q.event, Event::ThreadReports { .. } | Event::CatchUp { .. })) {
            // A reply that was not an envelope gets a repair prompt; an error or timeout simply
            // gets the same event once more (nothing was dispatched, so this is not a replay).
            let invalid = problem.contains("not a valid envelope");
            let event = if is_user && invalid { Event::Repair { original, problem: problem.to_owned() } } else { run.q.event };
            self.queue_push(slug, event, Some(run.q.id), run.q.hop, 1, run.q.origin, run.q.inbox_taken);
            self.pump(slug);
            return;
        }
        self.coordinator_unavailable(slug, &run.q, &original, problem);
    }

    fn coordinator_unavailable(&mut self, slug: &str, q: &QueuedEvent, original: &str, problem: &str) {
        if let Some(p) = self.projects.get_mut(slug) {
            p.stuck = Some(format!("Claude's replies aren't getting through ({problem})."));
        }
        if q.id.starts_with("m-") && !original.is_empty() {
            let text = original.to_owned();
            self.conv_push(slug, "route_choice", text, |e| e.status = "open".into());
        } else {
            self.note(slug, format!("The coordinator could not process a {} event: {problem}", q.event.type_name()));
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
        let Some(text) = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry && e.kind == "route_choice" && e.status == "open")).map(|e| e.text.clone()) else { return };
        match choice {
            Route::AnswerHere => {
                self.conv_update(slug, entry, |e| e.status = "answer_here".into());
                self.enqueue(slug, Event::Repair { original: text, problem: "the user asked you to answer this directly in \"say\" with no actions".into() }, Some(format!("m-{entry}")), 0, 1);
            }
            Route::NewThread => {
                self.conv_update(slug, entry, |e| e.status = "new_thread".into());
                let title = clip(text.lines().next().unwrap_or("Task"), 60);
                let repo = self.projects.get(slug).and_then(|p| if p.meta.repos.len() == 1 { Some(p.meta.repos[0].name.clone()) } else { None });
                self.start_thread(slug, &title, &text, repo.as_deref(), None, None, None, None, None, "user");
            }
            Route::Existing(tid) => {
                self.conv_update(slug, entry, |e| e.status = format!("sent:{tid}"));
                self.send_to_thread(slug, &tid, &text);
            }
        }
    }

    pub(crate) fn stop_coordinator(&mut self, slug: &str, why: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        if let Some(run) = p.coord.take() {
            if let Some(c) = run.cancel {
                c.cancel();
            }
            // Bump the epoch so anything still in flight from that turn is fenced out.
            p.epoch += 1;
            self.note(slug, why.to_owned());
        }
        self.pump(slug);
        self.emit_coord(slug);
    }

    /// "Restart Claude": kill the turn, clear the queue, forget the stuck state. Workers are untouched.
    pub(crate) fn restart_coordinator(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let dropped = p.queue.len();
        p.queue.clear();
        p.pending_reports.clear();
        p.reports_due = None;
        p.batch = Default::default();
        p.stuck = None;
        if let Some(run) = p.coord.take() {
            if let Some(c) = run.cancel {
                c.cancel();
            }
        }
        p.epoch += 1;
        self.save_pending(slug);
        self.note(slug, if dropped > 0 { format!("Coordinator restarted. {dropped} queued event(s) were dropped; threads were not touched.") } else { "Coordinator restarted. Threads were not touched.".to_owned() });
        self.emit_coord(slug);
    }

    fn ledger_path(&self, slug: &str) -> PathBuf {
        self.store.project_dir(slug).join("dispatch.jsonl")
    }

    /// Validate and run each action. Returns the journal rows.
    fn execute(&mut self, slug: &str, q: &QueuedEvent, actions: &[Action]) -> Vec<serde_json::Value> {
        let now = self.now();
        let seen: Vec<DispatchRow> = store::read_jsonl(&self.ledger_path(slug));
        // Only a turn rooted in something the user (or a schedule the user made) asked for may
        // start threads. Repair and digest hops inherit their origin, so a report cannot reach
        // `start_thread` through a `read_thread` detour.
        let is_report_turn = q.origin == Origin::App;
        let mut journal = Vec::new();
        let mut digest_requested = false;
        for (i, action) in actions.iter().enumerate() {
            let key = format!("{}/{}/{}", q.id, q.hop, i);
            // Idempotency: the same (event, hop, index) never executes twice, whatever redelivers it.
            if seen.iter().any(|r| r.key == key) {
                journal.push(json!({"key": key, "type": action.type_name(), "result": "skipped: already dispatched"}));
                continue;
            }
            let _ = store::append_jsonl(&self.ledger_path(slug), &DispatchRow { key: key.clone(), action: action.type_name().into(), state: "intent".into(), detail: String::new(), ts: now });
            let result = self.execute_one(slug, q, action, is_report_turn, &mut digest_requested);
            let _ = store::append_jsonl(&self.ledger_path(slug), &DispatchRow { key: key.clone(), action: action.type_name().into(), state: "done".into(), detail: result.clone(), ts: now });
            journal.push(json!({"key": key, "type": action.type_name(), "result": result}));
        }
        journal
    }

    fn execute_one(&mut self, slug: &str, q: &QueuedEvent, action: &Action, is_report_turn: bool, digest_requested: &mut bool) -> String {
        let now = self.now();
        let Some(p) = self.projects.get(slug) else { return "no project".into() };
        match action {
            Action::StartThread { title, prompt, repo, base, kind, provider, model, effort } => {
                // Report-turn guard: a thread's report can never spawn more threads by itself.
                let downgrade = if is_report_turn {
                    Some("work the app proposed on its own needs your go-ahead")
                } else if p.meta.require_go_ahead {
                    Some("this project asks for a go-ahead before starting threads")
                } else {
                    None
                };
                if let Some(why) = downgrade {
                    let item = Suggestion { title: title.clone(), prompt: prompt.clone(), repo: repo.clone(), kind: kind.clone(), started: None, ..Suggestion::default() };
                    self.conv_push(slug, "suggestions", why.to_owned(), |e| {
                        e.items = vec![item];
                        e.status = "open".into();
                    });
                    return format!("downgraded to suggestion: {why}");
                }
                match self.start_thread(slug, title, prompt, repo.as_deref(), base.as_deref(), kind.as_deref(), provider.as_deref(), model.as_deref(), effort.as_deref(), "coordinator") {
                    Some(tid) => {
                        self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: format!("Coordinator sent '{}' to a new thread", clip(title.trim(), 48)) });
                        format!("started {tid}")
                    }
                    None => "refused".into(),
                }
            }
            Action::SendToThread { thread, message } => {
                if !p.threads.contains_key(thread) {
                    self.note(slug, format!("The coordinator tried to message `{thread}`, which does not exist."));
                    return "unknown thread".into();
                }
                let title = p.threads.get(thread).map(|t| t.title.clone()).unwrap_or_default();
                self.send_to_thread(slug, thread, message);
                self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: format!("Coordinator sent a follow-up to '{}'", clip(&title, 48)) });
                format!("sent to {thread}")
            }
            Action::SuggestThreads { items } => {
                let known: Vec<String> = p.meta.repos.iter().map(|r| r.name.clone()).collect();
                let items: Vec<Suggestion> = items
                    .iter()
                    .filter(|i| !i.title.trim().is_empty() && !i.prompt.trim().is_empty())
                    .take(8)
                    .map(|i| Suggestion { repo: i.repo.clone().filter(|r| known.contains(r)), started: None, ..i.clone() })
                    .collect();
                if items.is_empty() {
                    return "no valid items".into();
                }
                let n = items.len();
                self.conv_push(slug, "suggestions", String::new(), |e| {
                    e.items = items;
                    e.status = "open".into();
                });
                format!("{n} suggestion(s)")
            }
            Action::Remember { file, title, hook, content, kind } => {
                if !p.meta.memory_enabled {
                    return "memory is off for this project".into();
                }
                let file = crate::memory::safe_file(file.as_deref(), kind.as_deref());
                match self.memory(slug).remember(&file, title, hook.as_deref(), content, kind.as_deref().unwrap_or("reference"), now) {
                    Ok(()) => {
                        self.emit_memory(slug);
                        self.maybe_curate(slug);
                        self.toast(format!("Saved to memory: {title}"));
                        format!("remembered in {file}")
                    }
                    Err(e) => {
                        self.note(slug, format!("Could not save a memory: {e}"));
                        format!("error: {e}")
                    }
                }
            }
            Action::Forget { file, title } => {
                let file = file.as_deref().map(|f| crate::memory::safe_file(Some(f), None));
                match self.memory(slug).forget(file.as_deref(), title, now) {
                    Ok(n) => {
                        self.emit_memory(slug);
                        self.toast(if n > 0 { format!("Forgot: {title}") } else { format!("Nothing in memory matched \"{title}\"") });
                        format!("removed {n}")
                    }
                    Err(e) => format!("error: {e}"),
                }
            }
            Action::SetThreadState { thread, state, reason } => match ThreadState::parse(state) {
                Some(to) if p.threads.contains_key(thread) => {
                    self.set_state(slug, thread, &Ev::Set(to, reason.clone().unwrap_or_default()));
                    format!("{thread} → {state}")
                }
                _ => "invalid thread or state".into(),
            },
            Action::StopThread { thread } => {
                if p.threads.contains_key(thread) {
                    self.stop_thread(slug, thread);
                    format!("stopped {thread}")
                } else {
                    "unknown thread".into()
                }
            }
            Action::ReadThread { thread } => {
                if !p.threads.contains_key(thread) {
                    return "unknown thread".into();
                }
                // Bounded: one digest per turn, at most two hops per user message.
                if *digest_requested || q.hop >= MAX_HOPS {
                    return "skipped: digest limit reached".into();
                }
                *digest_requested = true;
                let digest = self.thread_digest(slug, thread);
                let original = match &q.event {
                    Event::UserMessage { text, .. } => text.clone(),
                    Event::ThreadDigest { original, .. } | Event::Repair { original, .. } => original.clone(),
                    Event::ThreadReports { body } | Event::CatchUp { body, .. } => body.clone(),
                    Event::ScheduleFired { prompt, .. } => prompt.clone(),
                    Event::ProjectCreated => String::new(),
                };
                self.queue_push(slug, Event::ThreadDigest { thread: thread.clone(), digest, original }, Some(q.id.clone()), q.hop + 1, 0, q.origin, 0);
                format!("digest of {thread} queued")
            }
            Action::ProposeInstructions { content } => {
                if content.chars().count() > INSTRUCTIONS_LIMIT {
                    self.note(slug, format!("The coordinator proposed instructions longer than {INSTRUCTIONS_LIMIT} characters; ignored."));
                    return "too long".into();
                }
                // Never applied silently: the user clicks Apply or Dismiss.
                let content = content.clone();
                self.conv_push(slug, "proposal", content, |e| e.status = "open".into());
                "proposal shown".into()
            }
            Action::Schedule { title, prompt, cron } => {
                self.add_schedule(slug, title, prompt, cron);
                "schedule added".into()
            }
            Action::SetSetting { key, value } => {
                let patch = match (key.as_str(), value) {
                    ("max_parallel_threads", v) => v.as_u64().map(|n| ProjectPatch { max_parallel_threads: Some(n as usize), ..ProjectPatch::default() }),
                    ("require_go_ahead", v) => v.as_bool().map(|b| ProjectPatch { require_go_ahead: Some(b), ..ProjectPatch::default() }),
                    _ => None,
                };
                match patch {
                    Some(patch) => {
                        self.update_project(slug, patch);
                        format!("{key} updated")
                    }
                    None => format!("unsupported setting {key}"),
                }
            }
            // Phase 3 proposals. Each only ever shows a card; nothing here starts work.
            Action::SuggestHandoff { thread, reason } => self.suggest_handoff(slug, thread, reason.as_deref()),
            Action::SuggestFanout { title, prompt, repo, count } => self.suggest_fanout(slug, title, prompt, repo.as_deref(), *count),
            Action::SuggestTodos { todos } => self.show_todo_suggestions(slug, todos),
        }
    }

    /// Last three reports plus the tail of the transcript, bounded.
    pub(crate) fn thread_digest(&self, slug: &str, tid: &str) -> String {
        let mut out = String::new();
        let dir = self.store.thread_dir(slug, tid).join("reports");
        let mut reports: Vec<_> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        reports.sort();
        for path in reports.iter().rev().take(3).rev() {
            if let Ok(s) = std::fs::read_to_string(path) {
                out.push_str(&format!("--- report {} ---\n{}\n", path.file_stem().and_then(|s| s.to_str()).unwrap_or(""), clip(&s, 1_200)));
            }
        }
        out.push_str("--- recent transcript ---\n");
        let items = self.store.transcript(slug, tid);
        for it in items.iter().rev().take(40).rev() {
            let line = match it.kind.as_str() {
                "tool" => format!("[tool {} {}] {}", it.tool, it.status, clip(&it.detail, 160)),
                "permission" => format!("[permission {} {}]", it.tool, it.status),
                k => format!("{k}: {}", clip(&it.text, 600)),
            };
            out.push_str(&line);
            out.push('\n');
        }
        let n = out.chars().count();
        if n > DIGEST_CHARS { out.chars().skip(n - DIGEST_CHARS).collect() } else { out }
    }

    pub(crate) fn start_suggestion(&mut self, slug: &str, entry: u64, index: Option<usize>) {
        if !self.accepting(slug) {
            return;
        }
        let Some(items) = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry && e.kind == "suggestions")).map(|e| e.items.clone()) else { return };
        let picks: Vec<usize> = match index {
            Some(i) => vec![i],
            None => (0..items.len()).collect(),
        };
        // Started by the app with no model call: the user's click is the go-ahead.
        for i in picks {
            let Some(item) = items.get(i).filter(|it| it.started.is_none()) else { continue };
            if let Some(tid) = self.start_thread(slug, &item.title, &item.prompt, item.repo.as_deref(), None, item.kind.as_deref(), None, None, None, "suggestion") {
                self.conv_update(slug, entry, |e| {
                    if let Some(it) = e.items.get_mut(i) {
                        it.started = Some(tid.clone());
                    }
                    if e.items.iter().all(|it| it.started.is_some()) {
                        e.status = "started".into();
                    }
                });
            }
        }
    }

    pub(crate) fn apply_proposal(&mut self, slug: &str, entry: u64, apply: bool) {
        let Some(text) = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry && e.kind == "proposal" && e.status == "open")).map(|e| e.text.clone()) else { return };
        if apply {
            if let Err(e) = self.store.save_instructions(slug, &text) {
                self.toast(e.to_string());
                return;
            }
            self.emit(UiEvent::Instructions { slug: slug.to_owned(), text });
        }
        self.conv_update(slug, entry, |e| e.status = if apply { "applied".into() } else { "dismissed".into() });
    }

    /// Flush batched thread reports into one coordinator event (with any memory candidates): a
    /// catch-up when the person has just come back, otherwise a `thread_reports` turn.
    pub(crate) fn flush_reports(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.pending_reports.is_empty() || p.coord.is_some() {
            return;
        }
        let mut body = std::mem::take(&mut p.pending_reports).join("\n\n");
        p.reports_due = None;
        self.save_pending(slug);
        let Some(p) = self.projects.get_mut(slug) else { return };
        let mut taken = 0;
        if p.meta.memory_enabled {
            // Candidates stay in the inbox until this turn succeeds; a dropped turn loses none.
            let cands = self.memory(slug).peek_inbox(20);
            taken = cands.len();
            if !cands.is_empty() {
                body.push_str("\n\nMemory candidates proposed by threads (accept the worthwhile ones with \"remember\", ignore the rest):\n");
                for c in &cands {
                    body.push_str(&format!("- from {} [{}] {}: {}\n", c.thread, c.kind, c.title, clip(&c.content, 400)));
                }
            }
        }
        let event = self.report_event(slug, body);
        self.queue_push(slug, event, None, 0, 0, Origin::App, taken);
        self.pump(slug);
    }
}
