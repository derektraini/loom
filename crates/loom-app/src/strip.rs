//! The activity strip's model: one current truth per subject, in plain language.
//!
//! Subjects are "you" (what is waiting on you), the coordinator, and each thread with something
//! to say (working, queued, parked on a limit, just finished, just resumed). This module only
//! decides the words and the dither field's mode from `UiState`; `view::strip` draws it. Keeping
//! it pure is what lets the tests state the product rule directly: the strip never leaves the
//! user guessing, and it never shows a filler line.

use crate::dither::Mode;
use crate::state::UiState;
use loom_core::model::{ThreadMeta, ThreadState};
use loom_core::words;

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

/// Where a segment stands when the strip runs out of room: earlier ranks are kept, later ones
/// drop first. Waiting on you is never dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Waiting,
    /// Parked on a usage limit that Loom resumes by itself.
    Parked,
    /// A working thread that has gone silent: named before the ones that are moving.
    Stalled,
    /// Working, and the fresh named moments (finished, resumed, handed off).
    Working,
    Coordinator,
    Queued,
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
    pub rank: Rank,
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
    /// Thread chips, already in priority order (parked, stalled, working, queued).
    pub chips: Vec<Chip>,
}

/// One thing the strip says, as drawn: a pinned waiting segment, the coordinator's sentence, or
/// a thread's chip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment<'a> {
    Waiting(&'a Waiting),
    Coordinator(&'a str),
    Chip(&'a Chip),
}

impl Segment<'_> {
    pub fn rank(&self) -> Rank {
        match self {
            Segment::Waiting(_) => Rank::Waiting,
            Segment::Coordinator(_) => Rank::Coordinator,
            Segment::Chip(c) => c.rank,
        }
    }

    pub fn sentence(&self) -> String {
        match self {
            Segment::Waiting(w) => w.text.clone(),
            Segment::Coordinator(c) => (*c).to_owned(),
            Segment::Chip(c) => c.sentence(),
        }
    }
}

impl Model {
    pub fn quiet(&self) -> bool {
        self.waiting.is_none() && self.coordinator.is_none() && self.chips.is_empty()
    }

    /// Every segment in priority order: waiting on you, parked, working (a stall first), the
    /// coordinator, queued. The strip draws them in this order, so what drops is the tail.
    pub fn segments(&self) -> Vec<Segment<'_>> {
        let mut out: Vec<Segment> = self.waiting.iter().map(Segment::Waiting).collect();
        out.extend(self.chips.iter().map(Segment::Chip));
        out.extend(self.coordinator.as_deref().map(Segment::Coordinator));
        // Stable: within a rank the model's own order (current project first, then by id) holds.
        out.sort_by_key(Segment::rank);
        out
    }

    /// Everything the strip says, in order, as text (the accessible label, and what tests read).
    pub fn sentences(&self) -> Vec<String> {
        if self.quiet() {
            return vec!["All quiet.".to_owned()];
        }
        self.segments().iter().map(Segment::sentence).collect()
    }
}

/// What fits on the strip: the first `keep` segments (in priority order) and one summary
/// segment for the `more` that were dropped. `squeeze` is set only when the first segment
/// cannot fit by itself: the width it gets, to end-truncate its thread title within.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub keep: usize,
    pub more: usize,
    pub squeeze: Option<f32>,
}

/// The strip's priority fit. `widths` are the measured widths of the segments in priority
/// order, `gap` the space between two segments, `more_width(n)` the width of the "+n more"
/// summary. Whole segments are kept in order until the next would not fit (with the summary
/// beside it); everything after is replaced by the summary. The first segment is always kept
/// (waiting on you is always first when it exists, so it never drops).
pub fn fit(widths: &[f32], budget: f32, gap: f32, more_width: impl Fn(usize) -> f32) -> Fit {
    let n = widths.len();
    let span = |k: usize| widths[..k].iter().sum::<f32>() + gap * k.saturating_sub(1) as f32;
    if n == 0 || span(n) <= budget {
        return Fit { keep: n, more: 0, squeeze: None };
    }
    let mut keep = 0;
    while keep < n - 1 && span(keep + 1) + gap + more_width(n - keep - 1) <= budget {
        keep += 1;
    }
    if keep > 0 {
        return Fit { keep, more: n - keep, squeeze: None };
    }
    // Not even the first segment fits beside the summary: it stays, cut to the room there is.
    let more = n - 1;
    let room = if more > 0 { budget - gap - more_width(more) } else { budget };
    Fit { keep: 1, more, squeeze: Some(room.max(0.0)) }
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
    if t.state == ThreadState::Failed {
        "failure"
    } else if r.starts_with("Needs permission") {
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
        let mut ts: Vec<&ThreadMeta> = v.threads.iter().filter(|t| matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Failed) && !auto_parked(t)).collect();
        // A permission prompt holds a running turn, so it leads; then oldest first.
        ts.sort_by_key(|t| (waiting_kind(t) != "permission", t.updated));
        for t in ts {
            let what = if t.limit_park.is_some() { format!("usage limit in {} (resume it manually)", t.title) } else { format!("{} in {}", waiting_kind(t), t.title) };
            waiting_items.push(((*slug).to_owned(), Some(t.id.clone()), what));
        }
        for e in v.conv.iter().filter(|e| e.kind == "route_choice" && e.status == "open") {
            let _ = e;
            waiting_items.push(((*slug).to_owned(), None, "a routing choice in the conversation".to_owned()));
        }
    }
    let waiting = waiting_items.first().map(|(slug, tid, what)| Waiting { count: waiting_items.len(), text: format!("{} waiting on you: {what}", words::number(waiting_items.len())), slug: slug.clone(), tid: tid.clone() });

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
            (n > 0 && Some(*slug) == s.current.as_deref()).then(|| format!("Coordinator is waiting on {}", words::plural(n, "thread")))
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
        let chip = |t: &ThreadMeta, text: String, whole: bool, elapsed: Option<String>, tone: Tone, rank: Rank| Chip { slug: (*slug).to_owned(), tid: t.id.clone(), title: t.title.clone(), text, whole, elapsed, tone, rank };
        let mut ts: Vec<&ThreadMeta> = v.threads.iter().collect();
        ts.sort_by(|a, b| a.id.cmp(&b.id));
        for t in ts {
            let act = v.activity.iter().find(|a| a.tid == t.id);
            let fresh = |until: f64| until > clock;
            if let Some(n) = s.notes.iter().find(|n| n.slug == *slug && n.tid == t.id && fresh(n.until)) {
                // A named event (finished, resumed) is this thread's one truth while it is fresh.
                let text = if n.whole { format!("{} {}", t.title, n.text) } else { n.text.clone() };
                chips.push(chip(t, text, n.whole, None, n.tone, Rank::Working));
                continue;
            }
            match t.state {
                ThreadState::Working => {
                    let Some(a) = act else {
                        chips.push(chip(t, "starting".into(), false, None, Tone::Normal, Rank::Working));
                        thread_thinking = true;
                        continue;
                    };
                    let silent = now - a.last_event;
                    if silent >= STALL_SECS {
                        chips.push(chip(t, format!("No events from {} for {} min", t.title, silent / 60), true, Some(elapsed(now - a.turn_started)), Tone::Warn, Rank::Stalled));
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
                        text.push_str(&format!(" · {} queued", words::number(a.queued)));
                    }
                    chips.push(chip(t, text, false, Some(elapsed(now - a.turn_started)), Tone::Normal, Rank::Working));
                }
                ThreadState::Queued => chips.push(chip(t, "queued".into(), false, None, Tone::Muted, Rank::Queued)),
                ThreadState::WaitingOnYou if auto_parked(t) => {
                    let p = t.limit_park.as_ref().unwrap();
                    let resets = p.resets_at.unwrap_or(now);
                    let span = (resets - p.since).max(1) as f32;
                    let frac = ((now - p.since) as f32 / span).clamp(0.0, 1.0);
                    parked_frac = Some(parked_frac.map_or(frac, |f: f32| f.max(frac)));
                    let left = resets - now;
                    let when = if left > 0 { format!("parked on the usage limit, resumes in {}", countdown(left)) } else { "parked on the usage limit, resuming now".to_owned() };
                    chips.push(chip(t, when, false, None, Tone::Muted, Rank::Parked));
                }
                _ => {}
            }
        }
    }

    // Priority order; stable, so the current project and thread ids keep their order in a rank.
    chips.sort_by_key(|c| c.rank);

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

    // ---- R1: the priority fit ----------------------------------------------------------------

    fn more(n: usize) -> f32 {
        // "+n more": wider with more digits, as a measured pill would be.
        40.0 + 6.0 * n.to_string().len() as f32
    }

    #[test]
    fn fit_keeps_everything_that_fits_with_no_summary() {
        assert_eq!(fit(&[100.0, 80.0, 60.0], 260.0, 10.0, more), Fit { keep: 3, more: 0, squeeze: None });
        assert_eq!(fit(&[], 0.0, 10.0, more), Fit { keep: 0, more: 0, squeeze: None });
    }

    #[test]
    fn fit_at_the_exact_edge_keeps_the_segment() {
        // 100 + 10 + 80 + 10 + 60 = 260: exactly the budget fits; a hair less does not.
        assert_eq!(fit(&[100.0, 80.0, 60.0], 260.0, 10.0, more).more, 0);
        let f = fit(&[100.0, 80.0, 60.0], 259.9, 10.0, more);
        assert_eq!((f.keep, f.more), (2, 1), "{f:?}");
        // Exact fit with the summary: 100 + 10 + 80 + 10 + more(1)=46 -> 246.
        assert_eq!(fit(&[100.0, 80.0, 60.0], 246.0, 10.0, more), Fit { keep: 2, more: 1, squeeze: None });
        assert_eq!(fit(&[100.0, 80.0, 60.0], 245.9, 10.0, more), Fit { keep: 1, more: 2, squeeze: None });
    }

    #[test]
    fn fit_drops_whole_segments_from_the_tail_and_counts_them() {
        let w = [120.0, 90.0, 90.0, 90.0, 90.0, 90.0];
        let f = fit(&w, 400.0, 14.0, more);
        // 120 + 14 + 90 + 14 + 90 = 328, + 14 + more(3)=46 -> 388 fits; a fourth would not.
        assert_eq!(f, Fit { keep: 3, more: 3, squeeze: None });
        assert_eq!(f.keep + f.more, w.len(), "every segment is either shown or counted");
        // Narrower: fewer kept, the summary counts the rest.
        let g = fit(&w, 300.0, 14.0, more);
        assert_eq!((g.keep, g.more), (2, 4));
    }

    #[test]
    fn fit_never_drops_the_first_segment_and_squeezes_it_when_alone_it_cannot_fit() {
        // The waiting segment is first; it is wider than the whole budget.
        let f = fit(&[500.0, 80.0], 300.0, 10.0, more);
        assert_eq!((f.keep, f.more), (1, 1));
        assert_eq!(f.squeeze, Some(300.0 - 10.0 - more(1)));
        // Alone and too wide: kept, cut to the budget, no summary.
        assert_eq!(fit(&[500.0], 300.0, 10.0, more), Fit { keep: 1, more: 0, squeeze: Some(300.0) });
    }

    #[test]
    fn segments_come_in_priority_order_and_the_waiting_one_never_drops() {
        let mut s = state();
        let now = s.now();
        {
            let v = v(&mut s);
            v.busy = true;
            for (id, st) in [("t-0001", ThreadState::Working), ("t-0002", ThreadState::Working), ("t-0004", ThreadState::Queued), ("t-0005", ThreadState::WaitingOnYou), ("t-0006", ThreadState::WaitingOnYou)] {
                let t = v.threads.iter_mut().find(|t| t.id == id).unwrap();
                t.state = st;
            }
            v.threads.iter_mut().find(|t| t.id == "t-0005").unwrap().limit_park = Some(LimitPark { since: now - 60, resets_at: Some(now + 600), auto: true });
            v.threads.iter_mut().find(|t| t.id == "t-0006").unwrap().reason = "Needs permission: Bash".into();
            // t-0001 moving, t-0002 silent for three minutes: the stall is named first.
            v.activity = vec![act("t-0001", "running cargo test", now - 20, now - 3, now), act("t-0002", "running pnpm test", now - 400, now - 300, now - 180)];
        }
        let m = model(&s);
        let ranks: Vec<Rank> = m.segments().iter().map(Segment::rank).collect();
        assert_eq!(ranks, [Rank::Waiting, Rank::Parked, Rank::Stalled, Rank::Working, Rank::Coordinator, Rank::Queued]);
        assert!(m.sentences()[0].contains("waiting on you"));
        assert!(m.sentences()[2].starts_with("No events from"), "{:?}", m.sentences());
        // However narrow the strip, the waiting segment is the one that stays.
        let widths: Vec<f32> = m.segments().iter().map(|s| s.sentence().len() as f32 * 6.0).collect();
        let f = fit(&widths, 120.0, 14.0, more);
        assert_eq!(f.keep, 1);
        assert_eq!(f.more, widths.len() - 1);
        assert!(matches!(m.segments()[0], Segment::Waiting(_)));
    }

    #[test]
    fn elapsed_time_reads_naturally() {
        assert_eq!(elapsed(7), "7s");
        assert_eq!(elapsed(65), "1m 05s");
        assert_eq!(elapsed(3725), "1h 02m");
        assert_eq!(elapsed(-4), "0s");
    }

    /// R2: every counted phrase the strip makes, at 0, 1, 2 and 100.
    #[test]
    fn counted_phrases_at_0_1_2_and_100() {
        for n in [0usize, 1, 2, 100] {
            let mut s = state();
            let now = s.now();
            let template = v(&mut s).threads[0].clone();
            v(&mut s).threads.clear();
            for i in 0..n {
                let mut w = template.clone();
                w.id = format!("t-9{i:03}");
                w.title = format!("Waiting {i}");
                w.state = ThreadState::WaitingOnYou;
                w.reason = "Needs permission: Bash".into();
                let mut c = template.clone();
                c.id = format!("t-8{i:03}");
                c.state = ThreadState::Working;
                c.origin = "coordinator".into();
                v(&mut s).threads.push(w);
                v(&mut s).threads.push(c.clone());
                let mut a = act(&c.id, "editing a.ts", now - 5, now - 1, now);
                a.queued = n;
                v(&mut s).activity.push(a);
            }
            let m = model(&s);
            if n == 0 {
                assert!(m.waiting.is_none() && m.coordinator.is_none() && m.chips.is_empty());
                continue;
            }
            let w = m.waiting.as_ref().unwrap();
            assert_eq!(w.count, n);
            assert_eq!(w.text, format!("{n} waiting on you: permission in Waiting 0"));
            let threads = if n == 1 { "1 thread".to_owned() } else { format!("{n} threads") };
            assert_eq!(m.coordinator.as_deref(), Some(format!("Coordinator is waiting on {threads}").as_str()));
            assert!(m.chips[0].text.ends_with(&format!(" · {n} queued")), "{}", m.chips[0].text);
        }
    }

    /// R2: titles are passed whole; the view cuts them to the room there is.
    #[test]
    fn titles_are_never_clipped_by_character_count() {
        let mut s = state();
        let long = "Fix the flaky checkout total test that fails when a nightly CI run crosses midnight in UTC";
        let t = &mut v(&mut s).threads[2];
        t.title = long.into();
        t.state = ThreadState::WaitingOnYou;
        t.reason = "Needs permission: Bash".into();
        let now = s.now();
        let t = &mut v(&mut s).threads[1];
        t.title = long.into();
        t.state = ThreadState::Working;
        v(&mut s).activity.push(act("t-0002", "thinking", now - 5, now - 1, now));
        let m = model(&s);
        assert!(m.waiting.unwrap().text.ends_with(long));
        assert_eq!(m.chips[0].title, long);
    }

}
