//! Usage truth (amendment A2). Token counts come from each turn's own `result.usage` and may be
//! summed. Cost is different: the provider reports a counter that is cumulative for the native
//! session and keeps growing across `--resume`, so a turn's cost is the delta against a checkpoint
//! persisted with the thread. Raw cumulative values are never summed.

use crate::model::UsageRow;
use loom_engine::TurnUsage;
use std::collections::BTreeMap;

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
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub turns: u32,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Sum of per-turn deltas. `None` when no row reported a cost.
    pub cost_usd: Option<f64>,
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
        }
    }
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// Per-scope totals: key `coordinator` or the thread id. Plus the grand total.
pub fn summarize(rows: &[UsageRow]) -> (BTreeMap<String, Totals>, Totals) {
    let mut by: BTreeMap<String, Totals> = BTreeMap::new();
    let mut all = Totals::default();
    for r in rows {
        let key = match (&*r.scope, &r.thread) {
            ("thread", Some(t)) => t.clone(),
            _ => "coordinator".to_owned(),
        };
        by.entry(key).or_default().add(r);
        all.add(r);
    }
    (by, all)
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
        ];
        let (by, all) = summarize(&rows);
        assert_eq!(by["coordinator"].turns, 1);
        assert_eq!(by["t-0001"].turns, 2);
        assert_eq!(by["t-0001"].input, 200);
        assert_eq!(by["t-0001"].cost_usd, Some(0.001));
        assert_eq!(all.tokens(), 3 * 1170);
    }
}
