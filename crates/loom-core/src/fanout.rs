//! Fan-out compare (Q2), the pure parts: the worker ceiling with its one exception, what a
//! compare card holds, and how a diff is counted. The hub side is `hub/fanout.rs`.
//!
//! The ceiling is safety-critical. [`HARD_MAX_PARALLEL`] stays 2. The only exception: a member
//! of an *active* fan-out group may start while fewer than [`FANOUT_MAX_PARALLEL`] workers run in
//! total (app-wide, so two projects can never stack exceptions past 4), and the project's own cap
//! is lifted to 4 for it. Every other thread still needs fewer than 2 running in total.

use crate::model::{FANOUT_MAX_PARALLEL, HARD_MAX_PARALLEL, ThreadState};
use serde::{Deserialize, Serialize};

/// May a thread take a worker slot now? `total` counts every running worker in the app,
/// `in_project` those of the thread's project, `project_cap` is that project's own cap (at most
/// 2), and `member` says the thread belongs to a fan-out group that is still active.
pub fn may_start(total: usize, in_project: usize, project_cap: usize, member: bool) -> bool {
    if member {
        total < FANOUT_MAX_PARALLEL && in_project < FANOUT_MAX_PARALLEL
    } else {
        total < HARD_MAX_PARALLEL && in_project < project_cap.min(HARD_MAX_PARALLEL)
    }
}

/// One candidate of a fan-out, as the compare view shows it. Computed by the hub from git and
/// the thread's own record; the UI only draws it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub tid: String,
    pub title: String,
    /// Attempt number, 1-based.
    pub index: usize,
    pub state: ThreadState,
    pub reason: String,
    /// Lines added and removed against the pinned base (committed, uncommitted and untracked).
    pub additions: usize,
    pub deletions: usize,
    pub files: Vec<String>,
    /// The thread's final report summary (empty until it reports).
    pub summary: String,
    /// Seconds spent in turns, the turn in flight included.
    pub elapsed_secs: i64,
    /// Sum of the thread's usage rows; `None` when its provider reported no cost.
    pub cost_usd: Option<f64>,
    pub branch: String,
    /// Commits on the branch, and whether there are uncommitted changes.
    pub ahead: u32,
    pub dirty: bool,
    pub archived: bool,
    /// The worktree is gone (archived), so the numbers come from its last checkpoint.
    pub from_checkpoint: bool,
    /// What archiving did, in words.
    pub note: String,
    pub winner: bool,
    /// Why this candidate cannot be picked right now (`None` = it can).
    pub pick_block: Option<String>,
    /// Why the guarded merge would refuse it as things stand (uncommitted changes, the main
    /// checkout not clean or not on the base branch). Picking is still offered: the merge itself
    /// refuses, says why, and nothing is archived.
    pub merge_note: Option<String>,
}

/// Count a unified diff: lines added, lines removed, and the files it touches (sorted, unique).
pub fn diff_stat(diff: &str) -> (usize, usize, Vec<String>) {
    let (mut adds, mut dels, mut files) = (0, 0, Vec::new());
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/<path> b/<path>`; for a new file shown against /dev/null both name the file.
            if let Some(i) = rest.find(" b/") {
                files.push(rest[i + 3..].to_owned());
            }
        } else if line.starts_with("+++") || line.starts_with("---") {
            continue;
        } else if line.starts_with('+') {
            adds += 1;
        } else if line.starts_with('-') {
            dels += 1;
        }
    }
    files.sort();
    files.dedup();
    (adds, dels, files)
}

/// "4m 12s", "1h 03m", "12s".
pub fn elapsed_words(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// "$0.42", or the words for a provider that reports no cost.
pub fn cost_words(cost: Option<f64>) -> String {
    match cost {
        Some(c) if c < 0.01 && c > 0.0 => format!("${c:.4}"),
        Some(c) => format!("${c:.2}"),
        None => "cost not reported".to_owned(),
    }
}

/// A fan-out's title from its prompt when none was given: the first line, short.
pub fn title_from(prompt: &str) -> String {
    let first = prompt.trim().lines().next().unwrap_or("").trim();
    crate::model::clip(first, 48)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_a_fan_out_the_ceiling_is_two_and_the_project_cap_holds() {
        assert!(may_start(0, 0, 2, false) && may_start(1, 1, 2, false));
        assert!(!may_start(2, 0, 2, false), "two running anywhere: no third");
        assert!(!may_start(1, 1, 1, false), "a project capped at 1");
        assert!(!may_start(0, 2, 9, false), "a project cap above 2 is clamped");
    }

    #[test]
    fn members_of_an_active_group_may_use_up_to_four_and_never_more() {
        for total in 0..4 {
            assert!(may_start(total, total, 1, true), "member with {total} running");
        }
        assert!(!may_start(4, 4, 2, true), "four running: no fifth, even for a member");
        assert!(!may_start(4, 0, 2, true), "four elsewhere (two projects) cannot stack past four");
        // A non-member while three fan-out members run waits until fewer than two run.
        assert!(!may_start(3, 3, 2, false) && !may_start(2, 2, 2, false) && may_start(1, 1, 2, false));
    }

    #[test]
    fn a_diff_is_counted_by_lines_and_files() {
        let d = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n-old\n+new\n+more\n diff --git not a header\ndiff --git a/new/n.md b/new/n.md\nnew file mode 100644\n--- /dev/null\n+++ b/new/n.md\n@@ -0,0 +1 @@\n+hi\n";
        assert_eq!(diff_stat(d), (3, 1, vec!["a.txt".to_owned(), "new/n.md".to_owned()]));
        assert_eq!(diff_stat(""), (0, 0, vec![]));
    }

    #[test]
    fn words_for_time_and_cost() {
        assert_eq!(elapsed_words(12), "12s");
        assert_eq!(elapsed_words(252), "4m 12s");
        assert_eq!(elapsed_words(3780), "1h 03m");
        assert_eq!(cost_words(Some(0.4213)), "$0.42");
        assert_eq!(cost_words(Some(0.0005)), "$0.0005");
        assert_eq!(cost_words(None), "cost not reported");
        assert_eq!(title_from("  Speed up the parser\nmore detail"), "Speed up the parser");
    }
}
