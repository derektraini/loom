//! The activity strip's model: one current truth per subject, in plain language.
//!
//! Subjects are "you" (what is waiting on you), the coordinator, and each thread with something
//! to say (working, queued, parked on a limit, just finished, just resumed). This module only
//! decides the words and the dither field's mode from `UiState`; `view::strip` draws it. Keeping
//! it pure is what lets the tests state the product rule directly: the strip never leaves the
//! user guessing, and it never shows a filler line.

use crate::dither::Mode;
use crate::state::UiState;
use loom_core::model::{ThreadMeta, ThreadState, clip};

/// How long an outcome sentence ("Coordinator sent … to a new thread") stays up, in seconds.
pub const OUTCOME_SECS: f64 = 7.0;
/// How long "finished" and "resumed" stay on a thread's chip.
pub const FINISHED_SECS: f64 = 6.0;
/// How long a named event ("Resumed after the limit reset") stays on a thread's chip.
pub const NOTE_SECS: f64 = 8.0;
/// How long the field holds its solid band for a completion before it dissolves.
pub const FINISHED_BAND_SECS: f64 = 1.1;
/// Past this long on one action the words say "Still working: …".
pub const LONG_WAIT_SECS: i64 = 10;
/// Past this long without any event from a worker the strip names the stall.
pub const STALL_SECS: i64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Good,
    Warn,
}

/// One thread's statement.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub slug: String,
    pub tid: String,
    pub title: String,
    /// What it is doing. When `whole` is set this is a full sentence that already names the thread.
    pub text: String,
    pub whole: bool,
    /// Elapsed time of the turn in flight, when there is one.
    pub elapsed: Option<String>,
    pub tone: Tone,
}

impl Chip {
    /// The chip read out as one line.
    pub fn sentence(&self) -> String {
        let mut s = if self.whole { self.text.clone() } else { format!("{}: {}", self.title, self.text) };
        if let Some(e) = &self.elapsed {
            s.push_str(&format!(" ({e})"));
        }
        s
    }
}

/// The pinned "waiting on you" segment.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub count: usize,
    /// "2 waiting on you: permission in Fix tests".
    pub text: String,
    pub slug: String,
    /// The thread to open, when the first item is a thread.
    pub tid: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub mode: Mode,
    pub waiting: Option<Waiting>,
    pub coordinator: Option<String>,
    pub chips: Vec<Chip>,
}

impl Model {
    pub fn quiet(&self) -> bool {
        self.waiting.is_none() && self.coordinator.is_none() && self.chips.is_empty()
    }

    /// Everything the strip says, in order, as text (the accessible label, and what tests read).
    pub fn sentences(&self) -> Vec<String> {
        if self.quiet() {
            return vec!["All quiet.".to_owned()];
        }
        let mut out = Vec::new();
        out.extend(self.waiting.iter().map(|w| w.text.clone()));
        out.extend(self.coordinator.iter().cloned());
        out.extend(self.chips.iter().map(Chip::sentence));
        out
    }
}

/// "12s", "1m 05s", "1h 02m".
pub fn elapsed(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// A countdown reads coarser than a stopwatch: "1h 30m", "45 min", "30s".
pub fn countdown(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..=59 => format!("{s}s"),
        s @ 60..=3599 => format!("{} min", (s + 59) / 60),
        s @ 3600..=86_399 => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
        s => format!("{}d {:02}h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// Why a thread is waiting on the user, as a noun: "permission", "question", "error"…
fn waiting_kind(t: &ThreadMeta) -> &'static str {
    let r = t.reason.as_str();
    if r.starts_with("Needs permission") {
        "permission"
    } else if r.starts_with("Error") {
        "error"
    } else if r.starts_with("Merge conflict") {
        "merge conflict"
    } else if t.limit_park.is_some() || r.starts_with("Usage limit") {
        "usage limit"
    } else {
        "question"
    }
}

/// A thread parked on a limit that Loom will resume by itself is not waiting on the user.
fn auto_parked(t: &ThreadMeta) -> bool {
    t.state == ThreadState::WaitingOnYou && t.limit_park.as_ref().is_some_and(|p| p.auto)
}

pub fn model(s: &UiState) -> Model {
    let now = s.now();
    let clock = s.clock;
    // The current project's subjects come first; other projects follow in sidebar order.
    let mut slugs: Vec<&str> = s.current.as_deref().into_iter().collect();
    slugs.extend(s.projects.iter().map(|p| p.slug.as_str()).filter(|sl| Some(*sl) != s.current.as_deref()));

    // ---- waiting on you --------------------------------------------------------------------
    let mut waiting_items: Vec<(String, Option<String>, String)> = Vec::new();
    for slug in &slugs {
        let Some(v) = s.views.get(*slug) else { continue };
        let mut ts: Vec<&ThreadMeta> = v.threads.iter().filter(|t| t.state == ThreadState::WaitingOnYou && !auto_parked(t)).collect();
        // A permission prompt holds a running turn, so it leads; then oldest first.
        ts.sort_by_key(|t| (waiting_kind(t) != "permission", t.updated));
        for t in ts {
            let what = if t.limit_park.is_some() { format!("usage limit in {} (resume it manually)", clip(&t.title, 40)) } else { format!("{} in {}", waiting_kind(t), clip(&t.title, 40)) };
            waiting_items.push(((*slug).to_owned(), Some(t.id.clone()), what));
        }
        for e in v.conv.iter().filter(|e| e.kind == "route_choice" && e.status == "open") {
            let _ = e;
            waiting_items.push(((*slug).to_owned(), None, "a routing choice in the conversation".to_owned()));
        }
    }
    let waiting = waiting_items.first().map(|(slug, tid, what)| Waiting { count: waiting_items.len(), text: format!("{} waiting on you: {what}", waiting_items.len()), slug: slug.clone(), tid: tid.clone() });

    // ---- the coordinator -------------------------------------------------------------------
    let mut coordinator = None;
    for slug in &slugs {
        let Some(v) = s.views.get(*slug) else { continue };
        let name = |text: &str| {
            if Some(*slug) == s.current.as_deref() {
                text.to_owned()
            } else {
                let project = s.projects.iter().find(|p| p.slug == *slug).map(|p| p.name.as_str()).unwrap_or(slug);
                format!("{text} ({project})")
            }
        };
        let said = if v.busy {
            Some(name(if v.stream.trim().is_empty() { "Coordinator is thinking…" } else { "Coordinator is replying…" }))
        } else if let Some((text, _)) = v.outcome.as_ref().filter(|(_, until)| *until > clock) {
            Some(name(text))
        } else {
            let n = v.threads.iter().filter(|t| t.state == ThreadState::Working && t.origin == "coordinator").count();
            (n > 0 && Some(*slug) == s.current.as_deref()).then(|| format!("Coordinator is waiting on {n} thread{}", if n == 1 { "" } else { "s" }))
        };
        if said.is_some() {
            coordinator = said;
            break;
        }
    }
    let thinking = slugs.iter().any(|sl| s.views.get(*sl).is_some_and(|v| v.busy));

    // ---- threads ---------------------------------------------------------------------------
    let mut chips = Vec::new();
    let (mut tools, mut thread_thinking) = (0u32, false);
    let mut parked_frac: Option<f32> = None;
    for slug in &slugs {
        let Some(v) = s.views.get(*slug) else { continue };
        let chip = |t: &ThreadMeta, text: String, whole: bool, elapsed: Option<String>, tone: Tone| Chip { slug: (*slug).to_owned(), tid: t.id.clone(), title: clip(&t.title, 36), text, whole, elapsed, tone };
        let mut ts: Vec<&ThreadMeta> = v.threads.iter().collect();
        ts.sort_by(|a, b| a.id.cmp(&b.id));
        for t in ts {
            let act = v.activity.iter().find(|a| a.tid == t.id);
            let fresh = |until: f64| until > clock;
            if let Some(n) = s.notes.iter().find(|n| n.slug == *slug && n.tid == t.id && fresh(n.until)) {
                // A named event (finished, resumed) is this thread's one truth while it is fresh.
                let text = if n.whole { format!("{} {}", clip(&t.title, 36), n.text) } else { n.text.clone() };
                chips.push(chip(t, text, n.whole, None, n.tone));
                continue;
            }
            match t.state {
                ThreadState::Working => {
                    let Some(a) = act else {
                        chips.push(chip(t, "starting".into(), false, None, Tone::Normal));
                        thread_thinking = true;
                        continue;
                    };
                    let silent = now - a.last_event;
                    if silent >= STALL_SECS {
                        chips.push(chip(t, format!("No events from {} for {} min", clip(&t.title, 36), silent / 60), true, Some(elapsed(now - a.turn_started)), Tone::Warn));
                        continue;
                    }
                    let running_tool = !matches!(a.action.as_str(), loom_core::activity::STARTING | loom_core::activity::THINKING | loom_core::activity::WRITING);
                    if running_tool {
                        tools += 1;
                    } else {
                        thread_thinking = true;
                    }
                    let mut text = if now - a.action_since >= LONG_WAIT_SECS { format!("Still working: {}", a.action) } else { a.action.clone() };
                    if a.queued > 0 {
                        text.push_str(&format!(" · {} queued", a.queued));
                    }
                    chips.push(chip(t, text, false, Some(elapsed(now - a.turn_started)), Tone::Normal));
                }
                ThreadState::Queued => chips.push(chip(t, "queued".into(), false, None, Tone::Muted)),
                ThreadState::WaitingOnYou if auto_parked(t) => {
                    let p = t.limit_park.as_ref().unwrap();
                    let resets = p.resets_at.unwrap_or(now);
                    let span = (resets - p.since).max(1) as f32;
                    let frac = ((now - p.since) as f32 / span).clamp(0.0, 1.0);
                    parked_frac = Some(parked_frac.map_or(frac, |f: f32| f.max(frac)));
                    let left = resets - now;
                    let when = if left > 0 { format!("parked on the usage limit, resumes in {}", countdown(left)) } else { "parked on the usage limit, resuming now".to_owned() };
                    chips.push(chip(t, when, false, None, Tone::Muted));
                }
                _ => {}
            }
        }
    }

    // ---- the field -------------------------------------------------------------------------
    // A fixture scene has no clock to speak of: it holds the completion's band so it can be seen.
    let finishing = s.notes.iter().any(|n| n.finished && (s.fixture || (clock - n.at < FINISHED_BAND_SECS && clock >= n.at)));
    let mode = if waiting.is_some() {
        Mode::Waiting
    } else if finishing {
        Mode::Finished
    } else if tools > 0 {
        Mode::Tool { active: tools }
    } else if thinking || thread_thinking {
        Mode::Thinking
    } else if let Some(frac) = parked_frac {
        Mode::Parked { frac }
    } else {
        Mode::Quiet
    };
    Model { mode, waiting, coordinator, chips }
}

/// What a screen reader hears for the field itself.
pub fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Quiet => "Activity: quiet",
        Mode::Thinking => "Activity: thinking",
        Mode::Tool { .. } => "Activity: running tools",
        Mode::Waiting => "Activity: waiting on you",
        Mode::Parked { .. } => "Activity: parked on a usage limit",
        Mode::Finished => "Activity: finished",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ProjectView, StripNote};
    use loom_core::activity::ThreadActivity;
    use loom_core::model::LimitPark;

    fn state() -> UiState {
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        // Start from a quiet project: every thread idle.
        for t in &mut s.view_mut().unwrap().threads {
            t.state = ThreadState::Idle;
            t.reason.clear();
        }
        s
    }

    fn v(s: &mut UiState) -> &mut ProjectView {
        s.view_mut().unwrap()
    }

    fn act(tid: &str, action: &str, started: i64, since: i64, last: i64) -> ThreadActivity {
        ThreadActivity { tid: tid.into(), action: action.into(), action_since: since, turn_started: started, last_event: last, queued: 0 }
    }

    #[test]
    fn idle_says_all_quiet() {
        let s = state();
        let m = model(&s);
        assert!(m.quiet());
        assert_eq!(m.sentences(), ["All quiet."]);
        assert_eq!(m.mode, Mode::Quiet);
    }

    #[test]
    fn the_coordinator_is_named_while_thinking_and_its_outcomes_are_sentences() {
        let mut s = state();
        v(&mut s).busy = true;
        assert_eq!(model(&s).sentences(), ["Coordinator is thinking…"]);
        assert_eq!(model(&s).mode, Mode::Thinking);
        v(&mut s).stream = "Sure".into();
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator is replying…"));

        v(&mut s).busy = false;
        s.clock = 10.0;
        v(&mut s).outcome = Some(("Coordinator sent 'Fix the tests' to a new thread".into(), 10.0 + OUTCOME_SECS));
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator sent 'Fix the tests' to a new thread"));
        s.clock = 10.0 + OUTCOME_SECS + 0.1;
        assert_eq!(model(&s).coordinator, None, "an outcome is a moment, not a standing claim");

        let now = s.now();
        for id in ["t-0001", "t-0002"] {
            v(&mut s).threads.iter_mut().find(|t| t.id == id).unwrap().state = ThreadState::Working;
            v(&mut s).activity.push(act(id, "thinking", now - 5, now - 1, now));
        }
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator is waiting on 2 threads"));
    }

    #[test]
    fn a_running_thread_names_its_real_tool_event_and_elapsed_time() {
        let mut s = state();
        let now = s.now();
        v(&mut s).threads.iter_mut().find(|t| t.id == "t-0002").unwrap().state = ThreadState::Working;
        v(&mut s).activity = vec![act("t-0002", "running cargo test", now - 72, now - 3, now)];
        let m = model(&s);
        assert_eq!(m.chips.len(), 1);
        assert_eq!(m.chips[0].text, "running cargo test");
        assert_eq!(m.chips[0].elapsed.as_deref(), Some("1m 12s"));
        assert_eq!(m.mode, Mode::Tool { active: 1 });
        assert!(m.chips[0].sentence().starts_with("Add Apple Pay button to cart: running cargo test"));

        // Past ten seconds the words stay specific to the tool: no filler line.
        v(&mut s).activity = vec![act("t-0002", "running the test suite", now - 72, now - 25, now)];
        assert_eq!(model(&s).chips[0].text, "Still working: running the test suite");

        // Thinking, not a tool: the field travels its slow wave instead.
        v(&mut s).activity = vec![act("t-0002", "thinking", now - 72, now - 2, now)];
        assert_eq!(model(&s).mode, Mode::Thinking);
    }

    #[test]
    fn queued_work_says_queued() {
        let mut s = state();
        v(&mut s).threads.iter_mut().find(|t| t.id == "t-0004").unwrap().state = ThreadState::Queued;
        let m = model(&s);
        assert_eq!(m.chips[0].text, "queued");
        assert_eq!(m.mode, Mode::Quiet, "queued work is not activity");
    }

    #[test]
    fn waiting_on_you_is_pinned_counted_and_freezes_the_field() {
        let mut s = state();
        let now = s.now();
        {
            let v = v(&mut s);
            let t = v.threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
            t.state = ThreadState::WaitingOnYou;
            t.reason = "Needs permission: Bash".into();
            t.title = "Fix tests".into();
            t.updated = now - 50;
            let t = v.threads.iter_mut().find(|t| t.id == "t-0003").unwrap();
            t.state = ThreadState::WaitingOnYou;
            t.reason = "Which locale list should I use?".into();
            t.updated = now - 10;
            // Other work is still running: waiting on you wins the field.
            v.threads.iter_mut().find(|t| t.id == "t-0002").unwrap().state = ThreadState::Working;
            v.activity = vec![act("t-0002", "running cargo test", now - 5, now - 3, now)];
        }
        let m = model(&s);
        let w = m.waiting.clone().unwrap();
        assert_eq!(w.count, 2);
        assert_eq!(w.text, "2 waiting on you: permission in Fix tests");
        assert_eq!(w.tid.as_deref(), Some("t-0001"));
        assert_eq!(m.mode, Mode::Waiting);
        assert_eq!(m.sentences()[0], w.text, "the waiting segment is first");
    }

    #[test]
    fn a_stall_is_named_not_spun() {
        let mut s = state();
        let now = s.now();
        {
            let v = v(&mut s);
            let t = v.threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
            t.state = ThreadState::Working;
            t.title = "Fix tests".into();
            v.activity = vec![act("t-0002", "running cargo test", now - 400, now - 300, now - 130)];
        }
        let m = model(&s);
        assert_eq!(m.chips[0].sentence(), "No events from Fix tests for 2 min (6m 40s)");
        assert_eq!(m.chips[0].tone, Tone::Warn);
        assert_eq!(m.mode, Mode::Quiet, "a stalled worker is not shown as active");
    }

    #[test]
    fn a_limit_park_is_a_countdown_and_a_manual_park_waits_on_you() {
        let mut s = state();
        let now = s.now();
        {
            let t = v(&mut s).threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
            t.state = ThreadState::WaitingOnYou;
            t.reason = "Usage limit reached".into();
            t.limit_park = Some(LimitPark { since: now - 1800, resets_at: Some(now + 5400), auto: true });
        }
        let m = model(&s);
        assert!(m.waiting.is_none(), "Loom resumes this one itself");
        assert_eq!(m.chips[0].text, "parked on the usage limit, resumes in 1h 30m");
        assert_eq!(m.mode, Mode::Parked { frac: 0.25 });

        v(&mut s).threads.iter_mut().find(|t| t.id == "t-0002").unwrap().limit_park = Some(LimitPark { since: now - 60, resets_at: None, auto: false });
        let m = model(&s);
        assert_eq!(m.waiting.unwrap().text, "1 waiting on you: usage limit in Add Apple Pay button to cart (resume it manually)");
        assert_eq!(m.mode, Mode::Waiting);
    }

    #[test]
    fn finishing_holds_a_band_then_the_chip_stays_a_few_seconds() {
        let mut s = state();
        // A live window, not a fixture: fixtures hold the band so a capture can show it.
        s.fixture = false;
        s.clock = 100.0;
        s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "finished: ready for review".into(), tone: Tone::Good, finished: true, whole: false, at: 100.0, until: 100.0 + FINISHED_SECS });
        let m = model(&s);
        assert_eq!(m.mode, Mode::Finished);
        assert_eq!(m.chips[0].sentence(), "Fix flaky checkout total test: finished: ready for review");
        s.clock = 100.0 + FINISHED_BAND_SECS + 0.1;
        assert_eq!(model(&s).mode, Mode::Quiet, "the band is one beat, then it dissolves");
        assert_eq!(model(&s).chips.len(), 1, "the words outlast the band");
        s.clock = 100.0 + FINISHED_SECS + 0.1;
        assert!(model(&s).quiet());
    }

    #[test]
    fn elapsed_time_reads_naturally() {
        assert_eq!(elapsed(7), "7s");
        assert_eq!(elapsed(65), "1m 05s");
        assert_eq!(elapsed(3725), "1h 02m");
        assert_eq!(elapsed(-4), "0s");
    }
}
