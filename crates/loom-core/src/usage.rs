//! Usage truth (amendment A2). Token counts come from each turn's own `result.usage` and may be
//! summed. Cost is different: the provider reports a counter that is cumulative for the native
//! session and keeps growing across `--resume`, so a turn's cost is the delta against a checkpoint
//! persisted with the thread. Raw cumulative values are never summed.

use crate::model::{PipelineEvent, PipelineOutcome, ThreadKind, ThreadMeta, ThreadState, TurnPhase, UsageRow};
use crate::pr::PrState;
use loom_engine::TurnUsage;
use std::collections::{BTreeMap, HashMap};

/// Convert a reported cumulative total into this turn's cost and advance the checkpoint.
///
/// - `None` reported → `None` (unknown is not zero).
/// - total ≥ checkpoint → the non-negative difference.
/// - total < checkpoint → the counter restarted (new lineage); the whole total is new spend.
pub fn cost_delta(checkpoint: &mut f64, reported_total: Option<f64>) -> Option<f64> {
    let total = reported_total?;
    if !total.is_finite() || total < 0.0 {
        return None;
    }
    let delta = if total + 1e-12 >= *checkpoint { (total - *checkpoint).max(0.0) } else { total };
    *checkpoint = total;
    Some(delta)
}

pub fn row(ts: i64, scope: &str, thread: Option<&str>, provider: &str, fallback_model: &str, u: &TurnUsage, cost: Option<f64>) -> UsageRow {
    UsageRow {
        ts,
        scope: scope.to_owned(),
        thread: thread.map(str::to_owned),
        provider: provider.to_owned(),
        model: u.model.clone().unwrap_or_else(|| fallback_model.to_owned()),
        input: u.input,
        output: u.output,
        cache_read: u.cache_read,
        cache_write: u.cache_write,
        cost_usd: cost,
        effort: None,
        duration_ms: None,
        routed_by: None,
        context_tokens: u.last_context_tokens,
        context_window: u.context_window,
        phase: None,
    }
}

/// Per-phase duration, cost, and loop-outcome rollup derived from `<project>/pipeline.jsonl`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipelinePhaseTotals {
    pub runs: u32,
    pub duration_ms: u64,
    pub cost_usd: Option<f64>,
    pub resolved: u32,
    pub churn: u32,
    pub superseded: u32,
    pub skipped: u32,
}

impl PipelinePhaseTotals {
    fn add(&mut self, ev: &PipelineEvent) {
        self.runs += 1;
        self.duration_ms = self.duration_ms.saturating_add(ev.duration_ms);
        if let Some(c) = ev.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
        }
        match ev.outcome {
            PipelineOutcome::Resolved => self.resolved += 1,
            PipelineOutcome::Churn => self.churn += 1,
            PipelineOutcome::Superseded => self.superseded += 1,
            PipelineOutcome::Skipped => self.skipped += 1,
        }
    }
}

/// Aggregate [`PipelineEvent`] rows by [`TurnPhase`] plus overall totals.
pub fn summarize_pipeline(events: &[PipelineEvent]) -> (BTreeMap<TurnPhase, PipelinePhaseTotals>, PipelinePhaseTotals) {
    let mut by: BTreeMap<TurnPhase, PipelinePhaseTotals> = BTreeMap::new();
    let mut all = PipelinePhaseTotals::default();
    for ev in events {
        by.entry(ev.phase).or_default().add(ev);
        all.add(ev);
    }
    (by, all)
}

/// Per-thread context window fill and prompt-cache readout, derived from local `usage.jsonl` rows.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadContextSummary {
    pub latest_context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub latest_fill_pct: Option<f32>,
    pub latest_cache_hit_pct: Option<f32>,
    pub session_cache_hit_pct: Option<f32>,
    pub latest_row: UsageRow,
    pub totals: Totals,
}

fn cache_hit_pct(input: u64, cache_read: u64, cache_write: u64) -> Option<f32> {
    let denom = input.saturating_add(cache_read).saturating_add(cache_write);
    (denom > 0).then(|| (cache_read as f64 / denom as f64 * 100.0) as f32)
}

/// Compute context fill and cache readout for one thread (`tid`).
///
/// Filters strictly to `scope == "thread"` for context fill, latest turn, and session cache hit
/// (excluding `advisor` one-shots from context fill) while keeping both `thread` and `advisor`
/// rows in `totals` so total cost stays accurate. Returns `None` when the thread has 0 `thread`
/// usage rows.
pub fn thread_context_summary(rows: &[UsageRow], tid: &str) -> Option<ThreadContextSummary> {
    let mut totals = Totals::default();
    let mut latest_thread: Option<&UsageRow> = None;
    let mut sess_in = 0u64;
    let mut sess_cr = 0u64;
    let mut sess_cw = 0u64;

    for r in rows {
        if r.thread.as_deref() != Some(tid) {
            continue;
        }
        if r.scope == "thread" {
            totals.add(r);
            sess_in = sess_in.saturating_add(r.input);
            sess_cr = sess_cr.saturating_add(r.cache_read);
            sess_cw = sess_cw.saturating_add(r.cache_write);
            latest_thread = Some(r);
        } else if r.scope == "advisor" {
            totals.add(r);
        }
    }

    let latest = latest_thread?.clone();
    let latest_context_tokens = latest.context_tokens;
    let context_window = latest.context_window;
    let latest_fill_pct = match (latest_context_tokens, context_window) {
        (Some(used), Some(win)) if win > 0 => Some((used as f64 / win as f64 * 100.0) as f32),
        _ => None,
    };
    let latest_cache_hit_pct = cache_hit_pct(latest.input, latest.cache_read, latest.cache_write);
    let session_cache_hit_pct = cache_hit_pct(sess_in, sess_cr, sess_cw);

    Some(ThreadContextSummary {
        latest_context_tokens,
        context_window,
        latest_fill_pct,
        latest_cache_hit_pct,
        session_cache_hit_pct,
        latest_row: latest,
        totals,
    })
}

/// How completely `cost_usd` covers the turns in a [`Totals`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    /// Every recorded turn reported a cost (or no turns were recorded).
    Priced,
    /// Some turns reported a cost and some did not; `cost_usd` is a lower bound.
    Partial,
    /// At least one turn was recorded and none reported a cost.
    Unpriced,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Totals {
    pub turns: u32,
    /// Turns whose `cost_usd` was `None`.
    pub unpriced_turns: u32,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Sum of per-turn deltas. `None` when no row reported a cost.
    pub cost_usd: Option<f64>,
    /// Sum of recorded turn durations in milliseconds.
    pub duration_ms: u64,
    /// Turns that recorded a `duration_ms`.
    pub timed_turns: u32,
}

impl Totals {
    fn add(&mut self, r: &UsageRow) {
        self.turns += 1;
        self.input += r.input;
        self.output += r.output;
        self.cache_read += r.cache_read;
        self.cache_write += r.cache_write;
        if let Some(c) = r.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
        } else {
            self.unpriced_turns += 1;
        }
        if let Some(ms) = r.duration_ms {
            self.duration_ms = self.duration_ms.saturating_add(ms);
            self.timed_turns += 1;
        }
    }
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
    /// Share of prompt tokens read from the cache; `None` before any prompt token.
    pub fn cache_hit_pct(&self) -> Option<u64> {
        let prompt = self.input + self.cache_read + self.cache_write;
        (prompt > 0).then(|| self.cache_read * 100 / prompt)
    }
    pub fn avg_duration_ms(&self) -> Option<u64> {
        (self.timed_turns > 0).then(|| self.duration_ms / u64::from(self.timed_turns))
    }
    pub fn coverage(&self) -> Coverage {
        if self.unpriced_turns == 0 {
            Coverage::Priced
        } else if self.cost_usd.is_some() {
            Coverage::Partial
        } else {
            Coverage::Unpriced
        }
    }
}

/// Per-scope totals: key `coordinator`, `advisor` (unscoped), or the thread id (which includes
/// that thread's advisor reviews). Plus the grand total.
pub fn summarize(rows: &[UsageRow]) -> (BTreeMap<String, Totals>, Totals) {
    let mut by: BTreeMap<String, Totals> = BTreeMap::new();
    let mut all = Totals::default();
    for r in rows {
        let key = match (&*r.scope, &r.thread) {
            ("thread", Some(t)) | ("advisor", Some(t)) => t.clone(),
            ("advisor", None) => "advisor".to_owned(),
            _ => "coordinator".to_owned(),
        };
        by.entry(key).or_default().add(r);
        all.add(r);
    }
    (by, all)
}

/// Whether a thread counts as a landed code thread for [`cost_per_landed`].
pub fn is_landed_code_thread(t: &ThreadMeta) -> bool {
    t.kind() == ThreadKind::Code
        && (t.git.landed
            || t.pr.as_ref().is_some_and(|p| p.state == PrState::Merged)
            || matches!(&t.state, ThreadState::Resolved { why, .. } if why.starts_with("Merged")))
}

/// Cost per landed code thread for one reasoning effort level.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffortCostPerLanded {
    pub effort: String,
    pub landed_threads: u32,
    pub total: Totals,
    /// `total.cost_usd / landed_threads`, when `landed_threads > 0` and at least one turn was priced.
    pub cost_usd_per_landed: Option<f64>,
}

impl EffortCostPerLanded {
    pub fn coverage(&self) -> Coverage {
        self.total.coverage()
    }
}

/// Project-level cost per landed code thread. The numerator includes all project usage
/// (coordinator, advisor, and failed/abandoned/active threads); the denominator is merged code
/// threads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CostPerLanded {
    pub landed_threads: u32,
    pub total: Totals,
    /// `total.cost_usd / landed_threads`, when `landed_threads > 0` and at least one turn was priced.
    pub cost_usd_per_landed: Option<f64>,
    /// Thread + advisor usage segmented by reasoning effort, in canonical effort order.
    pub by_effort: Vec<EffortCostPerLanded>,
}

impl CostPerLanded {
    pub fn coverage(&self) -> Coverage {
        self.total.coverage()
    }
}

fn norm_effort(s: &str) -> Option<String> {
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

fn effort_rank(effort: &str) -> u8 {
    match effort {
        "off" => 0,
        "minimal" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => 7,
    }
}

/// Join project usage rows (coordinator, advisor, and all threads) against merged code threads,
/// and segment thread/advisor usage by reasoning effort.
///
/// Attribution rule for `by_effort`: each `thread` usage row's spend is bucketed by the effort
/// that actually ran that turn (`row.effort`, falling back to `thread.effort` for legacy rows),
/// while each `advisor` row is attributed to the reviewed thread's effort (`thread.effort`,
/// falling back to `row.effort` when the thread is absent) so pre-land review cost counts toward
/// landing that thread's effort tier rather than the advisor's fixed effort. Each landed code
/// thread counts once under its final `thread.effort`.
pub fn cost_per_landed(rows: &[UsageRow], threads: &[ThreadMeta]) -> CostPerLanded {
    let (_, total) = summarize(rows);
    let landed_threads = threads.iter().filter(|t| is_landed_code_thread(t)).count() as u32;
    let cost_usd_per_landed = if landed_threads > 0 {
        total.cost_usd.map(|c| c / f64::from(landed_threads))
    } else {
        None
    };

    let threads_by_id: HashMap<&str, &ThreadMeta> = threads.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut last_row_effort: HashMap<&str, String> = HashMap::new();
    let mut buckets: BTreeMap<String, (u32, Totals)> = BTreeMap::new();

    for r in rows {
        let Some(tid) = r.thread.as_deref() else { continue };
        if r.scope != "thread" && r.scope != "advisor" {
            continue;
        }
        let row_eff = r.effort.as_deref().and_then(norm_effort);
        let thread_eff = threads_by_id.get(tid).and_then(|t| norm_effort(&t.effort));
        if r.scope == "thread"
            && let Some(e) = &row_eff
        {
            last_row_effort.insert(tid, e.clone());
        }
        let eff = if r.scope == "advisor" { thread_eff.or(row_eff) } else { row_eff.or(thread_eff) };
        if let Some(e) = eff {
            buckets.entry(e).or_default().1.add(r);
        }
    }

    for t in threads.iter().filter(|t| is_landed_code_thread(t)) {
        let eff = norm_effort(&t.effort).or_else(|| last_row_effort.get(t.id.as_str()).cloned());
        if let Some(e) = eff {
            buckets.entry(e).or_default().0 += 1;
        }
    }

    let mut by_effort: Vec<EffortCostPerLanded> = buckets
        .into_iter()
        .map(|(effort, (landed, totals))| {
            let per = if landed > 0 { totals.cost_usd.map(|c| c / f64::from(landed)) } else { None };
            EffortCostPerLanded { effort, landed_threads: landed, total: totals, cost_usd_per_landed: per }
        })
        .collect();
    by_effort.sort_by(|a, b| effort_rank(&a.effort).cmp(&effort_rank(&b.effort)).then(a.effort.cmp(&b.effort)));

    CostPerLanded { landed_threads, total, cost_usd_per_landed, by_effort }
}

/// One project's usage, for the cross-project summary in Loom Settings.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct ProjectUsage {
    pub slug: String,
    pub name: String,
    pub totals: Totals,
}

/// The time windows Loom Settings offers, with their length in seconds (`None` = all time).
pub const WINDOWS: [(&str, Option<i64>); 3] = [("24 hours", Some(86_400)), ("7 days", Some(7 * 86_400)), ("All time", None)];

/// One window of [`WINDOWS`]: its total, split by model and by what spent it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Window {
    pub total: Totals,
    /// Biggest spender first.
    pub models: Vec<(String, Totals)>,
    pub scopes: Vec<(String, Totals)>,
}

/// Every window of [`WINDOWS`] over `rows`, in that order.
pub fn windows(rows: &[UsageRow], now: i64) -> Vec<Window> {
    WINDOWS
        .iter()
        .map(|&(_, len)| {
            let mut total = Totals::default();
            let mut models: BTreeMap<String, Totals> = BTreeMap::new();
            let mut scopes: BTreeMap<String, Totals> = BTreeMap::new();
            for r in rows.iter().filter(|r| len.is_none_or(|len| r.ts >= now - len)) {
                total.add(r);
                models.entry(loom_engine::model_display(&r.provider, &r.model)).or_default().add(r);
                scopes.entry(r.scope.to_string()).or_default().add(r);
            }
            let ranked = |m: BTreeMap<String, Totals>| {
                let mut v: Vec<(String, Totals)> = m.into_iter().collect();
                v.sort_by(|a, b| b.1.cost_usd.unwrap_or(0.0).total_cmp(&a.1.cost_usd.unwrap_or(0.0)).then(b.1.tokens().cmp(&a.1.tokens())));
                v
            };
            Window { total, models: ranked(models), scopes: ranked(scopes) }
        })
        .collect()
}

/// Totals per project (from each project's usage rows) and across all of them. Sorted by cost,
/// then by tokens, then by name; projects with no rows are kept, at zero.
pub fn by_project(items: impl IntoIterator<Item = (String, String, Vec<UsageRow>)>) -> (Vec<ProjectUsage>, Totals) {
    let mut all = Totals::default();
    let mut out: Vec<ProjectUsage> = items
        .into_iter()
        .map(|(slug, name, rows)| {
            let (_, totals) = summarize(&rows);
            for r in &rows {
                all.add(r);
            }
            ProjectUsage { slug, name, totals }
        })
        .collect();
    out.sort_by(|a, b| {
        let cost = |p: &ProjectUsage| p.totals.cost_usd.unwrap_or(0.0);
        cost(b).total_cmp(&cost(a)).then(b.totals.tokens().cmp(&a.totals.tokens())).then(a.name.cmp(&b.name))
    });
    (out, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cumulative_totals_across_resume_become_per_turn_deltas() {
        // The plan's own probe: one session, three separate processes.
        let mut cp = 0.0;
        let seen = [0.00072, 0.00093, 0.00111];
        let deltas: Vec<f64> = seen.iter().map(|t| cost_delta(&mut cp, Some(*t)).unwrap()).collect();
        assert!((deltas[0] - 0.00072).abs() < 1e-9);
        assert!((deltas[1] - 0.00021).abs() < 1e-9);
        assert!((deltas[2] - 0.00018).abs() < 1e-9);
        let sum: f64 = deltas.iter().sum();
        assert!((sum - 0.00111).abs() < 1e-9, "deltas sum to the final cumulative, not 0.00276");
    }

    #[test]
    fn unknown_cost_stays_unknown_and_resets_start_a_new_lineage() {
        let mut cp = 0.5;
        assert_eq!(cost_delta(&mut cp, None), None);
        assert_eq!(cp, 0.5);
        assert_eq!(cost_delta(&mut cp, Some(0.1)), Some(0.1));
        assert_eq!(cp, 0.1);
        assert_eq!(cost_delta(&mut cp, Some(f64::NAN)), None);
        assert_eq!(cost_delta(&mut cp, Some(0.1)), Some(0.0), "a repeated total is never negative");
    }

    #[test]
    fn summaries_split_coordinator_and_threads() {
        let u = TurnUsage { input: 100, output: 20, cache_read: 1000, cache_write: 50, ..TurnUsage::default() };
        let rows = vec![
            row(1, "coordinator", None, "claude", "opus", &u, Some(0.0005)),
            row(2, "thread", Some("t-0001"), "claude", "opus", &u, Some(0.001)),
            row(3, "thread", Some("t-0001"), "claude", "opus", &u, None),
            row(4, "advisor", Some("t-0001"), "pi", "anthropic/claude-opus-5-5", &u, Some(0.002)),
        ];
        let (by, all) = summarize(&rows);
        assert_eq!(by["coordinator"].turns, 1);
        assert_eq!(by["coordinator"].unpriced_turns, 0);
        assert_eq!(by["coordinator"].coverage(), Coverage::Priced);
        assert_eq!(by["t-0001"].turns, 3);
        assert_eq!(by["t-0001"].unpriced_turns, 1);
        assert_eq!(by["t-0001"].coverage(), Coverage::Partial);
        assert_eq!(by["t-0001"].input, 300);
        assert!((by["t-0001"].cost_usd.unwrap() - 0.003).abs() < 1e-9);
        assert_eq!(all.tokens(), 4 * 1170);
        assert_eq!(all.unpriced_turns, 1);
        assert_eq!(all.coverage(), Coverage::Partial);
    }

    #[test]
    fn coverage_distinguishes_priced_partial_and_unpriced() {
        let u = TurnUsage { input: 50, output: 10, ..TurnUsage::default() };
        assert_eq!(Totals::default().coverage(), Coverage::Priced);

        let (_, all_priced) = summarize(&[row(1, "thread", Some("t-1"), "pi", "m", &u, Some(0.5))]);
        assert_eq!(all_priced.unpriced_turns, 0);
        assert_eq!(all_priced.coverage(), Coverage::Priced);

        let (_, all_unpriced) = summarize(&[
            row(1, "thread", Some("t-1"), "pi", "m", &u, None),
            row(2, "thread", Some("t-1"), "pi", "m", &u, None),
        ]);
        assert_eq!(all_unpriced.turns, 2);
        assert_eq!(all_unpriced.unpriced_turns, 2);
        assert_eq!(all_unpriced.cost_usd, None);
        assert_eq!(all_unpriced.coverage(), Coverage::Unpriced);

        let (_, mixed) = summarize(&[
            row(1, "thread", Some("t-1"), "pi", "m", &u, Some(1.42)),
            row(2, "thread", Some("t-1"), "pi", "m", &u, None),
            row(3, "thread", Some("t-1"), "pi", "m", &u, None),
        ]);
        assert_eq!(mixed.turns, 3);
        assert_eq!(mixed.unpriced_turns, 2);
        assert!((mixed.cost_usd.unwrap() - 1.42).abs() < 1e-9);
        assert_eq!(mixed.coverage(), Coverage::Partial);
    }

    enum TestLanded {
        None,
        Git,
        PrMerged,
    }

    fn make_landed_test_thread(id: &str, kind: ThreadKind, state: ThreadState, landed: TestLanded) -> ThreadMeta {
        use crate::model::Workspace;
        use crate::pr::PullRequest;
        let mut t = ThreadMeta {
            id: id.into(),
            state,
            workspace: match kind {
                ThreadKind::Code => Workspace::InRepo { repo: "loom".into(), base: "main".into() },
                ThreadKind::Research => Workspace::Research,
            },
            ..ThreadMeta::default()
        };
        match landed {
            TestLanded::None => {}
            TestLanded::Git => t.git.landed = true,
            TestLanded::PrMerged => {
                t.pr = Some(PullRequest {
                    comments: Vec::new(),
                    number: 10, url: String::new(), state: PrState::Merged, review: None, head: None,
                    checked: 0, mergeable: None, base_ref: None, head_ref: None,
                    failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0,
                });
            }
        }
        t
    }

    #[test]
    fn cost_per_landed_joins_all_project_spend_against_merged_code_threads() {
        let u = TurnUsage { input: 100, output: 20, ..TurnUsage::default() };
        let threads = vec![
            make_landed_test_thread("t-0001", ThreadKind::Code, ThreadState::Resolved { at: Some(10), why: "Merged".into() }, TestLanded::Git),
            make_landed_test_thread("t-0002", ThreadKind::Code, ThreadState::Resolved { at: Some(20), why: "Merged PR #10 on GitHub".into() }, TestLanded::PrMerged),
            make_landed_test_thread("t-0003", ThreadKind::Code, ThreadState::Failed { why: "boom".into(), retry: None }, TestLanded::None),
            make_landed_test_thread("t-0004", ThreadKind::Code, ThreadState::Resolved { at: Some(30), why: "abandoned".into() }, TestLanded::None),
            make_landed_test_thread("t-0005", ThreadKind::Research, ThreadState::Resolved { at: Some(40), why: "Merged".into() }, TestLanded::Git),
        ];
        let rows = vec![
            row(1, "coordinator", None, "pi", "m", &u, Some(0.50)),
            row(2, "advisor", None, "pi", "m", &u, Some(0.30)),
            row(3, "thread", Some("t-0001"), "pi", "m", &u, Some(1.00)),
            row(4, "thread", Some("t-0002"), "pi", "m", &u, Some(0.60)),
            row(5, "thread", Some("t-0003"), "pi", "m", &u, Some(0.40)),
            row(6, "thread", Some("t-0004"), "pi", "m", &u, None),
        ];
        let cpl = cost_per_landed(&rows, &threads);
        assert_eq!(cpl.landed_threads, 2);
        assert_eq!(cpl.total.turns, 6);
        assert_eq!(cpl.total.unpriced_turns, 1);
        assert_eq!(cpl.coverage(), Coverage::Partial);
        assert!((cpl.cost_usd_per_landed.unwrap() - 1.40).abs() < 1e-9);

        let no_landed = cost_per_landed(&rows, &threads[2..]);
        assert_eq!((no_landed.landed_threads, no_landed.cost_usd_per_landed), (0, None));

        let unpriced_rows = vec![row(1, "thread", Some("t-0001"), "pi", "m", &u, None)];
        let unpriced = cost_per_landed(&unpriced_rows, &threads[..1]);
        assert_eq!((unpriced.landed_threads, unpriced.cost_usd_per_landed, unpriced.coverage()), (1, None, Coverage::Unpriced));
    }

    #[test]
    fn usage_adds_up_by_project_and_keeps_projects_with_none() {
        let u = TurnUsage { input: 10, output: 5, ..TurnUsage::default() };
        let a = vec![row(1, "coordinator", None, "pi", "m", &u, Some(0.25)), row(2, "thread", Some("t-0001"), "pi", "m", &u, Some(0.5))];
        let b = vec![row(3, "thread", Some("t-0001"), "pi", "m", &u, None)];
        let (rows, total) = by_project([("b".into(), "Beta".into(), b), ("empty".into(), "Empty".into(), Vec::new()), ("a".into(), "Alpha".into(), a)]);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta", "Empty"], "cost first, then tokens; an empty project stays at zero");
        assert_eq!(rows[0].totals.turns, 2);
        assert_eq!(rows[0].totals.cost_usd, Some(0.75));
        assert_eq!(rows[1].totals.cost_usd, None, "unknown cost is not zero");
        assert_eq!(rows[2].totals, Totals::default());
        assert_eq!((total.turns, total.tokens(), total.cost_usd), (3, 45, Some(0.75)));
        let (none, zero) = by_project(Vec::new());
        assert!(none.is_empty());
        assert_eq!(zero, Totals::default());
    }

    #[test]
    fn legacy_usage_rows_deserialize_with_none_telemetry_and_new_rows_round_trip() {
        use crate::model::RoutedBy;

        // Pre-Phase-1 usage.jsonl row without effort, duration_ms, or routed_by.
        let legacy_json = r#"{"ts":1700000000,"scope":"thread","thread":"t-0001","provider":"pi","model":"anthropic/claude-opus-5-5","input":1200,"output":300,"cache_read":5000,"cache_write":100,"cost_usd":0.42}"#;
        let legacy: UsageRow = serde_json::from_str(legacy_json).expect("legacy row must deserialize");
        assert_eq!(legacy.effort, None);
        assert_eq!(legacy.duration_ms, None);
        assert_eq!(legacy.routed_by, None);
        // Omitted fields stay omitted when re-serialized.
        let reserialized = serde_json::to_string(&legacy).unwrap();
        assert!(!reserialized.contains("effort"));
        assert!(!reserialized.contains("duration_ms"));
        assert!(!reserialized.contains("routed_by"));

        // Phase-1 rows round-trip all four RoutedBy variants and normalize effort.
        let u = TurnUsage { input: 50, output: 10, ..TurnUsage::default() };
        for (variant, expected) in [
            (RoutedBy::Default, "default"),
            (RoutedBy::Coordinator, "coordinator"),
            (RoutedBy::User, "user"),
            (RoutedBy::Escalated, "escalated"),
        ] {
            let r = row(10, "thread", Some("t-0002"), "pi", "m", &u, Some(0.15)).with_telemetry(Some(" High "), Some(4_321), Some(variant));
            assert_eq!(r.effort.as_deref(), Some("high"));
            assert_eq!(r.duration_ms, Some(4_321));
            assert_eq!(r.routed_by, Some(variant));
            let s = serde_json::to_string(&r).unwrap();
            assert!(s.contains(&format!("\"routed_by\":\"{expected}\"")), "{s}");
            let back: UsageRow = serde_json::from_str(&s).unwrap();
            assert_eq!(back, r);
        }

        // Blank effort normalizes to None.
        let blank = row(11, "thread", Some("t-0002"), "pi", "m", &u, None).with_telemetry(Some("   "), None, Some(RoutedBy::Default));
        assert_eq!(blank.effort, None);
    }

    #[test]
    fn cost_per_landed_segments_by_effort_in_canonical_order() {
        use crate::model::{RoutedBy, Workspace};

        let u = TurnUsage { input: 100, output: 20, ..TurnUsage::default() };
        let make_thread = |id: &str, effort: &str, state: ThreadState, landed: bool| {
            let mut t = ThreadMeta {
                id: id.into(),
                effort: effort.into(),
                state,
                workspace: Workspace::InRepo { repo: "loom".into(), base: "main".into() },
                ..ThreadMeta::default()
            };
            t.git.landed = landed;
            t
        };

        let threads = vec![
            make_thread("t-0001", "low", ThreadState::Resolved { at: Some(10), why: "Merged".into() }, true),
            make_thread("t-0002", "high", ThreadState::Resolved { at: Some(20), why: "Merged".into() }, true),
            // Failed thread at high: spend counts in high's numerator, not landed denominator.
            make_thread("t-0003", "high", ThreadState::Failed { why: "err".into(), retry: None }, false),
            // Active thread at medium with no landed threads yet.
            make_thread("t-0004", "medium", ThreadState::Working, false),
        ];

        let rows = vec![
            // Coordinator overhead stays in project total, not in thread-effort buckets.
            row(1, "coordinator", None, "pi", "neon", &u, Some(0.10)).with_telemetry(Some("low"), Some(800), Some(RoutedBy::Default)),
            // t-0001 (low): 2 turns (one recorded, one legacy falling back to thread effort).
            row(2, "thread", Some("t-0001"), "pi", "opus", &u, Some(0.20)).with_telemetry(Some("low"), Some(2_000), Some(RoutedBy::Coordinator)),
            row(3, "thread", Some("t-0001"), "pi", "opus", &u, Some(0.30)),
            // t-0002 (high): 1 priced + 1 unpriced turn.
            row(4, "thread", Some("t-0002"), "pi", "opus", &u, Some(1.00)).with_telemetry(Some("high"), Some(6_000), Some(RoutedBy::User)),
            row(5, "advisor", Some("t-0002"), "pi", "opus", &u, None).with_telemetry(Some("high"), Some(4_000), Some(RoutedBy::Default)),
            // t-0003 (failed, high): 1 turn.
            row(6, "thread", Some("t-0003"), "pi", "opus", &u, Some(0.60)).with_telemetry(Some("high"), Some(5_000), Some(RoutedBy::Escalated)),
            // t-0004 (active, medium): 1 turn, 0 landed.
            row(7, "thread", Some("t-0004"), "pi", "opus", &u, Some(0.45)).with_telemetry(Some("medium"), Some(3_000), Some(RoutedBy::Default)),
        ];

        let cpl = cost_per_landed(&rows, &threads);
        assert_eq!(cpl.landed_threads, 2);
        // Project total includes coordinator ($0.10 + $0.50 + $1.00 + $0.60 + $0.45 = $2.65).
        assert!((cpl.total.cost_usd.unwrap() - 2.65).abs() < 1e-9);
        assert_eq!(cpl.total.timed_turns, 6);
        assert_eq!(cpl.total.avg_duration_ms(), Some(20_800 / 6));

        let order: Vec<&str> = cpl.by_effort.iter().map(|e| e.effort.as_str()).collect();
        assert_eq!(order, ["low", "medium", "high"], "canonical effort order");

        let low = &cpl.by_effort[0];
        assert_eq!(low.landed_threads, 1);
        assert_eq!(low.total.turns, 2);
        assert_eq!(low.coverage(), Coverage::Priced);
        assert!((low.cost_usd_per_landed.unwrap() - 0.50).abs() < 1e-9);
        assert_eq!(low.total.avg_duration_ms(), Some(2_000));

        let med = &cpl.by_effort[1];
        assert_eq!(med.landed_threads, 0);
        assert_eq!(med.total.turns, 1);
        assert!((med.total.cost_usd.unwrap() - 0.45).abs() < 1e-9);
        assert_eq!(med.cost_usd_per_landed, None);

        let high = &cpl.by_effort[2];
        assert_eq!(high.landed_threads, 1);
        assert_eq!(high.total.turns, 3);
        assert_eq!(high.total.unpriced_turns, 1);
        assert_eq!(high.coverage(), Coverage::Partial);
        // $1.00 + $0.60 = $1.60 / 1 landed = $1.60
        assert!((high.cost_usd_per_landed.unwrap() - 1.60).abs() < 1e-9);
        assert_eq!(high.total.avg_duration_ms(), Some(5_000));
    }

    #[test]
    fn cost_per_landed_mid_thread_effort_switch_splits_spend_and_credits_final_effort() {
        use crate::model::{RoutedBy, Workspace};

        let u = TurnUsage { input: 50, output: 10, ..TurnUsage::default() };
        let mut t = ThreadMeta {
            id: "t-0001".into(),
            effort: "high".into(),
            state: ThreadState::Resolved { at: Some(30), why: "Merged".into() },
            workspace: Workspace::InRepo { repo: "loom".into(), base: "main".into() },
            ..ThreadMeta::default()
        };
        t.git.landed = true;

        // Turn 1 ran at low (or a low-effort handoff summary), turn 2 switched to high and landed.
        let rows = vec![
            row(1, "thread", Some("t-0001"), "pi", "opus", &u, Some(0.25)).with_telemetry(Some("low"), Some(1_000), Some(RoutedBy::Default)),
            row(2, "thread", Some("t-0001"), "pi", "opus", &u, Some(1.50)).with_telemetry(Some("high"), Some(4_000), Some(RoutedBy::User)),
        ];

        let cpl = cost_per_landed(&rows, &[t]);
        assert_eq!(cpl.landed_threads, 1);
        assert!((cpl.cost_usd_per_landed.unwrap() - 1.75).abs() < 1e-9);
        assert_eq!(cpl.by_effort.len(), 2);

        let low = &cpl.by_effort[0];
        assert_eq!((low.effort.as_str(), low.landed_threads, low.total.turns), ("low", 0, 1));
        assert!((low.total.cost_usd.unwrap() - 0.25).abs() < 1e-9);
        assert_eq!(low.cost_usd_per_landed, None);

        let high = &cpl.by_effort[1];
        assert_eq!((high.effort.as_str(), high.landed_threads, high.total.turns), ("high", 1, 1));
        assert!((high.cost_usd_per_landed.unwrap() - 1.50).abs() < 1e-9);
    }

    #[test]
    fn cost_per_landed_attributes_advisor_spend_to_reviewed_thread_effort() {
        use crate::model::{RoutedBy, Workspace};

        let u = TurnUsage { input: 50, output: 10, ..TurnUsage::default() };
        let mut t = ThreadMeta {
            id: "t-0001".into(),
            effort: "low".into(),
            state: ThreadState::Resolved { at: Some(30), why: "Merged".into() },
            workspace: Workspace::InRepo { repo: "loom".into(), base: "main".into() },
            ..ThreadMeta::default()
        };
        t.git.landed = true;

        // Thread worked & landed at low; Advisor reviewed it at high.
        let rows = vec![
            row(1, "thread", Some("t-0001"), "pi", "opus", &u, Some(0.40)).with_telemetry(Some("low"), Some(2_000), Some(RoutedBy::Coordinator)),
            row(2, "advisor", Some("t-0001"), "pi", "opus", &u, Some(0.30)).with_telemetry(Some("high"), Some(3_000), Some(RoutedBy::Default)),
        ];

        let cpl = cost_per_landed(&rows, &[t]);
        assert_eq!(cpl.by_effort.len(), 1, "advisor spend must land in the reviewed thread's low bucket, not a separate high bucket");
        let low = &cpl.by_effort[0];
        assert_eq!((low.effort.as_str(), low.landed_threads, low.total.turns), ("low", 1, 2));
        assert!((low.cost_usd_per_landed.unwrap() - 0.70).abs() < 1e-9);
    }

    #[test]
    fn legacy_usage_row_deserializes_without_context_fields() {
        let legacy = r#"{"ts":10,"scope":"thread","thread":"t-0001","provider":"pi","model":"opus","input":100,"output":20,"cache_read":900,"cache_write":0,"cost_usd":0.12}"#;
        let parsed: UsageRow = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.context_tokens, None);
        assert_eq!(parsed.context_window, None);
        let s = thread_context_summary(&[parsed], "t-0001").unwrap();
        assert_eq!(s.latest_context_tokens, None);
        assert_eq!(s.context_window, None);
        assert_eq!(s.latest_fill_pct, None);
        assert!((s.latest_cache_hit_pct.unwrap() - 90.0).abs() < 1e-3);
        assert!((s.session_cache_hit_pct.unwrap() - 90.0).abs() < 1e-3);
    }

    #[test]
    fn thread_context_summary_computes_fill_and_cache_and_excludes_advisor_from_fill() {
        let u1 = TurnUsage { input: 2_000, output: 500, cache_read: 8_000, cache_write: 0, context_window: Some(200_000), last_context_tokens: Some(10_500), ..TurnUsage::default() };
        let u2 = TurnUsage { input: 1_000, output: 400, cache_read: 18_000, cache_write: 1_000, context_window: Some(200_000), last_context_tokens: Some(160_000), ..TurnUsage::default() };
        let u_adv = TurnUsage { input: 50_000, output: 1_000, cache_read: 0, cache_write: 0, context_window: Some(100_000), last_context_tokens: Some(95_000), ..TurnUsage::default() };
        let rows = vec![
            row(1, "coordinator", None, "pi", "gemini", &u1, Some(0.05)),
            row(2, "thread", Some("t-0001"), "pi", "opus", &u1, Some(0.20)),
            row(3, "thread", Some("t-0001"), "pi", "opus", &u2, Some(0.35)),
            row(4, "advisor", Some("t-0001"), "pi", "sonnet", &u_adv, Some(0.15)),
            row(5, "advisor", Some("t-0002"), "pi", "sonnet", &u_adv, Some(0.15)),
        ];
        // Advisor-only thread returns None (0 thread usage rows).
        assert!(thread_context_summary(&rows, "t-0002").is_none());
        assert!(thread_context_summary(&rows, "t-9999").is_none());

        let s = thread_context_summary(&rows, "t-0001").unwrap();
        assert_eq!(s.latest_context_tokens, Some(160_000));
        assert_eq!(s.context_window, Some(200_000));
        assert!((s.latest_fill_pct.unwrap() - 80.0).abs() < 1e-3);
        // Latest thread row cache hit: 18_000 / (1_000 + 18_000 + 1_000) = 90%.
        assert!((s.latest_cache_hit_pct.unwrap() - 90.0).abs() < 1e-3);
        // Session thread cache hit (excludes advisor): (8_000 + 18_000) / (3_000 + 26_000 + 1_000) = 26/30 = 86.666%.
        assert!((s.session_cache_hit_pct.unwrap() - (26_000.0 / 30_000.0 * 100.0)).abs() < 1e-2);
        // Total cost includes advisor ($0.20 + $0.35 + $0.15 = $0.70).
        assert!((s.totals.cost_usd.unwrap() - 0.70).abs() < 1e-9);
        assert_eq!(s.totals.turns, 3);

        // Zero cache denominator yields None.
        let zero = TurnUsage { input: 0, output: 10, cache_read: 0, cache_write: 0, context_window: Some(100_000), last_context_tokens: Some(10), ..TurnUsage::default() };
        let zrow = row(6, "thread", Some("t-0003"), "pi", "opus", &zero, None);
        let zs = thread_context_summary(&[zrow], "t-0003").unwrap();
        assert_eq!(zs.latest_cache_hit_pct, None);
        assert_eq!(zs.session_cache_hit_pct, None);
    }

    #[test]
    fn usage_row_phase_roundtrip_and_legacy_default() {
        let u = TurnUsage { input: 100, output: 20, ..TurnUsage::default() };
        let r = row(10, "thread", Some("t-0001"), "pi", "opus", &u, Some(0.5))
            .with_telemetry(Some("high"), Some(12_000), None)
            .with_phase(Some(TurnPhase::VerificationFix));
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"phase\":\"verification_fix\""), "{json}");
        let back: UsageRow = serde_json::from_str(&json).unwrap();
        assert_eq!(back.phase, Some(TurnPhase::VerificationFix));

        let legacy: UsageRow = serde_json::from_str(
            r#"{"ts":1,"scope":"thread","thread":"t-1","provider":"pi","model":"m","input":1,"output":1,"cache_read":0,"cache_write":0,"cost_usd":null}"#,
        )
        .unwrap();
        assert_eq!(legacy.phase, None);
    }

    #[test]
    fn pipeline_event_roundtrip_and_summarize() {
        let events = vec![
            PipelineEvent::new("t-0001", TurnPhase::Worker, "coordinator", 60_000, PipelineOutcome::Resolved).with_cost(Some(0.80)),
            PipelineEvent {
                ts: 101,
                preset: Some("balanced".into()),
                risk_tier: Some("medium".into()),
                ..PipelineEvent::new("t-0001", TurnPhase::Advisor, "autopilot", 4_200, PipelineOutcome::Resolved)
                    .with_cost(Some(0.15))
                    .with_findings_delta(Some((2, 0)))
            },
            PipelineEvent::new("t-0001", TurnPhase::Rebase, "autopilot_at_land", 0, PipelineOutcome::Skipped).with_cost(Some(0.0)),
            PipelineEvent::new("t-0001", TurnPhase::Rebase, "host_rebase", 180, PipelineOutcome::Superseded).with_cost(Some(0.0)),
            PipelineEvent::new("t-0001", TurnPhase::Gate, "land", 25, PipelineOutcome::Churn).with_cost(Some(0.0)),
        ];
        let encoded = serde_json::to_string(&events[1]).unwrap();
        assert!(encoded.contains("\"findings_delta\":[2,0]"), "{encoded}");
        assert!(encoded.contains("\"outcome\":\"resolved\""), "{encoded}");
        let (by, all) = summarize_pipeline(&events);
        assert_eq!(all.runs, 5);
        assert_eq!(all.duration_ms, 64_405);
        assert!((all.cost_usd.unwrap() - 0.95).abs() < 1e-9);
        assert_eq!((all.resolved, all.churn, all.superseded, all.skipped), (2, 1, 1, 1));
        assert_eq!(by[&TurnPhase::Rebase].runs, 2);
        assert_eq!((by[&TurnPhase::Rebase].skipped, by[&TurnPhase::Rebase].superseded), (1, 1));
    }
}
