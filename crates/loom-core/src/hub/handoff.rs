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

/// A handoff whose summary is being written.
pub(crate) struct HandoffRun {
    /// The transcript item that records it (the fence for the one-shot's answer).
    pub n: u64,
    pub from: String,
    pub to: String,
    /// The model the summary one-shot runs on (recorded on its usage row).
    pub model: String,
    /// The one-shot's cancel handle, set from the worker thread as soon as the process exists;
    /// `true` once cancelled (a handle that arrives later is cancelled on arrival).
    pub cancel: Arc<Mutex<(bool, Option<Arc<dyn Cancel>>)>>,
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
        let Some(t) = p.threads.get(tid) else { return Some(format!("Thread {tid} not found.")) };
        if t.archived {
            return Some("This thread is archived. Reopen it before handing it off.".into());
        }
        if t.imported.as_ref().is_some_and(|i| i.read_only) {
            return Some("This is a read-only import. Continue it as a new thread instead.".into());
        }
        if p.handoffs.contains_key(tid) {
            return Some(format!("A handoff of \"{}\" is already being prepared.", clip(&t.title, 60)));
        }
        let busy = p.live.get(tid).is_some_and(|l| l.holds_slot()) || matches!(t.state, ThreadState::Working | ThreadState::Landing);
        if busy {
            return Some(format!("\"{}\" is working. Stop it or wait for the turn to end, then hand it off.", clip(&t.title, 60)));
        }
        if t.provider == to {
            return Some(format!("\"{}\" is already on {to}.", clip(&t.title, 60)));
        }
        if !self.providers.contains_key(to) {
            return Some(format!("{to} is not available, so the thread cannot continue there."));
        }
        if let Some(probe) = self.probes.iter().find(|pr| pr.provider == to).filter(|pr| !pr.usable()) {
            let why = if probe.problems.is_empty() { "not found".to_owned() } else { probe.problems.join("; ") };
            return Some(format!("{to} is not available ({why}), so the thread cannot continue there."));
        }
        None
    }

    fn handoff_target(&self, current: &str) -> &'static str {
        handoff::preferred_target(current, |id| {
            self.providers.contains_key(id) && self.probes.iter().find(|p| p.provider == id).is_none_or(|p| p.usable())
        }).unwrap_or_else(|| handoff::other_provider(current))
    }

    /// The user asked a thread to continue on the other provider (`to: None`) or on `to`.
    pub(crate) fn start_handoff(&mut self, slug: &str, tid: &str, to: Option<String>) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            self.toast(format!("Thread {tid} not found."));
            return;
        };
        let to = to.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| self.handoff_target(&t.provider).to_owned());
        if let Some(why) = self.handoff_refusal(slug, tid, &to) {
            self.toast(format!("Not handed off. {why}"));
            return;
        }
        self.launch_handoff(slug, tid, &t, to, false);
    }

    /// Persist the handoff item, then run the summary one-shot on `to`. With `continue_as_new`
    /// the packet seeds a fresh thread instead of switching this one (Q3's read-only imports).
    pub(crate) fn launch_handoff(&mut self, slug: &str, tid: &str, t: &ThreadMeta, to: String, continue_as_new: bool) {
        let Some(provider) = self.providers.get(&to).cloned() else { return };
        let from = t.provider.clone();
        // 1. Persist first: the event is in the thread before anything runs.
        let n = self.tr_push(slug, tid, "handoff", String::new(), |i| {
            i.status = "preparing".into();
            i.id = from.clone();
            i.tool = to.clone();
            if continue_as_new {
                i.detail = "new thread".into();
            }
        });
        // 2. One stripped one-shot on the receiving provider writes the summary.
        let dir = self.store.thread_dir(slug, tid);
        let handoffs = dir.join("handoffs");
        let _ = std::fs::create_dir_all(&handoffs);
        let system_file = handoffs.join("summary-system.md");
        if let Err(e) = store::write_atomic(&system_file, handoff::SUMMARY_SYSTEM.as_bytes()) {
            self.handoff_failed(slug, tid, n, &format!("could not prepare the summary ({e})"));
            return;
        }
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        let structured = provider.caps().structured_output;
        let model = self.handoff_model(slug, &to, &t.model);
        let spec = loom_engine::Oneshot {
            cwd: dir.clone(),
            prompt: handoff::summary_prompt(&t.title, &items, structured),
            system_prompt_file: Some(system_file),
            json_schema: structured.then(|| handoff::SUMMARY_SCHEMA.to_owned()),
            model: model.clone(),
            effort: "low".into(),
            tools: Vec::new(),
            env: vec![("LOOM_ROLE".into(), "handoff".into()), ("LOOM_PROJECT".into(), slug.to_owned()), ("LOOM_THREAD_ID".into(), tid.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let cancel: Arc<Mutex<(bool, Option<Arc<dyn Cancel>>)>> = Arc::new(Mutex::new((false, None)));
        if let Some(p) = self.projects.get_mut(slug) {
            p.handoffs.insert(tid.to_owned(), HandoffRun { n, from: from.clone(), to: to.clone(), model, cancel: cancel.clone(), continue_as_new });
        }
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("preparing the handoff to {to}") });
        let tx = self.tx.clone();
        let (s, th) = (slug.to_owned(), tid.to_owned());
        std::thread::Builder::new()
            .name(format!("loom-handoff-{tid}"))
            .spawn(move || {
                let mut on_spawn = |c: Arc<dyn Cancel>| {
                    let mut g = cancel.lock().unwrap();
                    if g.0 {
                        c.cancel();
                    }
                    g.1 = Some(c);
                };
                let result = provider.oneshot(&spec, &mut |_| {}, &mut on_spawn).map_err(|e| format!("{e:#}"));
                let _ = tx.send(HubMsg::HandoffSummary { slug: s, tid: th, n, result });
            })
            .expect("spawn handoff");
    }

    /// The model the receiving provider runs: the thread's own, translated; failing that, the
    /// project's thread model when the project already uses that provider, else its default.
    pub(super) fn handoff_model(&self, slug: &str, to: &str, current: &str) -> String {
        let default = if to == "codex" { "" } else { "opus" };
        let fallback = self.projects.get(slug).filter(|p| p.meta.threads.provider == to).map_or(default, |p| p.meta.threads.model.as_str());
        handoff::model_for(to, current, &handoff::model_for(to, fallback, default))
    }

    fn handoff_failed(&mut self, slug: &str, tid: &str, n: u64, why: &str) {
        if let Some(p) = self.projects.get_mut(slug) {
            p.handoffs.remove(tid);
        }
        let from = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.provider.clone()).unwrap_or_default();
        self.tr_update(slug, tid, |i| i.n == n, |i| {
            i.status = "failed".into();
            i.detail = format!("The handoff did not happen: {why}. The thread is still on {from}.");
        });
        self.toast(format!("The handoff did not happen: {why}."));
        self.dispatch_held_after_handoff(slug, tid);
    }

    /// The summary one-shot answered (or failed): build the packet and switch the thread.
    pub(crate) fn on_handoff_summary(&mut self, slug: &str, tid: &str, n: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        // Fenced: a cancelled handoff (pause, quit) is gone from the table, and its answer is dropped.
        if !self.projects.get(slug).and_then(|p| p.handoffs.get(tid)).is_some_and(|r| r.n == n) {
            return;
        }
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.handoffs.remove(tid)) else { return };
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let (from, to) = (run.from.clone(), run.to.clone());
        // The one-shot is a fresh native session: its reported cost is this call's cost.
        if let Ok(end) = &result {
            let row = crate::usage::row(now, "thread", Some(tid), &to, &run.model, &end.usage, end.usage.cost_total_usd);
            let _ = self.store.append_usage(slug, &row);
            self.emit_usage(slug);
        }
        let parsed = match &result {
            Ok(end) if end.reason == loom_engine::EndReason::Completed => handoff::parse_summary(end.structured.as_ref(), &end.final_text),
            _ => None,
        };
        let why_not = match &result {
            Ok(end) if end.reason == loom_engine::EndReason::Completed => "its answer held no usable summary".to_owned(),
            Ok(end) => match &end.reason {
                loom_engine::EndReason::Error(e) => format!("the summary call failed ({})", clip(e, 120)),
                other => format!("the summary call ended early ({other:?})"),
            },
            Err(e) => format!("the summary call could not run ({})", clip(e, 120)),
        };
        let items: Vec<TranscriptItem> = self.rt(slug, tid).map(|rt| rt.items.iter().filter(|i| i.n < n).cloned().collect()).unwrap_or_default();
        let generated = parsed.is_some();
        let summary = parsed.unwrap_or_else(|| handoff::mechanical_summary(&items, &t.last_report));
        let instructions = self.store.instructions(slug);
        let packet = handoff::packet(&PacketParts { from: &from, to: &to, title: &t.title, instructions: &instructions, summary: &summary, generated, items: &items });
        let dir = self.store.thread_dir(slug, tid).join("handoffs");
        let k = std::fs::read_dir(&dir).map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".md") && e.file_name().to_string_lossy().chars().next().is_some_and(|c| c.is_ascii_digit())).count()).unwrap_or(0) + 1;
        let file = format!("{k:03}.md");
        if let Err(e) = store::write_atomic(&dir.join(&file), packet.as_bytes()) {
            self.handoff_failed(slug, tid, n, &format!("the packet could not be saved ({e})"));
            return;
        }
        if run.continue_as_new {
            let author = if generated { handoff::Author::Written { by: to.clone(), model: run.model.clone() } } else { handoff::Author::Assembled { why: why_not.to_string(), source: "the imported transcript".into() } }.sentence();
            self.finish_continue_import(slug, tid, n, &packet, &to, &author);
            return;
        }
        // The pending turn of a parked thread: the last request the parked provider took.
        let parked = t.state == ThreadState::WaitingOnYou && (t.limit_park.is_some() || t.limit_resets_at.is_some() || t.reason.starts_with("Usage limit"));
        let pending = parked.then(|| items.iter().rev().find(|i| i.kind == "user" && matches!(i.status.as_str(), "sent" | "uncertain") && !i.text.starts_with(RESUME_NUDGE)).map(|i| i.text.clone())).flatten();

        // Switch. The old provider's idle process belongs to the segment being left.
        self.close_session(slug, tid);
        let model = self.handoff_model(slug, &to, &t.model);
        let _ = std::fs::remove_file(self.store.thread_dir(slug, tid).join("brief.md"));
        if let Some(tm) = self.thread_mut(slug, tid) {
            if tm.segments.is_empty() {
                tm.segments.push(Segment { provider: from.clone(), native_session_id: tm.native_session_id.clone(), since: tm.created, since_turn: 0, since_n: 0 });
            }
            let session = uuid::Uuid::new_v4().to_string();
            tm.segments.push(Segment { provider: to.clone(), native_session_id: session.clone(), since: now, since_turn: tm.turns, since_n: n });
            tm.provider = to.clone();
            tm.native_session_id = session;
            tm.started = false;
            tm.cost_checkpoint_usd = 0.0;
            tm.model = model;
            tm.effort = handoff::effort_for(&to, &tm.effort);
            tm.limit_park = None;
            tm.limit_resets_at = None;
            tm.limit_continued = false;
            tm.reseed = false;
            tm.seed_packet = Some(file.clone());
            tm.updated = now;
            // A park's reason no longer applies: the thread waits for its next message.
            if parked {
                tm.state = ThreadState::Idle;
                tm.reason = String::new();
            }
        }
        self.save_thread(slug, tid);
        let author = if generated { handoff::Author::Written { by: to.clone(), model: run.model.clone() } } else { handoff::Author::Assembled { why: why_not.to_string(), source: "the thread record".into() } }.sentence();
        self.tr_update(slug, tid, |i| i.n == n, |i| {
            i.status = "done".into();
            i.text = packet;
            i.detail = author;
        });
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("handed off from {from} to {to}") });
        // A suggestion card for this thread has been acted on.
        let cards: Vec<u64> = self.projects.get(slug).map(|p| p.conv.iter().filter(|e| e.kind == "handoff_suggestion" && e.status == "open" && e.thread.as_deref() == Some(tid)).map(|e| e.n).collect()).unwrap_or_default();
        for c in cards {
            self.conv_update(slug, c, |e| e.status = "done".into());
        }
        self.emit_threads(slug);
        // The interrupted turn runs on the new provider, carried by one app-written message. It
        // goes before anything written while the handoff was being prepared.
        if let Some(request) = pending {
            let text = continuation_text(&from, &request);
            let m = self.tr_push(slug, tid, "user", text.clone(), |i| i.status = "pending".into());
            if let Some(rt) = self.rt(slug, tid) {
                rt.outbox.push_front((m, text));
            }
        }
        self.dispatch_held_after_handoff(slug, tid);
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
                let mut g = run.cancel.lock().unwrap();
                g.0 = true;
                if let Some(c) = g.1.take() {
                    c.cancel();
                }
            }
            let why = if quitting { "Loom quit" } else { "the project was paused" };
            self.tr_update(slug, &tid, |i| i.n == run.n, |i| {
                i.status = "interrupted".into();
                i.detail = format!("The handoff to {} was interrupted because {why}. The thread is still on {}; nothing was switched.", run.to, run.from);
            });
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
            self.tr_update(slug, tid, |i| i.n == *m, |i| i.status = "failed".into());
        }
        self.tr_push(slug, tid, "system", format!("The handoff did not finish, so the thread is still on {from}. The message{} written while it was being prepared {} not sent; send {} again if you still need {}.", if unsent.len() == 1 { "" } else { "s" }, if unsent.len() == 1 { "was" } else { "were" }, if unsent.len() == 1 { "it" } else { "them" }, if unsent.len() == 1 { "it" } else { "them" }), |_| {});
    }

    /// At launch: a handoff still `preparing` was cut off by a crash or quit. The thread is on its
    /// old provider (the switch is the last step, after the packet is saved).
    pub(crate) fn recover_handoffs(&mut self, slug: &str, tid: &str) {
        let items = self.store.transcript(slug, tid);
        let Some(cut) = items.iter().rev().find(|i| i.kind == "handoff" && i.status == "preparing").cloned() else { return };
        let path = self.store.transcript_path(slug, tid);
        let mut items = items;
        let mut unsent = 0;
        for i in items.iter_mut() {
            if i.n == cut.n {
                i.status = "interrupted".into();
                i.detail = format!("Loom quit before the handoff to {} finished. The thread is still on {}; nothing was switched.", cut.tool, cut.id);
            } else if i.n > cut.n && i.kind == "user" && i.status == "pending" {
                i.status = "failed".into();
                unsent += 1;
            }
        }
        let _ = store::write_jsonl(&path, &items);
        if let Some(p) = self.projects.get_mut(slug) {
            if let Some(rt) = p.rt.get_mut(tid) {
                rt.items = items;
                rt.loaded = true;
                rt.outbox.clear();
            }
        }
        if unsent > 0 {
            self.tr_push(slug, tid, "system", format!("Loom quit while preparing the handoff, so the thread is still on {}. {unsent} message(s) written meanwhile were not sent; send them again if you still need them.", cut.id), |_| {});
        }
    }

    /// The coordinator proposed a handoff: only ever a card the user acts on.
    pub(crate) fn suggest_handoff(&mut self, slug: &str, thread: &str, reason: Option<&str>) -> String {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(thread)).cloned() else { return "unknown thread".into() };
        let to = self.handoff_target(&t.provider);
        let usable = self.providers.contains_key(to) && self.probes.iter().find(|p| p.provider == to).is_none_or(|p| p.usable());
        if !usable {
            self.note(slug, format!("The coordinator suggested continuing \"{}\" on {to}, but {to} is not available here.", clip(&t.title, 60)));
            return format!("{to} is not available");
        }
        let open = self.projects.get(slug).is_some_and(|p| p.conv.iter().any(|e| e.kind == "handoff_suggestion" && e.status == "open" && e.thread.as_deref() == Some(thread)));
        if open {
            return "a suggestion for this thread is already open".into();
        }
        let text = reason.map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("{to} could continue this thread."));
        let th = thread.to_owned();
        self.conv_push(slug, "handoff_suggestion", text, |e| {
            e.thread = Some(th);
            e.status = "open".into();
        });
        format!("suggested continuing {thread} on {to}")
    }

    /// Dismiss an open card (a handoff suggestion, or any other card with a lifecycle).
    pub(crate) fn dismiss_card(&mut self, slug: &str, entry: u64) {
        let open = self.projects.get(slug).is_some_and(|p| p.conv.iter().any(|e| e.n == entry && e.status == "open"));
        if open {
            self.conv_update(slug, entry, |e| e.status = "dismissed".into());
        }
    }
}
