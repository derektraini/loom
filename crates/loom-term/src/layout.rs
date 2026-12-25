//! Binary split-pane layout tree for a single terminal view scope.

use std::collections::HashMap;

pub type PaneId = u32;
pub const MAX_SPLIT_PANES: usize = 8;

/// Direction of a terminal-only split (matching Ghostty / Rex shortcuts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    /// Side-by-side: new pane to the right (`Cmd+D`, vertical divider).
    Right,
    /// Stacked: new pane below (`Cmd+Shift+D`, horizontal divider).
    Down,
}

/// Spatial focus navigation between split panes (`Option+Cmd+Arrow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavDir { Left, Right, Up, Down }

/// Binary split tree inside one view's bottom terminal pane.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitNode {
    Leaf(PaneId),
    Split { id: u32, dir: SplitDir, ratio: f32, first: Box<SplitNode>, second: Box<SplitNode> },
}

impl SplitNode {
    pub fn leaves(&self, out: &mut Vec<PaneId>) {
        match self { SplitNode::Leaf(id) => out.push(*id), SplitNode::Split { first, second, .. } => { first.leaves(out); second.leaves(out); } }
    }
    pub fn count(&self) -> usize {
        match self { SplitNode::Leaf(_) => 1, SplitNode::Split { first, second, .. } => first.count() + second.count() }
    }
    pub fn first_leaf(&self) -> PaneId {
        match self { SplitNode::Leaf(id) => *id, SplitNode::Split { first, .. } => first.first_leaf() }
    }
    fn split_leaf(&mut self, target: PaneId, dir: SplitDir, new_pane: PaneId, split_id: u32) -> bool {
        match self {
            SplitNode::Leaf(id) if *id == target => { *self = SplitNode::Split { id: split_id, dir, ratio: 0.5, first: Box::new(SplitNode::Leaf(target)), second: Box::new(SplitNode::Leaf(new_pane)) }; true }
            SplitNode::Leaf(_) => false,
            SplitNode::Split { first, second, .. } => first.split_leaf(target, dir, new_pane, split_id) || second.split_leaf(target, dir, new_pane, split_id),
        }
    }

    fn remove_leaf(self, target: PaneId) -> (Option<SplitNode>, Option<PaneId>) {
        match self {
            SplitNode::Leaf(id) if id == target => (None, None),
            SplitNode::Leaf(id) => (Some(SplitNode::Leaf(id)), None),
            SplitNode::Split { id, dir, ratio, first, second } => {
                let (f, f_sib) = first.remove_leaf(target);
                let Some(f) = f else { let next = second.first_leaf(); return (Some(*second), Some(next)); };
                if f_sib.is_some() { return (Some(SplitNode::Split { id, dir, ratio, first: Box::new(f), second }), f_sib); }
                let (s, s_sib) = second.remove_leaf(target);
                let Some(s) = s else { let next = f.first_leaf(); return (Some(f), Some(next)); };
                (Some(SplitNode::Split { id, dir, ratio, first: Box::new(f), second: Box::new(s) }), s_sib)
            }
        }
    }

    fn set_ratio(&mut self, split_id: u32, ratio: f32) -> bool {
        match self {
            SplitNode::Leaf(_) => false,
            SplitNode::Split { id, ratio: r, first, second, .. } => {
                if *id == split_id { *r = ratio.clamp(0.15, 0.85); true } else { first.set_ratio(split_id, ratio) || second.set_ratio(split_id, ratio) }
            }
        }
    }
}

/// Per-scope split layout tree and active pane selection.
#[derive(Clone, Debug)]
pub struct ScopeLayout {
    pub root: SplitNode,
    pub active: PaneId,
    next_pane: PaneId,
    next_split: u32,
}

impl Default for ScopeLayout {
    fn default() -> Self { Self::single() }
}

impl ScopeLayout {
    pub fn single() -> Self { ScopeLayout { root: SplitNode::Leaf(0), active: 0, next_pane: 1, next_split: 1 } }
    pub fn leaves(&self) -> Vec<PaneId> { let mut out = Vec::new(); self.root.leaves(&mut out); out }
    pub fn pane_count(&self) -> usize { self.root.count() }
    pub fn contains(&self, pane: PaneId) -> bool { self.leaves().contains(&pane) }
    pub fn set_ratio(&mut self, split_id: u32, ratio: f32) { self.root.set_ratio(split_id, ratio); }
    pub fn reset_ratio(&mut self, split_id: u32) { self.root.set_ratio(split_id, 0.5); }

    pub fn split(&mut self, target: PaneId, dir: SplitDir) -> Option<PaneId> {
        if self.pane_count() >= MAX_SPLIT_PANES { return None; }
        let (new_pane, split_id) = (self.next_pane, self.next_split);
        if self.root.split_leaf(target, dir, new_pane, split_id) {
            self.next_pane += 1; self.next_split += 1; self.active = new_pane;
            Some(new_pane)
        } else { None }
    }

    pub fn close(&mut self, target: PaneId) -> Option<PaneId> {
        if self.pane_count() <= 1 || !self.contains(target) { return None; }
        let root = std::mem::replace(&mut self.root, SplitNode::Leaf(0));
        let (next_root, sibling) = root.remove_leaf(target);
        self.root = next_root.unwrap_or(SplitNode::Leaf(0));
        if self.active == target { self.active = sibling.unwrap_or_else(|| self.root.first_leaf()); }
        Some(self.active)
    }

    pub fn navigate(&self, dir: NavDir, rects: &HashMap<PaneId, [f32; 4]>) -> Option<PaneId> {
        let leaves = self.leaves();
        if leaves.len() <= 1 { return None; }
        if let Some(cur) = rects.get(&self.active) {
            let (cx, cy) = (cur[0] + cur[2] * 0.5, cur[1] + cur[3] * 0.5);
            let mut best: Option<(f32, PaneId)> = None;
            for &id in &leaves {
                if id == self.active { continue; }
                let Some(r) = rects.get(&id) else { continue };
                let (dx, dy) = (r[0] + r[2] * 0.5 - cx, r[1] + r[3] * 0.5 - cy);
                let cand = match dir {
                    NavDir::Left => (dx < -4.0).then_some((-dx, dy.abs())),
                    NavDir::Right => (dx > 4.0).then_some((dx, dy.abs())),
                    NavDir::Up => (dy < -4.0).then_some((-dy, dx.abs())),
                    NavDir::Down => (dy > 4.0).then_some((dy, dx.abs())),
                };
                if let Some((p, perp)) = cand && best.is_none_or(|(b, _)| p + perp * 2.0 < b) { best = Some((p + perp * 2.0, id)); }
            }
            if let Some((_, id)) = best { return Some(id); }
        }
        let idx = leaves.iter().position(|&id| id == self.active)?;
        let next = match dir { NavDir::Right | NavDir::Down => (idx + 1) % leaves.len(), NavDir::Left | NavDir::Up => (idx + leaves.len() - 1) % leaves.len() };
        Some(leaves[next])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_layout_splits_closes_resizes_and_navigates() {
        let mut l = ScopeLayout::single();
        assert_eq!(l.pane_count(), 1);
        assert_eq!(l.close(0), None, "single pane cannot close");

        let p1 = l.split(0, SplitDir::Right).unwrap();
        assert_eq!((p1, l.active, l.leaves()), (1, 1, vec![0, 1]));

        let p2 = l.split(1, SplitDir::Down).unwrap();
        assert_eq!((p2, l.active, l.leaves()), (2, 2, vec![0, 1, 2]));

        let mut rects = HashMap::new();
        rects.insert(0, [0.0, 0.0, 400.0, 300.0]);
        rects.insert(1, [401.0, 0.0, 400.0, 150.0]);
        rects.insert(2, [401.0, 151.0, 400.0, 149.0]);
        assert_eq!(l.navigate(NavDir::Up, &rects), Some(1));
        assert_eq!(l.navigate(NavDir::Left, &rects), Some(0));
        l.active = 0;
        assert_eq!(l.navigate(NavDir::Right, &rects), Some(1));

        l.set_ratio(1, 0.01);
        if let SplitNode::Split { ratio, .. } = &l.root { assert!((*ratio - 0.15).abs() < 1e-4); } else { panic!("expected split root"); }
        l.reset_ratio(1);
        if let SplitNode::Split { ratio, .. } = &l.root { assert!((*ratio - 0.5).abs() < 1e-4); }

        l.active = 2;
        assert_eq!(l.close(2), Some(1));
        assert_eq!((l.active, l.leaves()), (1, vec![0, 1]));
        assert_eq!(l.close(0), Some(1));
        assert_eq!((l.pane_count(), l.leaves()), (1, vec![1]));
    }

    #[test]
    fn scope_layout_caps_at_max_split_panes() {
        let mut l = ScopeLayout::single();
        for _ in 1..MAX_SPLIT_PANES { assert!(l.split(l.active, SplitDir::Right).is_some()); }
        assert_eq!(l.pane_count(), MAX_SPLIT_PANES);
        assert_eq!(l.split(l.active, SplitDir::Right), None);
    }
}
