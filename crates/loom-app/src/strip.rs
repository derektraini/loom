//! Loom's pure activity model: one current truth per subject, in plain language.
//!
//! Subjects are "you" (what is waiting on you), the coordinator, and each thread with something
//! to say (working, queued, parked on a limit, just finished, just resumed). Views consume this
//! model contextually: the coordinator line above the composer, the actionable top waiting banner,
//! live thread subtitles in the right rail, the collapsed rail badge, and the tone of the
//! composer's dot scope (`scope::coordinator_tone`).

use crate::dither::Mode;
use crate::state::UiState;
use loom_core::activity::Phase;
use loom_core::model::{StateKind, ThreadMeta, ThreadOrigin, ThreadState, TranscriptItem, Wait};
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

/// Internal priority for ordering thread chips (parked, stalled, working, queued).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ChipRank {
    Parked,
    Stalled,
    Working,
    Queued,
}

/// One thread's live statement.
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
    rank: ChipRank,
}

impl Chip {
    /// The chip read out as one line (including the thread's title, for global summaries).
    pub fn sentence(&self) -> String {
        let mut s = if self.rank == ChipRank::Stalled {
            let rest = self.text.strip_prefix("No events for ").unwrap_or(&self.text);
            format!("No events from {} for {rest}", self.title)
        } else if self.whole {
            format!("{} {}", self.title, self.text)
        } else {
            format!("{}: {}", self.title, self.text)
        };
        if let Some(e) = &self.elapsed {
            s.push_str(&format!(" ({e})"));
        }
        s
    }

    /// Live subtitle for a thread row in the right rail: never repeats the thread's own title.
    pub fn subtitle(&self) -> String {
        let body = self
            .text
            .strip_prefix(&format!("{} ", self.title))
            .or_else(|| self.text.strip_prefix(&format!("{}: ", self.title)))
            .unwrap_or(&self.text);
        match &self.elapsed {
            Some(e) => format!("{body} · {e}"),
            None => body.to_owned(),
        }
    }
}

/// The pinned "waiting on you" summary.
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
    /// Thread chips, in priority order (parked, stalled, working, queued).
    pub chips: Vec<Chip>,
}

impl Model {
    pub fn quiet(&self) -> bool {
        self.waiting.is_none() && self.coordinator.is_none() && self.chips.is_empty()
    }

    /// Look up one thread's live chip (if it has an active action, stall, park, queue, or fresh note).
    pub fn chip(&self, slug: &str, tid: &str) -> Option<&Chip> {
        self.chips.iter().find(|c| c.slug == slug && c.tid == tid)
    }

    /// Inline status for the Coordinator composer eyebrow beside the `Coordinator` target pill:
    /// omits "Coordinator is waiting on…" (the right rail already shows running threads) and trims
    /// the leading `"Coordinator is "` / `"Coordinator "` prefix so the pill is never repeated.
    pub fn coordinator_status(&self) -> Option<String> {
        let line = self.coordinator.as_deref()?;
        if line.starts_with("Coordinator is waiting on") {
            return None;
        }
        Some(trim_coordinator_subject(line))
    }

    /// Everything Loom is saying, in priority order, as text (used by `bridge` change detection and tests).
    pub fn sentences(&self) -> Vec<String> {
        if self.quiet() {
            return vec!["All quiet.".to_owned()];
        }
        let mut out: Vec<String> = self.waiting.iter().map(|w| w.text.clone()).collect();
        for c in &self.chips {
            if c.rank != ChipRank::Queued {
                out.push(c.sentence());
            }
        }
        if let Some(c) = &self.coordinator {
            out.push(c.clone());
        }
        for c in &self.chips {
            if c.rank == ChipRank::Queued {
                out.push(c.sentence());
            }
        }
        out
    }
}

/// Strip a leading `"Coordinator is "` or `"Coordinator "` prefix and capitalize the verb so the
/// inline status beside the `Coordinator` target pill reads cleanly ("Thinking…", "Replying…",
/// "Sent 'Fix tests' to a new thread").
fn trim_coordinator_subject(line: &str) -> String {
    let Some(rest) = line.strip_prefix("Coordinator is ").or_else(|| line.strip_prefix("Coordinator ")) else {
        return line.to_owned();
    };
    let mut out = rest.to_owned();
    if let Some(c) = out.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    out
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

/// Tool calls of a new phase, in a row, before a rail row's phase word changes.
const PHASE_SETTLE: u8 = 2;

/// The phase word a working thread's rail row shows (Exploring, Editing, Testing): the phase of
/// this turn's tool calls, held through a lone call of another kind (a `cat` among edits) and
/// changed only after [`PHASE_SETTLE`] phased calls in a row agree. A call with no phase (a
/// commit, an MCP call) is skipped. Pure over the transcript, so every frame says the same.
pub fn settled_phase(items: &[TranscriptItem], turn_started: i64) -> Option<Phase> {
    let calls: Vec<_> = items.iter().rev().take_while(|i| i.ts >= turn_started).filter_map(TranscriptItem::tool_call).collect();
    settle(calls.iter().rev().filter_map(|c| loom_core::activity::phase(&c.tool, &c.detail)))
}

fn settle(phases: impl Iterator<Item = Phase>) -> Option<Phase> {
    let (mut shown, mut next): (Option<Phase>, Option<(Phase, u8)>) = (None, None);
    for p in phases {
        if shown.is_none() || shown == Some(p) {
            (shown, next) = (Some(p), None);
            continue;
        }
        let n = next.filter(|(q, _)| *q == p).map_or(1, |(_, n)| n + 1);
        (shown, next) = if n >= PHASE_SETTLE { (Some(p), None) } else { (shown, Some((p, n))) };
    }
    shown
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

pub fn model(s: &UiState) -> Model {
    let (now, clock) = (s.now(), s.clock);
    let mut slugs: Vec<&str> = s.current.as_deref().into_iter().collect();
    slugs.extend(s.projects.iter().map(|p| p.slug.as_str()).filter(|sl| Some(*sl) != s.current.as_deref()));

    let waiting = collect_waiting(s);
    let coordinator = coordinator_line(s, clock);
    let thinking = slugs.iter().any(|sl| s.views.get(*sl).is_some_and(|v| v.busy));
    let (mut chips, tools, thread_thinking, parked_frac) = collect_thread_chips(s, &slugs, now, clock);
    chips.sort_by_key(|c| c.rank);

    let finishing = s.notes.iter().any(|n| n.finished && (s.harness.fixture || (clock - n.at < FINISHED_BAND_SECS && clock >= n.at)));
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

fn collect_waiting(s: &UiState) -> Option<Waiting> {
    let triage = crate::urgency::select(s);
    let first = triage
        .urgent
        .first()
        .and_then(|top| {
            triage
                .urgent
                .iter()
                .find(|u| Some(u.slug.as_str()) == s.current.as_deref() && u.kind == top.kind)
                .or(Some(top))
        })?;
    let count = triage.urgent_count();
    let what = crate::urgency::CrossProjectTriage::strip_phrase(s, first);
    Some(Waiting {
        count,
        text: format!("{} waiting on you: {what}", words::number(count)),
        slug: first.slug.clone(),
        tid: first.tid.clone(),
    })
}

fn coordinator_line(s: &UiState, clock: f64) -> Option<String> {
    let v = s.current.as_deref().and_then(|slug| s.views.get(slug))?;
    if v.busy {
        if !v.stream.trim().is_empty() {
            Some("Coordinator is replying…".to_owned())
        } else if let Some(status) = v.coord_status.as_deref().filter(|st| !st.trim().is_empty()) {
            Some(crate::view::mention::with_titles(&v.threads, status))
        } else {
            Some("Coordinator is thinking…".to_owned())
        }
    } else if let Some((text, _)) = v.outcome.as_ref().filter(|(_, until)| *until > clock) {
        Some(text.clone())
    } else {
        let n = v.threads.iter().filter(|t| t.state.kind() == StateKind::Working && t.origin == ThreadOrigin::Coordinator).count();
        (n > 0).then(|| format!("Coordinator is waiting on {}", words::plural(n, "thread")))
    }
}

fn collect_thread_chips(s: &UiState, slugs: &[&str], now: i64, clock: f64) -> (Vec<Chip>, u32, bool, Option<f32>) {
    let mut chips = Vec::new();
    let (mut tools, mut thread_thinking) = (0u32, false);
    let mut parked_frac: Option<f32> = None;
    for slug in slugs {
        let Some(v) = s.views.get(*slug) else { continue };
        tools += v.pr_progress.values().filter(|p| p.in_flight()).count() as u32;
        let mut ts: Vec<&ThreadMeta> = v.threads.iter().collect();
        ts.sort_by(|a, b| a.id.cmp(&b.id));
        for t in ts {
            if let Some(n) = s.notes.iter().find(|n| n.slug == *slug && n.tid == t.id && n.until > clock) {
                chips.push(make_chip(slug, t, n.text.clone(), n.whole, None, n.tone, ChipRank::Working));
                continue;
            }
            let act = v.activity.iter().find(|a| a.tid == t.id);
            if let Some(chip) = thread_state_chip(slug, t, act, now, &mut tools, &mut thread_thinking, &mut parked_frac) {
                chips.push(chip);
            }
        }
    }
    (chips, tools, thread_thinking, parked_frac)
}

fn make_chip(slug: &str, t: &ThreadMeta, text: String, whole: bool, elapsed: Option<String>, tone: Tone, rank: ChipRank) -> Chip {
    Chip { slug: slug.to_owned(), tid: t.id.clone(), title: t.title.clone(), text, whole, elapsed, tone, rank }
}

fn thread_state_chip(
    slug: &str,
    t: &ThreadMeta,
    act: Option<&loom_core::activity::ThreadActivity>,
    now: i64,
    tools: &mut u32,
    thread_thinking: &mut bool,
    parked_frac: &mut Option<f32>,
) -> Option<Chip> {
    match &t.state {
        ThreadState::Working => {
            let Some(a) = act else {
                *thread_thinking = true;
                return Some(make_chip(slug, t, "starting".into(), false, None, Tone::Normal, ChipRank::Working));
            };
            let silent = now - a.last_event;
            if silent >= STALL_SECS {
                return Some(make_chip(slug, t, format!("No events for {} min", silent / 60), true, Some(elapsed(now - a.turn_started)), Tone::Warn, ChipRank::Stalled));
            }
            if matches!(a.action.as_str(), loom_core::activity::STARTING | loom_core::activity::THINKING | loom_core::activity::WRITING) {
                *thread_thinking = true;
            } else {
                *tools += 1;
            }
            let mut text = if now - a.action_since >= LONG_WAIT_SECS { format!("Still working: {}", a.action) } else { a.action.clone() };
            if a.queued > 0 {
                text.push_str(&format!(" · {} queued", words::number(a.queued)));
            }
            Some(make_chip(slug, t, text, false, Some(elapsed(now - a.turn_started)), Tone::Normal, ChipRank::Working))
        }
        ThreadState::Queued { .. } => Some(make_chip(slug, t, "Queued".into(), false, None, Tone::Muted, ChipRank::Queued)),
        ThreadState::WaitingOnYou(Wait::Limit(p)) if p.auto => {
            let resets = p.resets_at.unwrap_or(now);
            let span = (resets - p.since).max(1) as f32;
            let frac = ((now - p.since) as f32 / span).clamp(0.0, 1.0);
            *parked_frac = Some(parked_frac.map_or(frac, |f: f32| f.max(frac)));
            let left = resets - now;
            let when = if left > 0 { format!("parked on the usage limit, resumes in {}", countdown(left)) } else { "parked on the usage limit, resuming now".to_owned() };
            Some(make_chip(slug, t, when, false, None, Tone::Muted, ChipRank::Parked))
        }
        ThreadState::ReadyForReview { .. }
        | ThreadState::Idle { .. }
        | ThreadState::Stopped { .. }
        | ThreadState::Landing
        | ThreadState::WaitingOnYou(_)
        | ThreadState::Failed { .. }
        | ThreadState::Resolved { .. } => None,
    }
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
            t.state = ThreadState::from(StateKind::Idle);
        }
        s
    }

    fn v(s: &mut UiState) -> &mut ProjectView {
        s.view_mut().unwrap()
    }

    fn act(tid: &str, action: &str, started: i64, since: i64, last: i64) -> ThreadActivity {
        ThreadActivity { tid: tid.into(), action: action.into(), action_since: since, turn_started: started, last_event: last, queued: 0, steps: None, wait: None, perm_review: None }
    }

    #[test]
    fn the_phase_word_holds_through_a_lone_call_and_changes_after_two() {
        use Phase::{Editing as Ed, Exploring as Ex, Testing as Te};
        let run = |p: &[Phase]| settle(p.iter().copied());
        assert_eq!(run(&[]), None, "no phased call: no word");
        assert_eq!(run(&[Ex]), Some(Ex));
        assert_eq!(run(&[Ed, Ed, Ex]), Some(Ed), "one look among edits does not flip it");
        assert_eq!(run(&[Ed, Ex, Ed, Ex, Ed, Ex]), Some(Ed), "alternating calls never flip it");
        assert_eq!(run(&[Ed, Ex, Ex]), Some(Ex), "two in a row do");
        assert_eq!(run(&[Ex, Ex, Te, Ed, Te]), Some(Ex), "a pending change restarts when the phase differs");
        assert_eq!(run(&[Ex, Te, Te, Ed]), Some(Te));
    }

    #[test]
    fn the_settled_phase_reads_this_turns_tool_calls_only() {
        use loom_core::model::{Item, ToolCall, ToolStatus};
        let call = |n: u64, ts: i64, tool: &str, detail: &str| TranscriptItem {
            n,
            ts,
            body: Item::Tool(ToolCall { text: String::new(), tool: tool.into(), id: String::new(), status: ToolStatus::Ok, detail: detail.into(), step: String::new(), duration_ms: None, exit_code: None }),
        };
        let items = vec![call(1, 10, "Edit", "a.rs"), call(2, 20, "Edit", "b.rs"), call(3, 100, "Read", "a.rs"), call(4, 101, "Bash", "git commit -m x")];
        assert_eq!(settled_phase(&items, 100), Some(Phase::Exploring), "the earlier turn's edits do not count");
        assert_eq!(settled_phase(&items, 0), Some(Phase::Editing), "a lone look after two edits does not flip the word");
        assert_eq!(settled_phase(&items, 200), None);
    }

    #[test]
    fn an_open_pr_press_is_busy_at_once_ignores_a_second_press_and_moves_the_field() {
        use loom_core::hub::UiEvent;
        use loom_core::pr::PrProgress;
        let mut s = state();
        let slug = s.current.clone().unwrap();
        // The press itself, with no hub: busy on this frame, before any answer.
        s.press_open_pr(&slug, "t-0001");
        assert_eq!(s.pr_progress("t-0001"), Some(&PrProgress::Pushing));
        assert_eq!(model(&s).mode, Mode::Tool { active: 1 }, "the push is shown as work in flight");
        // The hub moves it on; a press now leaves the step alone.
        s.apply(UiEvent::PrProgress { slug: slug.clone(), tid: "t-0001".into(), progress: PrProgress::Opening });
        s.press_open_pr(&slug, "t-0001");
        assert_eq!(s.pr_progress("t-0001"), Some(&PrProgress::Opening), "a second press while in flight does nothing");
        // A failure ends it and a press retries.
        s.apply(UiEvent::PrProgress { slug: slug.clone(), tid: "t-0001".into(), progress: PrProgress::Failed("no origin".into()) });
        assert_eq!(model(&s).mode, Mode::Quiet);
        s.press_open_pr(&slug, "t-0001");
        assert_eq!(s.pr_progress("t-0001"), Some(&PrProgress::Pushing));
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
        assert_eq!(model(&s).coordinator_status().as_deref(), Some("Thinking…"));
        assert_eq!(model(&s).mode, Mode::Thinking);
        // Silent read hops surface specific lookup status with thread titles instead of raw IDs.
        v(&mut s).coord_status = Some("Checking @t-0001, @t-0002, PR #240…".into());
        assert_eq!(model(&s).coordinator.as_deref(), Some("Checking Fix flaky checkout total test, Add Apple Pay button to cart, PR #240…"));
        assert_eq!(model(&s).coordinator_status().as_deref(), Some("Checking Fix flaky checkout total test, Add Apple Pay button to cart, PR #240…"));
        assert_eq!(model(&s).mode, Mode::Thinking);
        // Once prose streams, "replying…" takes over from the lookup status.
        v(&mut s).stream = "Sure".into();
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator is replying…"));
        assert_eq!(model(&s).coordinator_status().as_deref(), Some("Replying…"));

        v(&mut s).busy = false;
        v(&mut s).coord_status = None;
        v(&mut s).stream.clear();
        s.clock = 10.0;
        v(&mut s).outcome = Some(("Coordinator sent 'Fix the tests' to a new thread".into(), 10.0 + OUTCOME_SECS));
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator sent 'Fix the tests' to a new thread"));
        assert_eq!(model(&s).coordinator_status().as_deref(), Some("Sent 'Fix the tests' to a new thread"));
        v(&mut s).outcome = Some(("Coordinator updated the plan: 2 of 5 done".into(), 10.0 + OUTCOME_SECS));
        assert_eq!(model(&s).coordinator_status().as_deref(), Some("Updated the plan: 2 of 5 done"));
        s.clock = 10.0 + OUTCOME_SECS + 0.1;
        assert_eq!(model(&s).coordinator, None, "an outcome is a moment, not a standing claim");
        assert_eq!(model(&s).coordinator_status(), None);

        let now = s.now();
        for id in ["t-0001", "t-0002"] {
            v(&mut s).threads.iter_mut().find(|t| t.id == id).unwrap().state = ThreadState::Working;
            v(&mut s).activity.push(act(id, "thinking", now - 5, now - 1, now));
        }
        assert_eq!(model(&s).coordinator.as_deref(), Some("Coordinator is waiting on 2 threads"));
        assert_eq!(model(&s).coordinator_status(), None, "waiting-on-threads is shown by the right rail");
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
        v(&mut s).threads.iter_mut().find(|t| t.id == "t-0004").unwrap().state = ThreadState::from(StateKind::Queued);
        let m = model(&s);
        assert_eq!(m.chips[0].text, "Queued");
        assert_eq!(m.mode, Mode::Quiet, "queued work is not activity");
    }

    #[test]
    fn waiting_on_you_is_pinned_counted_and_freezes_the_field() {
        let mut s = state();
        let now = s.now();
        {
            let v = v(&mut s);
            let t = v.threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
            t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash");
            t.title = "Fix tests".into();
            t.updated = now - 50;
            let t = v.threads.iter_mut().find(|t| t.id == "t-0003").unwrap();
            t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Which locale list should I use?");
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
            t.state = ThreadState::from(StateKind::WaitingOnYou);
            t.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: now - 1800, resets_at: Some(now + 5400), auto: true }));
        }
        let m = model(&s);
        assert!(m.waiting.is_none(), "Loom resumes this one itself");
        assert_eq!(m.chips[0].text, "parked on the usage limit, resumes in 1h 30m");
        assert_eq!(m.mode, Mode::Parked { frac: 0.25 });

        v(&mut s).threads.iter_mut().find(|t| t.id == "t-0002").unwrap().state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: now - 60, resets_at: None, auto: false }));
        let m = model(&s);
        assert_eq!(m.waiting.unwrap().text, "1 waiting on you: usage limit in Add Apple Pay button to cart (resume it manually)");
        assert_eq!(m.mode, Mode::Waiting);
    }

    #[test]
    fn finishing_holds_a_band_then_the_chip_stays_a_few_seconds() {
        let mut s = state();
        // A live window, not a fixture: fixtures hold the band so a capture can show it.
        s.harness.fixture = false;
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
    fn chips_and_sentences_follow_priority_order() {
        let mut s = state();
        let now = s.now();
        {
            let v = v(&mut s);
            v.busy = true;
            let park = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: now - 60, resets_at: Some(now + 600), auto: true }));
            for (id, st) in [("t-0001", ThreadState::Working), ("t-0002", ThreadState::Working), ("t-0004", StateKind::Queued.into()), ("t-0005", park), ("t-0006", ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash"))] {
                let t = v.threads.iter_mut().find(|t| t.id == id).unwrap();
                t.state = st;
            }
            // t-0001 moving, t-0002 silent for three minutes: the stall is named first.
            v.activity = vec![act("t-0001", "running cargo test", now - 20, now - 3, now), act("t-0002", "running pnpm test", now - 400, now - 300, now - 180)];
        }
        let m = model(&s);
        let ranks: Vec<ChipRank> = m.chips.iter().map(|c| c.rank).collect();
        assert_eq!(ranks, [ChipRank::Parked, ChipRank::Stalled, ChipRank::Working, ChipRank::Queued]);
        assert!(m.sentences()[0].contains("waiting on you"));
        assert!(m.sentences()[2].starts_with("No events from"), "{:?}", m.sentences());
        assert_eq!(m.chip("checkout-redesign", "t-0001").unwrap().subtitle(), "running cargo test · 20s");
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
                w.state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash");
                let mut c = template.clone();
                c.id = format!("t-8{i:03}");
                c.state = ThreadState::Working;
                c.origin = ThreadOrigin::Coordinator;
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
        t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash");
        let now = s.now();
        let t = &mut v(&mut s).threads[1];
        t.title = long.into();
        t.state = ThreadState::Working;
        v(&mut s).activity.push(act("t-0002", "thinking", now - 5, now - 1, now));
        let m = model(&s);
        assert!(m.waiting.unwrap().text.ends_with(long));
        assert_eq!(m.chips[0].title, long);
    }

    #[test]
    fn a_pending_transient_retry_does_not_count_as_waiting_or_dock_attention() {
        let mut s = state();
        for t in &mut v(&mut s).threads {
            t.state = ThreadState::from(StateKind::Idle);
        }
        let at = s.now() + 60;
        v(&mut s).threads[0].state = ThreadState::Failed { why: "pi was busy. Loom tries again at 16:54.".into(), retry: Some(loom_core::model::Retry { at, cause: String::new(), stopped_at: 0 }) };
        let m = model(&s);
        assert!(m.waiting.is_none(), "pending transient retry must not count as waiting or Dock attention: {:?}", m.waiting);
    }

    #[test]
    fn other_project_coordinator_activity_never_leaks_into_active_composer_status_or_blocks_send() {
        let mut s = state();
        s.clock = 20.0;
        let mut other = s.projects[0].clone();
        other.slug = "other-project".into();
        other.name = "Other Project".into();
        s.projects.push(other);

        // Background project's Coordinator is busy (thinking, lookup status, replying, and outcome).
        {
            let ov = s.views.entry("other-project".into()).or_default();
            ov.busy = true;
            ov.coord_status = Some("Checking PR #240…".into());
        }
        let m = model(&s);
        assert_eq!(m.coordinator, None, "active project's composer header must stay scoped to the active project");
        assert_eq!(m.coordinator_status(), None);

        s.views.get_mut("other-project").unwrap().stream = "Replying in background".into();
        assert_eq!(model(&s).coordinator_status(), None);

        {
            let ov = s.views.get_mut("other-project").unwrap();
            ov.busy = false;
            ov.stream.clear();
            ov.outcome = Some(("Coordinator sent 'Fix tests' to a new thread".into(), 27.0));
        }
        assert_eq!(model(&s).coordinator_status(), None);

        // Re-enable background busy and verify through the real rendered conversation composer
        // that `coordinator-status` is absent, `composer-stop` is absent, and `composer-send`
        // remains enabled as "Send" (not "Queue" or disabled).
        s.views.get_mut("other-project").unwrap().busy = true;
        s.draft = rune::TextEdit::new("Parallel message");
        let mut rt = rune::App::new(crate::spec()).init(move || s).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let find = |rt: &rune::Runtime<UiState>, key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key));
        assert!(find(&rt, "coordinator-status").is_none(), "active composer header must not render another project's Coordinator status");
        assert!(find(&rt, "composer-stop").is_none(), "active composer must not show Stop for another project's turn");
        let send = find(&rt, "composer-send").expect("composer-send rendered");
        assert_eq!(send.label.as_deref(), Some("Send"), "parallel Send stays 'Send' while another project is busy");
        assert!(!send.disabled, "parallel Send stays enabled/unblocked while another project is busy");

        // Switching to the busy project surfaces its own Coordinator status and switches Send to Queue.
        rt.update(|s, _| {
            s.current = Some("other-project".into());
            s.draft = rune::TextEdit::new("Follow-up");
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let status = find(&rt, "coordinator-status").expect("busy project renders its own coordinator-status");
        let status_text: String = rt.elements().into_iter().filter(|e| e.path.starts_with(&status.path)).filter_map(|e| e.text).collect();
        assert_eq!(status_text, "Checking PR #240…");
        let send = find(&rt, "composer-send").expect("composer-send rendered on busy project");
        assert_eq!(send.label.as_deref(), Some("Queue"));
        assert!(!send.disabled);
    }
}
