//! Pure file-overlap telemetry, clustering, and recommended landing order for the Coordinator
//! Land Queue.
//!
//! When two or more threads in a project have open pull requests or are Land-ready, this module
//! computes pairwise modified-file overlaps (within the same `(repo, base)`), clusters overlapping
//! threads into connected components, and produces a deterministic recommended landing order using
//! thread titles (never raw `t-NNNN` IDs in user-facing labels).
//!
//! Also provides [`LandQueuePlan::rebase_wait_predecessor`] so opt-in "Land in order" sequencing
//! can tell Auto-pilot (`RebasePolicy::AtLand`) to wait before rebasing a conflicting PR until its
//! preceding overlapping PR merges. Every merge remains strictly human-gated.

use crate::model::{AfterLink, ThreadMeta};
use crate::readiness::{self, Conflict};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Input telemetry for one candidate thread in the Land Queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LandQueueCandidate {
    pub tid: String,
    pub title: String,
    pub repo: String,
    pub base: String,
    pub created: i64,
    pub pr_number: Option<u64>,
    pub conflicting: bool,
    pub dirty: bool,
    pub after: Vec<String>,
    /// Sorted, deduplicated relative paths modified by this worktree against its base.
    pub files: Vec<String>,
}

/// One thread's position and overlap context in the recommended landing order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandQueueEntry {
    pub tid: String,
    /// Human-readable thread title (always rendered in GUI instead of raw `tid`).
    pub title: String,
    /// 1-based recommended landing position.
    pub rank: usize,
    /// Cluster index inside [`LandQueuePlan::clusters`], or `None` when independent (zero overlaps).
    pub cluster_id: Option<usize>,
    /// Immediate overlapping predecessor in the same cluster that should land first.
    pub wait_for_tid: Option<String>,
    /// Title of `wait_for_tid` (never raw ID).
    pub wait_for_title: Option<String>,
    /// Modified files shared with `wait_for_tid` (or with earlier cluster members if transitively linked).
    pub shared_with_prev: Vec<String>,
    /// Total modified files in this worktree against its base.
    pub file_count: usize,
    pub pr_number: Option<u64>,
    pub conflicting: bool,
}

/// Connected component of 2+ threads that share at least one modified file in the same `(repo, base)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlapCluster {
    pub id: usize,
    pub repo: String,
    pub base: String,
    /// Member thread IDs in recommended landing order.
    pub member_tids: Vec<String>,
    /// Sorted union of files modified by two or more threads in this cluster.
    pub shared_files: Vec<String>,
    /// Number of overlapping thread pairs in this cluster.
    pub pair_count: usize,
}

/// Computed Land Queue & Overlap Map for one project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandQueuePlan {
    /// Recommended landing order across all candidates (empty when `< 2` candidates).
    pub order: Vec<LandQueueEntry>,
    /// Overlap clusters of 2+ threads sharing modified files.
    pub clusters: Vec<OverlapCluster>,
    /// Total candidate threads considered (open PRs + Land-ready threads).
    pub candidate_count: usize,
}

impl LandQueuePlan {
    /// True when the Coordinator board should surface the Land Queue (`>= 2` candidates).
    /// Enforces SG-1: zero extra chrome when 0–1 PRs are ready.
    pub fn is_visible(&self) -> bool {
        self.order.len() >= 2
    }

    /// True when at least one overlap cluster exists.
    pub fn has_overlaps(&self) -> bool {
        !self.clusters.is_empty()
    }

    /// Total unique shared files across all overlap clusters.
    pub fn total_shared_files(&self) -> usize {
        self.clusters.iter().map(|c| c.shared_files.len()).sum()
    }

    /// Look up one thread's entry in the recommended order.
    pub fn entry(&self, tid: &str) -> Option<&LandQueueEntry> {
        self.order.iter().find(|e| e.tid == tid)
    }

    /// When "Land in order" is enabled, returns the `(tid, title)` of the overlapping predecessor
    /// that Auto-pilot (`RebasePolicy::AtLand`) should wait for before rebasing `tid`.
    /// Returns `None` if `tid` is independent or is first in its overlap cluster.
    pub fn rebase_wait_predecessor(&self, tid: &str) -> Option<(&str, &str)> {
        let e = self.entry(tid)?;
        let pred_tid = e.wait_for_tid.as_deref()?;
        let pred_title = e.wait_for_title.as_deref().unwrap_or(pred_tid);
        Some((pred_tid, pred_title))
    }
}

/// Whether `t` qualifies as a Land Queue candidate: genuinely unlanded, on the Ready-to-land
/// board (never resolved, failed, queued, working, or waiting on input), and associated with a
/// repository worktree (`repo`, `base`, and non-empty `cwd`).
pub fn is_candidate(t: &ThreadMeta) -> bool {
    if readiness::landed(t) {
        return false;
    }
    if t.repo().is_none() || t.base().is_none() || t.cwd.trim().is_empty() {
        return false;
    }
    readiness::on_board(t)
}

/// Build a [`LandQueueCandidate`] from a [`ThreadMeta`] and its precomputed modified files.
/// Returns `None` when `t` is not a candidate or has zero modified files against its base
/// (e.g. deleted worktree, empty diff, or already merged into base).
pub fn candidate_from_thread(t: &ThreadMeta, mut files: Vec<String>) -> Option<LandQueueCandidate> {
    if !is_candidate(t) {
        return None;
    }
    let repo = t.repo()?.to_owned();
    let base = t.base()?.to_owned();
    files.retain(|f| !f.is_empty());
    files.sort();
    files.dedup();
    if files.is_empty() {
        return None;
    }
    Some(LandQueueCandidate {
        tid: t.id.clone(),
        title: t.title.clone(),
        repo,
        base,
        created: t.created,
        pr_number: t.pr.as_ref().filter(|p| p.is_live()).map(|p| p.number),
        conflicting: Conflict::of(t) != Conflict::None,
        dirty: t.git.dirty,
        after: t.after.iter().map(|AfterLink { on, .. }| on.clone()).collect(),
        files,
    })
}

/// Compute pairwise file overlaps, connected-component clusters, and deterministic recommended
/// landing order from `candidates`.
pub fn compute(candidates: &[LandQueueCandidate]) -> LandQueuePlan {
    let candidate_count = candidates.len();
    if candidate_count < 2 {
        return LandQueuePlan { order: Vec::new(), clusters: Vec::new(), candidate_count };
    }
    let id_to_idx: HashMap<&str, usize> = candidates.iter().enumerate().map(|(i, c)| (c.tid.as_str(), i)).collect();
    let adj = build_overlap_graph(candidates);
    let (mut raw_clusters, independent) = partition_clusters(candidates, &adj, &id_to_idx);
    raw_clusters.sort_by(|a, b| {
        b.0.len()
            .cmp(&a.0.len())
            .then_with(|| sort_key(&candidates[a.0[0]]).cmp(&sort_key(&candidates[b.0[0]])))
    });

    // Assign each candidate its cluster membership and preferred priority (clusters before
    // independent threads), then run a global topological sort over ALL `after` links so a
    // dependent thread is never ranked ahead of its prerequisite even across groups.
    let mut cluster_of: Vec<Option<usize>> = vec![None; candidate_count];
    let mut preferred_pos: Vec<usize> = vec![usize::MAX; candidate_count];
    let mut next_pos = 0usize;
    for (cid, (members, _, _)) in raw_clusters.iter().enumerate() {
        for &idx in members {
            cluster_of[idx] = Some(cid);
            preferred_pos[idx] = next_pos;
            next_pos += 1;
        }
    }
    for idx in order_indices(&independent, candidates, &id_to_idx) {
        preferred_pos[idx] = next_pos;
        next_pos += 1;
    }
    let all_indices: Vec<usize> = (0..candidate_count).collect();
    let global_order = order_indices_by(&all_indices, candidates, &id_to_idx, |i| preferred_pos[i]);

    // Build clusters and entries in `global_order` so `member_tids`, `wait_for_tid`, and `rank`
    // are 100% consistent with every global `after` constraint.
    let mut cluster_members: Vec<Vec<usize>> = vec![Vec::new(); raw_clusters.len()];
    for &idx in &global_order {
        if let Some(cid) = cluster_of[idx] {
            cluster_members[cid].push(idx);
        }
    }
    let clusters: Vec<OverlapCluster> = raw_clusters
        .into_iter()
        .enumerate()
        .map(|(cid, (_, shared_union, pair_count))| {
            let members = &cluster_members[cid];
            let first = &candidates[members[0]];
            OverlapCluster {
                id: cid,
                repo: first.repo.clone(),
                base: first.base.clone(),
                member_tids: members.iter().map(|&i| candidates[i].tid.clone()).collect(),
                shared_files: shared_union.into_iter().collect(),
                pair_count,
            }
        })
        .collect();
    let order = build_global_entries(&global_order, &cluster_of, &cluster_members, &clusters, candidates, &adj);
    LandQueuePlan { order, clusters, candidate_count }
}

fn build_overlap_graph(candidates: &[LandQueueCandidate]) -> Vec<BTreeMap<usize, Vec<String>>> {
    let n = candidates.len();
    let file_sets: Vec<BTreeSet<&str>> = candidates
        .iter()
        .map(|c| c.files.iter().map(String::as_str).collect())
        .collect();
    let mut adj: Vec<BTreeMap<usize, Vec<String>>> = vec![BTreeMap::new(); n];
    for i in 0..n {
        for j in (i + 1)..n {
            if candidates[i].repo != candidates[j].repo || candidates[i].base != candidates[j].base {
                continue;
            }
            let shared: Vec<String> = file_sets[i].intersection(&file_sets[j]).map(|s| (*s).to_owned()).collect();
            if !shared.is_empty() {
                adj[i].insert(j, shared.clone());
                adj[j].insert(i, shared);
            }
        }
    }
    adj
}

type RawCluster = (Vec<usize>, BTreeSet<String>, usize);

fn partition_clusters(
    candidates: &[LandQueueCandidate],
    adj: &[BTreeMap<usize, Vec<String>>],
    id_to_idx: &HashMap<&str, usize>,
) -> (Vec<RawCluster>, Vec<usize>) {
    let mut visited = vec![false; candidates.len()];
    let mut raw_clusters = Vec::new();
    let mut independent = Vec::new();
    for start in 0..candidates.len() {
        if visited[start] {
            continue;
        }
        let mut comp = Vec::new();
        let mut queue = VecDeque::from([start]);
        visited[start] = true;
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            for &v in adj[u].keys() {
                if !visited[v] {
                    visited[v] = true;
                    queue.push_back(v);
                }
            }
        }
        if comp.len() >= 2 {
            let mut shared_union = BTreeSet::new();
            let mut pair_count = 0usize;
            for &u in &comp {
                for (&v, files) in &adj[u] {
                    if u < v {
                        pair_count += 1;
                        shared_union.extend(files.iter().cloned());
                    }
                }
            }
            raw_clusters.push((order_indices(&comp, candidates, id_to_idx), shared_union, pair_count));
        } else {
            independent.push(comp[0]);
        }
    }
    (raw_clusters, independent)
}

fn build_global_entries(
    global_order: &[usize],
    cluster_of: &[Option<usize>],
    cluster_members: &[Vec<usize>],
    clusters: &[OverlapCluster],
    candidates: &[LandQueueCandidate],
    adj: &[BTreeMap<usize, Vec<String>>],
) -> Vec<LandQueueEntry> {
    let mut order = Vec::with_capacity(global_order.len());
    for (pos_global, &idx) in global_order.iter().enumerate() {
        let c = &candidates[idx];
        let cid = cluster_of[idx];
        let (wait_for_tid, wait_for_title, shared_with_prev) = match cid {
            Some(cid) => {
                let members = &cluster_members[cid];
                let pos = members.iter().position(|&m| m == idx).unwrap_or(0);
                if pos == 0 {
                    (None, None, Vec::new())
                } else {
                    let prev_idx = members[..pos]
                        .iter()
                        .rev()
                        .copied()
                        .find(|&p| adj[idx].contains_key(&p))
                        .unwrap_or(members[pos - 1]);
                    let prev = &candidates[prev_idx];
                    let shared = adj[idx].get(&prev_idx).cloned().unwrap_or_else(|| clusters[cid].shared_files.clone());
                    (Some(prev.tid.clone()), Some(prev.title.clone()), shared)
                }
            }
            None => (None, None, Vec::new()),
        };
        order.push(LandQueueEntry {
            tid: c.tid.clone(),
            title: c.title.clone(),
            rank: pos_global + 1,
            cluster_id: cid,
            wait_for_tid,
            wait_for_title,
            shared_with_prev,
            file_count: c.files.len(),
            pr_number: c.pr_number,
            conflicting: c.conflicting,
        });
    }
    order
}

/// Deterministic priority key for landing order:
/// 1. Clean (non-conflicting) before conflicting.
/// 2. Committed (non-dirty) before dirty.
/// 3. Fewer modified files first (smallest blast radius lands first).
/// 4. Earlier creation timestamp, then thread ID tie-breaker.
fn sort_key(c: &LandQueueCandidate) -> (bool, bool, usize, i64, &str) {
    (c.conflicting, c.dirty, c.files.len(), c.created, c.tid.as_str())
}

/// Topologically order `indices` honoring explicit `AfterLink` dependencies within `indices`,
/// breaking ties by [`sort_key`]. Cycles fall back cleanly to [`sort_key`].
fn order_indices(indices: &[usize], candidates: &[LandQueueCandidate], id_to_idx: &HashMap<&str, usize>) -> Vec<usize> {
    order_indices_by(indices, candidates, id_to_idx, |i| sort_key(&candidates[i]))
}

/// Topologically order `indices` honoring explicit `AfterLink` dependencies within `indices`,
/// breaking ties by `priority(idx)`. Cycles fall back cleanly to `priority(idx)`.
fn order_indices_by<K: Ord>(
    indices: &[usize],
    candidates: &[LandQueueCandidate],
    id_to_idx: &HashMap<&str, usize>,
    priority: impl Fn(usize) -> K,
) -> Vec<usize> {
    if indices.len() <= 1 {
        return indices.to_vec();
    }
    let member_set: BTreeSet<usize> = indices.iter().copied().collect();
    let mut indeg: BTreeMap<usize, usize> = indices.iter().map(|&i| (i, 0)).collect();
    let mut out_edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();

    for &i in indices {
        for dep_id in &candidates[i].after {
            if let Some(&dep_idx) = id_to_idx.get(dep_id.as_str())
                && dep_idx != i
                && member_set.contains(&dep_idx)
            {
                out_edges.entry(dep_idx).or_default().push(i);
                *indeg.entry(i).or_default() += 1;
            }
        }
    }

    let mut ready: Vec<usize> = indeg.iter().filter_map(|(&i, &d)| (d == 0).then_some(i)).collect();
    let mut out = Vec::with_capacity(indices.len());
    while !ready.is_empty() {
        ready.sort_by_key(|&i| priority(i));
        let u = ready.remove(0);
        out.push(u);
        if let Some(nexts) = out_edges.get(&u) {
            for &v in nexts {
                if let Some(d) = indeg.get_mut(&v) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.push(v);
                    }
                }
            }
        }
    }

    // Any remaining indices belong to a hand-edited cycle: append deterministically.
    if out.len() < indices.len() {
        let mut rest: Vec<usize> = indices.iter().copied().filter(|i| !out.contains(i)).collect();
        rest.sort_by_key(|&i| priority(i));
        out.extend(rest);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(tid: &str, title: &str, files: &[&str]) -> LandQueueCandidate {
        LandQueueCandidate {
            tid: tid.into(),
            title: title.into(),
            repo: "loom".into(),
            base: "main".into(),
            created: 100,
            pr_number: None,
            conflicting: false,
            dirty: false,
            after: Vec::new(),
            files: files.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn zero_or_one_candidate_stays_hidden() {
        assert!(!compute(&[]).is_visible());
        let one = compute(&[cand("t-0001", "Solo PR", &["src/a.rs"])]);
        assert!(!one.is_visible());
        assert_eq!(one.candidate_count, 1);
        assert!(one.order.is_empty());
    }

    #[test]
    fn non_overlapping_prs_are_independent() {
        let plan = compute(&[
            cand("t-0001", "Sidebar polish", &["src/sidebar.rs", "src/theme.rs"]),
            cand("t-0002", "Icon cache", &["src/icons.rs"]),
        ]);
        assert!(plan.is_visible());
        assert!(!plan.has_overlaps());
        assert_eq!(plan.order.len(), 2);
        // Smaller file count first.
        assert_eq!(plan.order[0].tid, "t-0002");
        assert_eq!(plan.order[0].title, "Icon cache");
        assert_eq!(plan.order[0].cluster_id, None);
        assert_eq!(plan.rebase_wait_predecessor("t-0001"), None);
    }

    #[test]
    fn overlapping_prs_cluster_and_order_clean_smaller_first() {
        let mut big_conflict = cand("t-0002", "Big queue refactor", &["src/queue.rs", "src/state.rs", "src/board.rs"]);
        big_conflict.conflicting = true;
        let small_clean = cand("t-0001", "Small queue fix", &["src/queue.rs"]);
        let indep = cand("t-0003", "Docs tweak", &["README.md"]);

        let plan = compute(&[big_conflict, small_clean, indep]);
        assert!(plan.is_visible());
        assert!(plan.has_overlaps());
        assert_eq!(plan.clusters.len(), 1);
        assert_eq!(plan.clusters[0].shared_files, vec!["src/queue.rs"]);
        assert_eq!(plan.clusters[0].member_tids, vec!["t-0001", "t-0002"]);

        // Rank 1: small clean, Rank 2: overlapping follower, Rank 3: independent.
        assert_eq!(plan.order[0].tid, "t-0001");
        assert_eq!(plan.order[0].wait_for_tid, None);
        assert_eq!(plan.order[1].tid, "t-0002");
        assert_eq!(plan.order[1].wait_for_tid.as_deref(), Some("t-0001"));
        assert_eq!(plan.order[1].wait_for_title.as_deref(), Some("Small queue fix"));
        assert_eq!(plan.order[1].shared_with_prev, vec!["src/queue.rs"]);
        assert_eq!(plan.rebase_wait_predecessor("t-0002"), Some(("t-0001", "Small queue fix")));
        assert_eq!(plan.rebase_wait_predecessor("t-0001"), None);
        assert_eq!(plan.order[2].tid, "t-0003");
        assert_eq!(plan.order[2].cluster_id, None);
    }

    #[test]
    fn explicit_after_link_overrides_file_count_order() {
        let big_prereq = cand("t-0001", "Foundation schema", &["src/a.rs", "src/b.rs", "src/c.rs"]);
        let mut small_dep = cand("t-0002", "Follow-up tweak", &["src/a.rs"]);
        small_dep.after = vec!["t-0001".into()];

        let plan = compute(&[small_dep, big_prereq]);
        assert_eq!(plan.order[0].tid, "t-0001");
        assert_eq!(plan.order[1].tid, "t-0002");
        assert_eq!(plan.order[1].wait_for_tid.as_deref(), Some("t-0001"));
    }

    #[test]
    fn different_repos_or_bases_do_not_cluster() {
        let a = cand("t-0001", "Repo A readme", &["README.md"]);
        let mut b = cand("t-0002", "Repo B readme", &["README.md"]);
        b.repo = "other-repo".into();
        let mut c = cand("t-0003", "Release branch readme", &["README.md"]);
        c.base = "release/2.0".into();

        let plan = compute(&[a, b, c]);
        assert!(plan.is_visible());
        assert!(!plan.has_overlaps());
        assert_eq!(plan.clusters.len(), 0);
    }

    #[test]
    fn cross_group_after_link_keeps_independent_prerequisite_before_clustered_dependent() {
        // Thread B is held on independent Thread A (`B.after = [A]`), while B overlaps Thread C.
        // A must always be ranked ahead of B even though B is in an overlap cluster and A is independent.
        let a = cand("t-0001", "Schema prerequisite", &["src/schema.rs"]);
        let mut b = cand("t-0002", "Feature on schema", &["src/queue.rs"]);
        b.after = vec!["t-0001".into()];
        let c = cand("t-0003", "Queue cleanup", &["src/queue.rs", "src/board.rs"]);

        let plan = compute(&[b, c, a]);
        let rank_a = plan.entry("t-0001").unwrap().rank;
        let rank_b = plan.entry("t-0002").unwrap().rank;
        let rank_c = plan.entry("t-0003").unwrap().rank;
        assert!(rank_a < rank_b, "independent prerequisite A ({rank_a}) must precede clustered dependent B ({rank_b})");
        // Cluster {B, C} members and wait_for must match final global order (C before B).
        assert!(rank_c < rank_b);
        assert_eq!(plan.clusters[0].member_tids, vec!["t-0003", "t-0002"]);
        assert_eq!(plan.entry("t-0002").unwrap().wait_for_tid.as_deref(), Some("t-0003"));
        assert_eq!(plan.entry("t-0003").unwrap().wait_for_tid, None);
    }

    fn thread_meta(id: &str, state: crate::model::ThreadState) -> ThreadMeta {
        let mut t = ThreadMeta {
            id: id.into(),
            title: format!("Thread {id}"),
            state,
            cwd: "/tmp/worktree".into(),
            ..ThreadMeta::default()
        };
        t.workspace = crate::model::Workspace::Worktree {
            repo: "loom".into(),
            branch: format!("loom/{id}"),
            base: "main".into(),
            base_oid: Some("abc123".into()),
        };
        t.git.ahead = 1;
        t
    }

    fn make_pr(number: u64, state: crate::pr::PrState) -> crate::pr::PullRequest {
        crate::pr::PullRequest {
            comments: Vec::new(),
            number,
            url: format!("https://github.com/derektraini/loom/pull/{number}"),
            state,
            review: None,
            head: Some("deadbeef".into()),
            checked: 0,
            mergeable: None,
            base_ref: Some("main".into()),
            head_ref: None,
            failing_checks: Vec::new(),
            pending_checks: Vec::new(),
            passed_checks: 0,
            unresolved_threads: 0,
        }
    }

    #[test]
    fn resolved_historical_thread_with_stale_open_pr_is_excluded() {
        let mut t = thread_meta("t-0004", crate::model::ThreadState::Resolved { at: Some(100), why: "Merged".into() });
        t.git.landed = false;
        t.pr = Some(make_pr(11, crate::pr::PrState::Open));
        assert!(!is_candidate(&t));
        assert!(candidate_from_thread(&t, vec!["STATUS.md".into()]).is_none());
    }

    #[test]
    fn closed_failed_working_landed_research_and_worktreeless_threads_are_excluded() {
        use crate::model::{StateKind, ThreadState, Workspace};
        use crate::pr::PrState;

        let mut merged_pr = thread_meta("t-0010", ThreadState::from(StateKind::ReadyForReview));
        merged_pr.pr = Some(make_pr(10, PrState::Merged));
        assert!(!is_candidate(&merged_pr));

        let mut git_landed = thread_meta("t-0011", ThreadState::from(StateKind::ReadyForReview));
        git_landed.git.landed = true;
        assert!(!is_candidate(&git_landed));

        let mut closed_pr_no_work = thread_meta("t-0012", ThreadState::from(StateKind::ReadyForReview));
        closed_pr_no_work.git.ahead = 0;
        closed_pr_no_work.pr = Some(make_pr(12, PrState::Closed));
        assert!(!is_candidate(&closed_pr_no_work));

        let mut failed_stale_pr = thread_meta("t-0013", ThreadState::from(StateKind::Failed));
        failed_stale_pr.pr = Some(make_pr(13, PrState::Open));
        assert!(!is_candidate(&failed_stale_pr));

        let mut working_with_pr = thread_meta("t-0014", ThreadState::Working);
        working_with_pr.pr = Some(make_pr(14, PrState::Open));
        assert!(!is_candidate(&working_with_pr));

        let mut research = thread_meta("t-0015", ThreadState::from(StateKind::ReadyForReview));
        research.workspace = Workspace::Research;
        assert!(!is_candidate(&research));

        let mut no_cwd = thread_meta("t-0016", ThreadState::from(StateKind::ReadyForReview));
        no_cwd.cwd = "   ".into();
        assert!(!is_candidate(&no_cwd));
    }

    #[test]
    fn zero_file_threads_are_excluded_and_keep_plan_hidden() {
        use crate::model::{StateKind, ThreadState};
        use crate::pr::PrState;

        let mut a = thread_meta("t-0101", ThreadState::from(StateKind::ReadyForReview));
        a.pr = Some(make_pr(101, PrState::Open));
        let mut b = thread_meta("t-0102", ThreadState::from(StateKind::Idle));
        b.git.ahead = 0;
        b.pr = Some(make_pr(102, PrState::Open));

        assert!(is_candidate(&a));
        assert!(is_candidate(&b));
        // Empty diff or whitespace-only file entries must be rejected.
        assert!(candidate_from_thread(&a, Vec::new()).is_none());
        assert!(candidate_from_thread(&b, vec![String::new()]).is_none());

        // Only one thread has actual file changes -> LandQueuePlan stays hidden.
        let one_valid: Vec<LandQueueCandidate> = [
            candidate_from_thread(&a, vec!["crates/loom-core/src/land_queue.rs".into()]),
            candidate_from_thread(&b, Vec::new()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let plan_one = compute(&one_valid);
        assert!(!plan_one.is_visible());
        assert_eq!(plan_one.candidate_count, 1);

        // Two genuinely landable threads with real file diffs -> LandQueuePlan is visible.
        let two_valid: Vec<LandQueueCandidate> = [
            candidate_from_thread(&a, vec!["crates/loom-core/src/land_queue.rs".into()]),
            candidate_from_thread(&b, vec!["crates/loom-app/src/view/queue.rs".into()]),
        ]
        .into_iter()
        .flatten()
        .collect();
        let plan_two = compute(&two_valid);
        assert!(plan_two.is_visible());
        assert_eq!(plan_two.order.len(), 2);
    }
}
