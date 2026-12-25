//! Same-thread provider handoff (Q1): a thread continues on the other provider in place.
//!
//! Rules this file keeps:
//! - persist first: the `handoff` transcript item (`preparing`) is on disk before anything runs;
//! - the summary comes from **one stripped one-shot on the receiving provider** (no tools, no
//!   session), never from a conversational session; the leaving provider may be out of quota;
//! - a summary that fails does not stop the handoff: the packet is assembled from the record and
//!   says so;
//! - the thread keeps its id, worktree, branch, checkpoints and comments; only the provider
//!   session changes (a new segment);
//! - a parked thread's pending turn is handed to the new provider as one app-written message;
//!   nothing more is ever written to the parked provider's session;
//! - a handoff never happens unasked (the coordinator can only propose one as a card);
//! - a pause, a quit or a crash while the summary is being written leaves the thread on its old
//!   provider, and says so.

use super::*;
use crate::handoff::{self, PacketParts};
use loom_engine::{Effort, SessionStart};

/// The one-shot's cancel flag, and its handle once the process exists.
type CancelSlot = Arc<Mutex<(bool, Option<Arc<dyn Cancel>>)>>;

/// A handoff whose summary is being written.
pub(crate) struct HandoffRun {
    /// The transcript item that records it (the fence for the one-shot's answer).
    pub n: u64,
    pub from: String,
    pub to: String,
    /// The model the summary one-shot runs on (recorded on its usage row).
    pub model: String,
    /// Monotonic start timestamp of the summary one-shot for `UsageRow.duration_ms`.
    pub started_mono: MonoInstant,
    /// The one-shot's cancel handle, set from the worker thread as soon as the process exists;
    /// `true` once cancelled (a handle that arrives later is cancelled on arrival).
    pub cancel: CancelSlot,
    /// The packet seeds a fresh thread instead of switching this one (a read-only import, Q3).
    pub continue_as_new: bool,
}

/// The app-written message that carries a parked thread's interrupted turn to the new provider.
pub fn continuation_text(from: &str, request: &str) -> String {
    format!("Continue the turn the usage limit interrupted on {from}. The request was:\n\n{}", request.trim())
}

/// The text of the nudge Loom sends on a plain resume after a limit (not a user request).
const RESUME_NUDGE: &str = "The usage limit has reset.";

impl Hub {
    /// Is a handoff of this thread being prepared?
    pub(crate) fn handoff_preparing(&self, slug: &str, tid: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| p.handoffs.contains_key(tid))
    }

    /// Why this thread cannot be handed to `to` right now, in plain words (`None` = it can).
    pub(crate) fn handoff_refusal(&self, slug: &str, tid: &str, to: &str) -> Option<String> {
        let p = self.projects.get(slug)?;
        let Some(t) = p.threads.get(tid) else { return Some(THREAD_GONE.to_owned()) };
        if t.read_only() {
            return Some("This thread is read-only. Continue it as a new thread instead.".into());
        }
        if p.handoffs.contains_key(tid) {
            return Some(format!("A handoff of \"{}\" is already being prepared.", clip(&t.title, 60)));
        }
        let busy = p.live.get(tid).is_some_and(|l| l.holds_slot()) || matches!(t.state, ThreadState::Working | ThreadState::Landing);
        if busy {
            return Some(format!("\"{}\" is working. Stop it or wait for the turn to end, then hand it off.", clip(&t.title, 60)));
        }
        if to != "pi" {
            return Some(format!("Loom cannot hand off a thread to {to}."));
        }
        if !self.providers.contains_key(to) {
            return Some(format!("{to} is not available, so the thread cannot continue there."));
        }
        if let Some(probe) = self.probes.iter().find(|pr| pr.provider == to).filter(|pr| !pr.usable()) {
            let why = if probe.problems.is_empty() { "not found".to_owned() } else { probe.problems.join("; ") };
            return Some(format!("{to} is not available ({why}), so the thread cannot continue there."));
        }
        if let Err(why) = self.provider_for(to) {
            return Some(why);
        }
        None
    }

    /// The user asked a thread to continue on the other provider (`to: None`) or on `to`.
    pub(crate) fn start_handoff(&mut self, slug: &str, tid: &str, to: Option<String>) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            self.toast(THREAD_GONE);
            return;
        };
        let to = to.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| handoff::other_provider(&t.provider).to_owned());
        if let Some(why) = self.handoff_refusal(slug, tid, &to) {
            self.toast(format!("Not handed off. {why}"));
            return;
        }
        self.launch_handoff(slug, tid, &t, to, false);
    }

    /// Persist the handoff item, then run the summary one-shot on `to`. With `continue_as_new`
    /// the packet seeds a fresh thread instead of switching this one (Q3's read-only imports).
    pub(crate) fn launch_handoff(&mut self, slug: &str, tid: &str, t: &ThreadMeta, to: String, continue_as_new: bool) {
        // A provider that can't run here is said in words: the press is never silently ignored.
        let provider = match self.provider_for(&to) {
            Ok(p) => p,
            Err(why) => return self.toast(if continue_as_new { format!("Not continued: {why}") } else { format!("Not handed off: {why}") }),
        };
        let from = t.provider.clone();
        // 1. Persist first: the event is in the thread before anything runs.
        let detail = if continue_as_new { "new thread".to_owned() } else { String::new() };
        let n = self.tr_push(slug, tid, Item::Handoff { text: String::new(), from: from.clone(), to: to.clone(), status: HandoffStatus::Preparing, detail });
        // 2. One stripped one-shot on the receiving provider writes the summary.
        let dir = self.store.thread_dir(slug, tid);
        let handoffs = dir.join("handoffs");
        let _ = self.store.fs().create_dir_all(&handoffs);
        let system_file = handoffs.join("summary-system.md");
        if let Err(e) = self.store.write_atomic(&system_file, handoff::SUMMARY_SYSTEM.as_bytes()) {
            self.handoff_failed(slug, tid, n, &format!("could not prepare the summary ({e})"));
            return;
        }
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        let model = self.handoff_model(slug, &to, &t.model);
        let spec = loom_engine::Oneshot {
            cwd: dir.clone(),
            prompt: handoff::summary_prompt(&t.title, &items),
            system_prompt_file: Some(system_file),
            json_schema: Some(handoff::SUMMARY_SCHEMA.to_owned()),
            model: model.clone(),
            effort: Some(Effort::Low),
            tools: Vec::new(),
            max_tool_turns: None,
            env: vec![("LOOM_ROLE".into(), "handoff".into()), ("LOOM_PROJECT".into(), slug.to_owned()), ("LOOM_THREAD_ID".into(), tid.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let mono_now = self.clock.monotonic();
        let cancel: CancelSlot = Arc::new(Mutex::new((false, None)));
        if let Some(p) = self.projects.get_mut(slug) {
            p.handoffs.insert(tid.to_owned(), HandoffRun { n, from: from.clone(), to: to.clone(), model, started_mono: mono_now, cancel: cancel.clone(), continue_as_new });
        }
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("preparing the handoff to {to}") });
        let tx = self.tx.clone();
        let (s, th) = (slug.to_owned(), tid.to_owned());
        let (tx_err, s_err, th_err) = (tx.clone(), s.clone(), th.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-handoff-{tid}")).spawn(move || {
            let mut on_spawn = |c: Arc<dyn Cancel>| {
                let mut g = cancel.lock().unwrap_or_else(|e| e.into_inner());
                if g.0 {
                    c.cancel();
                }
                g.1 = Some(c);
            };
            let result = provider.oneshot(&spec, &mut |_| {}, &mut on_spawn).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::HandoffSummary { slug: s, tid: th, n, result });
        }) {
            let _ = tx_err.send(HubMsg::HandoffSummary { slug: s_err, tid: th_err, n, result: Err(format!("Failed to spawn handoff thread: {e}")) });
        }
    }

    /// The model the receiving provider runs: the thread's own, translated; failing that, the
    /// project's thread model when the project already uses that provider, else `opus`.
    fn handoff_model(&self, slug: &str, to: &str, current: &str) -> String {
        let fallback = self.eff_of(slug).map(|e| e.threads).filter(|t| t.provider == to).map(|t| t.model).unwrap_or_else(|| handoff::default_model(to));
        handoff::model_for(to, current, &handoff::model_for(to, &fallback, &handoff::default_model(to)))
    }

    /// Move handoff row `n` to `to`, with what happened and (once written) its packet.
    fn set_handoff(&mut self, slug: &str, tid: &str, n: u64, to: HandoffStatus, packet: Option<String>, what: String) {
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Handoff { status, text, detail, .. } = b {
                *status = to;
                *detail = what;
                if let Some(p) = packet {
                    *text = p;
                }
            }
        });
    }

    fn handoff_failed(&mut self, slug: &str, tid: &str, n: u64, why: &str) {
        if let Some(p) = self.projects.get_mut(slug) {
            p.handoffs.remove(tid);
        }
        let from = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.provider.clone()).unwrap_or_default();
        self.set_handoff(slug, tid, n, HandoffStatus::Failed, None, format!("The handoff did not happen: {why}. The thread is still on {from}."));
        self.toast(format!("The handoff did not happen: {why}."));
        self.dispatch_held_after_handoff(slug, tid);
    }

    /// The summary one-shot answered (or failed): build the packet and switch the thread.
    pub(crate) fn on_handoff_summary(&mut self, slug: &str, tid: &str, n: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        if !self.projects.get(slug).and_then(|p| p.handoffs.get(tid)).is_some_and(|r| r.n == n) {
            return;
        }
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.handoffs.remove(tid)) else { return };
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let (from, to) = (run.from.clone(), run.to.clone());
        if let Ok(end) = &result {
            let duration_ms = Some(self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64);
            let row = crate::usage::row(now, "thread", Some(tid), &to, &run.model, &end.usage, end.usage.cost_total_usd)
                .with_telemetry(Some("low"), duration_ms, Some(crate::model::RoutedBy::Default));
            let _ = self.store.append_usage(slug, &row);
            self.emit_usage(slug);
        }
        let (parsed, why_not) = parse_handoff_summary_result(&result);
        let items: Vec<TranscriptItem> = self.rt(slug, tid).map(|rt| rt.items.iter().filter(|i| i.n < n).cloned().collect()).unwrap_or_default();
        let generated = parsed.is_some();
        let summary = parsed.unwrap_or_else(|| handoff::mechanical_summary(&items, &t.last_report));
        let instructions = self.store.instructions(slug);
        let packet = handoff::packet(&PacketParts { from: &from, to: &to, title: &t.title, instructions: &instructions, summary: &summary, generated, items: &items });
        let dir = self.store.thread_dir(slug, tid).join("handoffs");
        let k = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".md") && e.file_name().to_string_lossy().chars().next().is_some_and(|c| c.is_ascii_digit())).count())
            .unwrap_or(0)
            + 1;
        let file = format!("{k:03}.md");
        if let Err(e) = self.store.write_atomic(&dir.join(&file), packet.as_bytes()) {
            self.handoff_failed(slug, tid, n, &format!("the packet could not be saved ({e})"));
            return;
        }
        if run.continue_as_new {
            let author = if generated { handoff::Author::Written { by: to.clone(), model: run.model.clone() } } else { handoff::Author::Assembled { why: why_not, source: "the imported transcript".into() } }.sentence();
            self.finish_continue_import(slug, tid, n, &packet, &to, &author);
            return;
        }
        let parked = t.state.park().is_some();
        let pending = parked.then(|| items.iter().rev().find(|i| i.is_spoken() && !i.text().starts_with(RESUME_NUDGE)).map(|i| i.text().to_owned())).flatten();
        self.apply_handoff_switch(slug, tid, HandoffSwitch { n, from: &from, to: &to, prev_model: &t.model, file, parked, now });
        let author = if generated { handoff::Author::Written { by: to.clone(), model: run.model.clone() } } else { handoff::Author::Assembled { why: why_not, source: "the thread record".into() } }.sentence();
        self.set_handoff(slug, tid, n, HandoffStatus::Done, Some(packet), author);
        let note = if from == to { format!("started fresh on {to}") } else { format!("handed off from {from} to {to}") };
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: note });
        self.emit_threads(slug);
        if let Some(request) = pending {
            let text = continuation_text(&from, &request);
            let m = self.tr_user(slug, tid, text.clone(), Delivery::Pending);
            if let Some(rt) = self.rt(slug, tid) {
                rt.outbox.push_front((m, text));
            }
        }
        self.dispatch_held_after_handoff(slug, tid);
    }

    fn apply_handoff_switch(&mut self, slug: &str, tid: &str, sw: HandoffSwitch<'_>) {
        self.close_session(slug, tid);
        let model = self.handoff_model(slug, sw.to, sw.prev_model);
        let _ = std::fs::remove_file(self.store.thread_dir(slug, tid).join("brief.md"));
        if let Some(tm) = self.thread_mut(slug, tid) {
            if tm.segments.is_empty() {
                tm.segments.push(Segment { provider: sw.from.to_owned(), native_session_id: tm.native_session_id.clone(), since: tm.created, since_turn: 0, since_n: 0 });
            }
            let session = uuid::Uuid::new_v4().to_string();
            tm.segments.push(Segment { provider: sw.to.to_owned(), native_session_id: session.clone(), since: sw.now, since_turn: tm.turns, since_n: sw.n });
            tm.provider = sw.to.to_owned();
            tm.native_session_id = session;
            tm.started = false;
            tm.cost_checkpoint_usd = 0.0;
            tm.model = model;
            tm.effort = handoff::effort_for(sw.to, &tm.effort);
            tm.routed_by = crate::model::RoutedBy::Default;
            tm.limit_continued = false;
            if let ThreadState::Failed { retry, .. } = &mut tm.state {
                *retry = None;
            }
            tm.retried = false;
            tm.reseed = false;
            tm.seed_packet = Some(sw.file);
            tm.updated = sw.now;
            if sw.parked {
                tm.state = ThreadState::Idle { why: String::new() };
            }
        }
        self.save_thread(slug, tid);
    }

    /// Messages that waited while the handoff was prepared go out now (to whichever provider the
    /// thread is on after it).
    fn dispatch_held_after_handoff(&mut self, slug: &str, tid: &str) {
        let waiting = self.rt(slug, tid).is_some_and(|rt| !rt.outbox.is_empty());
        if waiting && self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active) {
            self.dispatch_outbox(slug, tid);
        }
        self.emit_threads(slug);
    }

    /// A pause or a quit while a summary is being written: cancel it; the thread stays where it
    /// was. Messages written meanwhile were never sent and are marked so (never sent later).
    pub(crate) fn cancel_handoffs(&mut self, slug: &str) {
        let runs: Vec<(String, HandoffRun)> = self.projects.get_mut(slug).map(|p| p.handoffs.drain().collect()).unwrap_or_default();
        let quitting = self.stopping;
        for (tid, run) in runs {
            {
                let mut g = run.cancel.lock().unwrap_or_else(|e| e.into_inner());
                g.0 = true;
                if let Some(c) = g.1.take() {
                    c.cancel();
                }
            }
            let why = if quitting { "Loom quit" } else { "the project was paused" };
            self.set_handoff(slug, &tid, run.n, HandoffStatus::Interrupted, None, format!("The handoff to {} was interrupted because {why}. The thread is still on {}; nothing was switched.", run.to, run.from));
            self.drop_unsent_after_handoff(slug, &tid, &run.from);
        }
    }

    /// Messages accepted while a handoff was being prepared, when it did not happen.
    fn drop_unsent_after_handoff(&mut self, slug: &str, tid: &str, from: &str) {
        let unsent: Vec<u64> = self.rt(slug, tid).map(|rt| rt.outbox.drain(..).map(|(n, _)| n).collect()).unwrap_or_default();
        if unsent.is_empty() {
            return;
        }
        for m in &unsent {
            self.set_delivery(slug, tid, *m, Delivery::Failed);
        }
        self.tr_note(slug, tid, format!("The handoff did not finish, so the thread is still on {from}. The message{} written while it was being prepared {} not sent; send {} again if you still need {}.", if unsent.len() == 1 { "" } else { "s" }, if unsent.len() == 1 { "was" } else { "were" }, if unsent.len() == 1 { "it" } else { "them" }, if unsent.len() == 1 { "it" } else { "them" }));
    }

    /// At launch: a handoff still `preparing` was cut off by a crash or quit. The thread is on its
    /// old provider (the switch is the last step, after the packet is saved).
    pub(crate) fn recover_handoffs_items(&mut self, slug: &str, tid: &str, mut items: Vec<TranscriptItem>) -> Vec<TranscriptItem> {
        let Some((cut, from)) = items.iter().rev().find_map(|i| {
            if let Item::Handoff { status: HandoffStatus::Preparing, from, .. } = &i.body {
                Some((i.n, from.clone()))
            } else {
                None
            }
        }) else {
            return items;
        };
        let path = self.store.transcript_path(slug, tid);
        let mut unsent = 0;
        for i in items.iter_mut() {
            match &mut i.body {
                Item::Handoff { status, detail, from, to, .. } if i.n == cut => {
                    *status = HandoffStatus::Interrupted;
                    *detail = format!("Loom quit before the handoff to {to} finished. The thread is still on {from}; nothing was switched.");
                }
                Item::User { status: status @ Delivery::Pending, .. } if i.n > cut => {
                    *status = Delivery::Failed;
                    unsent += 1;
                }
                Item::User { .. }
                | Item::Assistant { .. }
                | Item::System { .. }
                | Item::Tool(_)
                | Item::Permission(_)
                | Item::Report(_)
                | Item::Handoff { .. }
                | Item::Local { .. }
                | Item::Unknown(_) => {}
            }
        }
        let unsaved = self.store.write_rows(&path, &items).is_err();
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(rt) = p.rt.get_mut(tid) {
                rt.items = items.clone();
                rt.file.unsaved = unsaved;
                rt.load_state = TranscriptLoad::Loaded;
                rt.outbox.clear();
            }
        if unsent > 0 {
            self.tr_note(slug, tid, format!("Loom quit while preparing the handoff, so the thread is still on {}. Loom did not send {} written during the handoff. Send them again if you still need them.", from, crate::words::plural(unsent, "message")));
            if let Some(rt) = self.projects.get(slug).and_then(|p| p.rt.get(tid))
                && rt.is_loaded()
            {
                return rt.items.clone();
            }
        }
        items
    }

    /// Dismiss an open card (a handoff suggestion, or any other card with a lifecycle).
    pub(crate) fn dismiss_card(&mut self, slug: &str, entry: u64) {
        let open = self.projects.get(slug).is_some_and(|p| p.conv.iter().any(|e| e.n == entry && e.body.card_status() == Some(CardStatus::Open)));
        if open {
            self.set_card(slug, entry, CardStatus::Dismissed);
        }
    }
}

// ---- Threads imported by an earlier Loom ----------------------------------------------------
// Loom no longer imports sessions, but the threads it already imported still load: they resume
// their own record, work in a folder Loom did not create, and a read-only one continues as a
// new thread.

/// The spawn of an imported thread while it is still on the imported session: continue that
/// record (pi resumes by file), and pass no name (Loom does not rename the user's session).
pub(crate) fn adjust_spec(t: &ThreadMeta, mut spec: loom_engine::SessionSpec) -> loom_engine::SessionSpec {
    if let Some(i) = t.imported.as_ref().filter(|i| i.provider == t.provider && i.session_id == t.native_session_id) {
        spec.name = String::new();
        if let Some(file) = &i.session_file {
            spec.start = SessionStart::File(PathBuf::from(file));
        }
    }
    spec
}

/// Why an imported thread has no file snapshots (it works in a folder Loom did not create).
pub(crate) fn no_snapshots(t: &ThreadMeta) -> Option<String> {
    t.imported.as_ref()?;
    Some(format!("This thread was imported and works in {}, which Loom did not create. Loom checkpoints its chat only: no file snapshots and no file revert, and Loom never creates, removes or cleans anything in that folder.", t.cwd))
}

impl Hub {
    /// Why a message cannot be sent to this thread (read-only), in words.
    pub(crate) fn import_refusal(&self, slug: &str, tid: &str) -> Option<String> {
        let t = self.projects.get(slug)?.threads.get(tid)?;
        if !t.read_only() {
            return None;
        }
        let why = match t.imported.as_ref().filter(|i| i.read_only) {
            Some(i) => format!("a read-only import ({})", i.note),
            None => format!("a thread that ran on the {} CLI, which Loom no longer runs", t.provider),
        };
        Some(format!("\"{}\" is {why}, so it cannot be sent messages. Use Continue as new thread.", clip(&t.title, 60)))
    }

    /// "Continue as new thread" on a read-only thread: the summary one-shot and packet of a
    /// handoff (Q1), delivered to a fresh ordinary thread instead of switching this one.
    pub(crate) fn continue_import(&mut self, slug: &str, tid: &str) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if !t.read_only() {
            return self.toast("Only a read-only thread continues as a new thread; this one resumes its own session.");
        }
        if self.handoff_preparing(slug, tid) {
            return self.toast("A new thread is already being prepared from this import.");
        }
        let to = "pi".to_owned();
        let usable = self.providers.contains_key(&to) && self.probes.iter().find(|p| p.provider == to).is_none_or(|p| p.usable());
        if !usable {
            return self.toast(format!("Not continued: {to} is not available."));
        }
        self.launch_handoff(slug, tid, &t, to, true);
    }

    /// The packet is ready: start the new thread with it on its first message.
    pub(crate) fn finish_continue_import(&mut self, slug: &str, tid: &str, n: u64, packet: &str, to: &str, author: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let from = t.imported.as_ref().map(|i| i.provider.clone()).unwrap_or_else(|| t.provider.clone());
        let prompt = format!("Continue the work of the imported {from} session \"{}\" from where it stopped. What it covered is in the handoff packet above.", t.title);
        let title = format!("{} (continued)", t.title);
        let new = self.start_thread(slug, NewThread { repo: t.repo(), kind: Some(ThreadKind::Code), provider: Some(to), seed: Some(packet), ..NewThread::new(&title, &prompt, ThreadOrigin::Import) });
        let Some(new) = new else {
            self.set_handoff(slug, tid, n, HandoffStatus::Failed, None, "The new thread could not be started; see the conversation for why.".into());
            return;
        };
        self.set_handoff(slug, tid, n, HandoffStatus::Done, Some(packet.to_owned()), format!("Continued as a new thread, {new}. {author}"));
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("continued as a new thread on {to}") });
    }

    /// A thread being created by `finish_continue_import` gets its packet before anything is sent.
    pub(crate) fn write_seed(&mut self, slug: &str, tid: &str, packet: &str) {
        let dir = self.store.thread_dir(slug, tid).join("handoffs");
        let _ = self.store.fs().create_dir_all(&dir);
        if self.store.write_atomic(&dir.join("001.md"), packet.as_bytes()).is_ok() {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.seed_packet = Some("001.md".into());
            }
            self.save_thread(slug, tid);
        }
    }
}

struct HandoffSwitch<'a> {
    n: u64,
    from: &'a str,
    to: &'a str,
    prev_model: &'a str,
    file: String,
    parked: bool,
    now: i64,
}

fn parse_handoff_summary_result(result: &Result<TurnEnd, String>) -> (Option<handoff::Summary>, String) {
    let parsed = match result {
        Ok(end) if end.reason == loom_engine::EndReason::Completed => handoff::parse_summary(end.structured.as_ref(), &end.final_text),
        _ => None,
    };
    let why_not = match result {
        Ok(end) if end.reason == loom_engine::EndReason::Completed => "its answer held no usable summary".to_owned(),
        Ok(end) => match &end.reason {
            loom_engine::EndReason::Error(e) => format!("the summary call failed ({})", clip(e, 120)),
            other @ (loom_engine::EndReason::Completed | loom_engine::EndReason::Interrupted | loom_engine::EndReason::UsageLimit { .. }) => {
                format!("the summary call ended early ({other:?})")
            }
        },
        Err(e) => format!("the summary call could not run ({})", clip(e, 120)),
    };
    (parsed, why_not)
}
