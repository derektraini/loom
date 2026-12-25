//! Focus recovery for dynamic lists and cards.
//!
//! When a keyboard user focuses a row or card in a dynamic collection (the Needs You queue or
//! Settings permission grants) and that item disappears (answered, finished, revoked), Rune drops
//! focus to `None`. This module tracks the focused item's slot in its group and moves focus to the
//! next surviving sibling — or the previous sibling, or the group's fallback control — on the next
//! frame instead of losing focus.

use crate::layers;
use crate::state::{Screen, UiState};
use rune::Tx;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// One item in a dynamic collection that may hold focus (directly or on one of its action buttons).
/// Variants store only compact ids so per-frame registration avoids `format!` and nested `Vec`s;
/// full element keys are formatted lazily only when recovering focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryItem {
    /// Exact key match (`settings-grant-revoke:...`).
    Exact(String),
    /// A Needs You queue card (`ask`, `review`, or `stall`) for thread `tid`, plus its open
    /// permission request id (`needs-perm:{req}:*`) when it is showing a permission card.
    QueueCard { tid: String, stall: bool, perm_req: Option<String> },
    /// A Needs You compact thread line (`needs-line:{tid}`).
    QueueLine(String),
}

impl RecoveryItem {
    /// Primary focusable element key to focus when this item becomes the recovery target.
    pub fn focus_key(&self) -> String {
        match self {
            RecoveryItem::Exact(k) => k.clone(),
            RecoveryItem::QueueCard { tid, stall: true, .. } => format!("needs-stall:{tid}:nudge"),
            RecoveryItem::QueueCard { tid, stall: false, .. } => format!("needs-open:{tid}"),
            RecoveryItem::QueueLine(tid) => format!("needs-line:{tid}"),
        }
    }

    /// True if `key` belongs to this item (either its primary key or an action button inside it).
    pub fn matches(&self, key: &str) -> bool {
        match self {
            RecoveryItem::Exact(k) => k == key,
            RecoveryItem::QueueCard { tid, perm_req, .. } => {
                key.strip_prefix("needs-open:") == Some(tid.as_str())
                    || key.strip_prefix("needs-resume:") == Some(tid.as_str())
                    || key.strip_prefix("needs-continue:") == Some(tid.as_str())
                    || key.strip_prefix("needs-review:") == Some(tid.as_str())
                    || key.strip_prefix("needs-land:") == Some(tid.as_str())
                    || key.strip_prefix("needs-open-pr:") == Some(tid.as_str())
                    || key.strip_prefix("needs-sign-push-pr:") == Some(tid.as_str())
                    || key.strip_prefix("needs-review-options:") == Some(tid.as_str())
                    || key.strip_prefix("needs-ready-toggle:") == Some(tid.as_str())
                    || key.strip_prefix("needs-safeguard:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || key.strip_prefix("board-ready:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || key.strip_prefix("board-check:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || key.strip_prefix("needs-answer:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || key.strip_prefix("needs-stall:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || key.strip_prefix("needs-autopilot:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
                    || perm_req.as_deref().is_some_and(|req| key.strip_prefix("needs-perm:").and_then(|r| r.strip_prefix(req)).is_some_and(|r| r.starts_with(':')))
            }
            RecoveryItem::QueueLine(tid) => {
                key.strip_prefix("needs-line:") == Some(tid.as_str())
                    || key.strip_prefix("needs-line:").and_then(|r| r.strip_prefix(tid.as_str())).is_some_and(|r| r.starts_with(':'))
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Group {
    items: Vec<RecoveryItem>,
    fallback: &'static str,
}

#[derive(Clone, Debug)]
struct Holder {
    key: String,
    group: &'static str,
    index: usize,
}

#[derive(Default)]
struct Tracker {
    groups: HashMap<&'static str, Group>,
    holder: Option<Holder>,
    /// Project and screen the holder belonged to; switching either clears the holder so recovery
    /// never jumps across projects or screens.
    context: Option<(Option<String>, Screen)>,
    /// True after a state change while a tracked item held focus; schedules one follow-up poll so
    /// focus dropped during `view` reconciliation is recovered on the very next frame.
    pending_check: bool,
}

thread_local! {
    static TRACKERS: RefCell<HashMap<usize, Tracker>> = RefCell::new(HashMap::new());
}

fn state_id(s: &UiState) -> usize {
    Arc::as_ptr(&s.inbox) as usize
}

/// Whether `group` is currently the active surface that may receive recovered focus.
fn group_active(s: &UiState, group: &str) -> bool {
    match group {
        "queue" => s.screen == Screen::Main && !layers::has_blocking_modal(s),
        "settings-grants" => s.screen == Screen::Settings && !layers::has_blocking_modal(s),
        _ => !layers::has_blocking_modal(s),
    }
}

/// Register the current frame's ordered items for a dynamic group, reusing the group's `Vec`
/// capacity across frames.
pub fn with_group(s: &UiState, group: &'static str, fallback: &'static str, fill: impl FnOnce(&mut Vec<RecoveryItem>)) {
    let id = state_id(s);
    TRACKERS.with(|m| {
        let mut map = m.borrow_mut();
        if map.len() > 64 {
            map.clear();
        }
        let tracker = map.entry(id).or_default();
        let g = tracker.groups.entry(group).or_insert_with(|| Group { items: Vec::new(), fallback });
        g.fallback = fallback;
        g.items.clear();
        fill(&mut g.items);
    });
}

/// Pick the surviving target key when the item at `old_index` left `items`.
pub fn pick_target(items: &[RecoveryItem], old_index: usize, fallback: &str) -> String {
    if let Some(next) = items.get(old_index) {
        next.focus_key()
    } else if let Some(prev) = items.last() {
        prev.focus_key()
    } else {
        fallback.to_owned()
    }
}

/// The key to focus after stepping `delta` rows from `focused` through `group`'s visible items,
/// the group's fallback (the Coordinator row) leading them. `None` at either end, or when
/// `focused` is not one of the group's own targets (a text field inside a card keeps its arrows).
pub fn step(s: &UiState, group: &'static str, focused: &str, delta: isize) -> Option<String> {
    TRACKERS.with(|m| {
        let map = m.borrow();
        let g = map.get(&state_id(s))?.groups.get(group)?;
        let at = if focused == g.fallback { 0 } else { g.items.iter().position(|it| it.matches(focused))? + 1 };
        let to = at.checked_add_signed(delta)?;
        (to == 0).then(|| g.fallback.to_owned()).or_else(|| g.items.get(to - 1).map(RecoveryItem::focus_key))
    })
}

impl Tracker {
    fn clear_holder(&mut self) {
        self.holder = None;
        self.context = None;
        self.pending_check = false;
    }

    fn track_focused(&mut self, s: &UiState, cur: &str, view_changed: bool) -> bool {
        let found = self
            .groups
            .iter()
            .filter(|&(&gname, _)| group_active(s, gname))
            .find_map(|(&gname, g)| g.items.iter().position(|it| it.matches(cur)).map(|idx| (gname, idx)));
        let Some((gname, idx)) = found else {
            self.clear_holder();
            return false;
        };
        let same = self.holder.as_ref().is_some_and(|h| h.key == cur && h.group == gname && h.index == idx);
        if !same {
            self.holder = Some(Holder { key: cur.to_owned(), group: gname, index: idx });
            self.context = Some((s.current.clone(), s.screen));
        }
        if view_changed {
            self.pending_check = true;
            return true;
        }
        false
    }

    fn recover_missing(&mut self, s: &UiState) -> Option<String> {
        let holder = self.holder.clone()?;
        if !group_active(s, holder.group) {
            self.clear_holder();
            return None;
        }
        let Some(group) = self.groups.get(holder.group) else {
            self.clear_holder();
            return None;
        };
        if !group.items.iter().any(|it| it.matches(&holder.key)) {
            let target = pick_target(&group.items, holder.index, group.fallback);
            let new_idx = group.items.iter().position(|it| it.matches(&target));
            self.holder = new_idx.map(|i| Holder { key: target.clone(), group: holder.group, index: i });
            if self.holder.is_none() {
                self.context = None;
            }
            self.pending_check = false;
            return Some(target);
        }
        if self.pending_check {
            self.pending_check = false;
        } else {
            self.holder = None;
            self.context = None;
        }
        None
    }
}

/// Track focus inside registered groups and recover focus when a focused item disappears.
/// Called from `bridge::poll`. Returns `true` when focus was restored.
pub fn poll(s: &UiState, clock: f64, tx: &mut Tx, view_changed: bool) -> bool {
    let id = state_id(s);
    let focused = tx.focused();
    let mut restore: Option<String> = None;
    let mut wake = false;

    TRACKERS.with(|m| {
        let mut map = m.borrow_mut();
        let Some(t) = map.get_mut(&id) else { return };
        if t.context.as_ref().is_some_and(|(proj, scr)| *proj != s.current || *scr != s.screen) {
            t.clear_holder();
        }
        if let Some(cur) = focused {
            wake = t.track_focused(s, cur, view_changed);
        } else {
            restore = t.recover_missing(s);
        }
    });

    if wake {
        tx.wake_at(clock + 1.0 / 60.0);
    }
    if let Some(target) = restore {
        tx.focus(target, true);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_target_prefers_next_then_prev_then_fallback() {
        let after_middle = vec![RecoveryItem::Exact("a".into()), RecoveryItem::Exact("c".into())];
        assert_eq!(pick_target(&after_middle, 1, "fb"), "c");
        let after_last = vec![RecoveryItem::Exact("a".into()), RecoveryItem::Exact("b".into())];
        assert_eq!(pick_target(&after_last, 2, "fb"), "b");
        assert_eq!(pick_target(&[], 0, "fb"), "fb");
    }

    #[test]
    fn arrows_step_through_the_visible_rows_from_the_coordinator_row() {
        let s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        with_group(&s, "queue", "needs-coordinator", |items| {
            items.push(RecoveryItem::QueueCard { tid: "t-0001".into(), stall: false, perm_req: None });
            items.push(RecoveryItem::QueueCard { tid: "t-0002".into(), stall: true, perm_req: None });
            items.push(RecoveryItem::QueueLine("t-0003".into()));
        });
        let down = |from: &str| step(&s, "queue", from, 1);
        let up = |from: &str| step(&s, "queue", from, -1);
        assert_eq!(down("needs-coordinator").as_deref(), Some("needs-open:t-0001"));
        assert_eq!(down("needs-open:t-0001").as_deref(), Some("needs-stall:t-0002:nudge"));
        // A button inside a card steps from its card.
        assert_eq!(down("needs-answer:t-0001:0").as_deref(), Some("needs-stall:t-0002:nudge"));
        assert_eq!(down("needs-stall:t-0002:nudge").as_deref(), Some("needs-line:t-0003"));
        assert_eq!(down("needs-line:t-0003"), None, "the last row stops");
        assert_eq!(up("needs-line:t-0003").as_deref(), Some("needs-stall:t-0002:nudge"));
        assert_eq!(up("needs-open:t-0001").as_deref(), Some("needs-coordinator"));
        assert_eq!(up("needs-coordinator"), None, "the first row stops");
        assert_eq!(down("composer-input"), None, "a control outside the rail never steps");
    }

    #[test]
    fn queue_card_matches_only_its_own_permission_request() {
        let card1 = RecoveryItem::QueueCard { tid: "t-0001".into(), stall: false, perm_req: Some("req-1".into()) };
        let card2 = RecoveryItem::QueueCard { tid: "t-0002".into(), stall: false, perm_req: Some("req-2".into()) };
        assert_eq!(card1.focus_key(), "needs-open:t-0001");
        assert!(card1.matches("needs-open:t-0001"));
        assert!(card1.matches("needs-answer:t-0001:0"));
        assert!(card1.matches("needs-perm:req-1:allow"));
        assert!(!card1.matches("needs-perm:req-2:allow"));
        assert!(!card1.matches("needs-perm:req-10:allow"));
        assert!(card2.matches("needs-perm:req-2:allow"));
        assert!(!card2.matches("needs-perm:req-1:allow"));
    }
}
