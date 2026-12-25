//! Per-card ephemeral UI state for rendered ```` ```openui ```` views (local widget state,
//! reply-once card locking, composer-submit retirement, and per-entry memo invalidation).
//!
//! All state lives on [`crate::state::UiState`] (`genui_cards`) with an LRU cap of [`MAX_CARDS`]:
//! zero new hub `Command` variants, zero `Config` fields, zero disk I/O.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use loom_core::openui::{FieldValue, SortOrder};
use rune::TextEdit;

/// Maximum tracked generative UI cards across the session before oldest entries are evicted.
pub const MAX_CARDS: usize = 160;

/// Reply-once / retirement state of an interactive generative UI card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CardLock {
    #[default]
    Open,
    /// The user already sent a `@ToAssistant` reply from this card.
    Answered { label: String, message: String },
    /// The user explicitly clicked "Change" on an answered card so it stays active even if stale.
    Unlocked,
    /// Superseded by a newer message sent in the same conversation or thread.
    Retired,
}

#[derive(Clone, Debug, Default)]
pub struct TableUiState {
    pub filter: TextEdit,
    pub sort_col: Option<(usize, SortOrder)>,
    pub page: usize,
}

#[derive(Clone, Debug, Default)]
pub struct GenUiCardState {
    pub rev: u64,
    pub lock: CardLock,
    pub tabs: HashMap<usize, usize>,
    pub disclosures: HashMap<usize, bool>,
    pub hovers: HashMap<usize, usize>,
    pub tables: HashMap<usize, TableUiState>,
    pub values: HashMap<String, FieldValue>,
    pub text_edits: HashMap<String, TextEdit>,
    pub errors: HashMap<String, String>,
    pub open_select: Option<String>,
}

/// State for an expanded generative UI card modal.
#[derive(Clone, Debug)]
pub struct ExpandedGenUi {
    pub title: String,
    pub doc: loom_core::openui::Document,
    pub target: crate::view::openui::ActionTarget,
    pub scope_key: String,
    pub entry_key: String,
    pub card_key: String,
    pub key: String,
    pub threads: Rc<HashMap<String, String>>,
}

/// Lightweight read-only snapshot handed to `Markdown::code_frame` for one message entry.
#[derive(Clone, Debug, Default)]
pub struct CardSnapshot {
    pub entry_rev: u64,
    pub scope_retired: bool,
    cards: Rc<HashMap<String, GenUiCardState>>,
}

impl CardSnapshot {
    /// Look up the current state for one rendered fence (`card_key`), if any.
    pub fn get(&self, card_key: &str) -> Option<&GenUiCardState> {
        self.cards.get(card_key)
    }
}

/// Bounded in-memory store for all active generative UI card states across projects and threads.
#[derive(Default)]
pub struct GenUiStore {
    cards: HashMap<String, GenUiCardState>,
    /// Entry prefix (`"<scope>:<entry_key>"`) -> monotonic revision for `rune::memo` / `code_frame_key`.
    entry_revs: HashMap<String, u64>,
    /// Card key -> `(scope_key, entry_key)` so retiring a scope bumps only that scope's entries.
    owners: HashMap<String, (String, String)>,
    /// LRU order of card keys (oldest at front, most recently touched at back).
    order: VecDeque<String>,
}

impl GenUiStore {
    /// Look up the current state for one rendered fence (`card_key`), if any.
    pub fn card(&self, card_key: &str) -> Option<&GenUiCardState> {
        self.cards.get(card_key)
    }

    /// Revision counter for one message entry (`entry_key`, e.g. `"demo:coord:entry:2"`).
    /// Fold this into `rune::memo` so interacting with a card repaints only that message row.
    pub fn entry_rev(&self, entry_key: &str) -> u64 {
        self.entry_revs.get(entry_key).copied().unwrap_or(0)
    }

    /// Build a snapshot containing only the cards belonging to `entry_key`.
    /// Allocates nothing beyond an empty `Rc` when the entry has no touched cards yet.
    pub fn snapshot(&self, entry_key: &str, scope_retired: bool) -> CardSnapshot {
        let entry_rev = self.entry_rev(entry_key);
        let mut matched = HashMap::new();
        for (k, (_, owner_entry)) in &self.owners {
            if owner_entry == entry_key
                && let Some(st) = self.cards.get(k)
            {
                matched.insert(k.clone(), st.clone());
            }
        }
        CardSnapshot { entry_rev, scope_retired, cards: Rc::new(matched) }
    }

    /// Touch or create state for `card_key` under `(scope_key, entry_key)` and bump its revisions.
    fn mutate<R>(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        f: impl FnOnce(&mut GenUiCardState) -> R,
    ) -> R {
        self.touch_lru(scope_key, entry_key, card_key);
        let st = self.cards.entry(card_key.to_owned()).or_default();
        let out = f(st);
        st.rev = st.rev.wrapping_add(1);
        let erev = self.entry_revs.entry(entry_key.to_owned()).or_insert(0);
        *erev = erev.wrapping_add(1);
        out
    }

    fn touch_lru(&mut self, scope_key: &str, entry_key: &str, card_key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == card_key) {
            self.order.remove(pos);
        }
        self.order.push_back(card_key.to_owned());
        self.owners
            .entry(card_key.to_owned())
            .or_insert_with(|| (scope_key.to_owned(), entry_key.to_owned()));
        while self.order.len() > MAX_CARDS {
            if let Some(evicted) = self.order.pop_front() {
                self.cards.remove(&evicted);
                self.owners.remove(&evicted);
            }
        }
    }

    /// Select tab `tab_idx` on `Tabs` widget `widget_idx` inside `card_key`.
    pub fn set_tab(&mut self, scope_key: &str, entry_key: &str, card_key: &str, widget_idx: usize, tab_idx: usize) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.tabs.insert(widget_idx, tab_idx);
        });
    }

    /// Toggle `Disclosure` widget `widget_idx` inside `card_key`.
    pub fn toggle_disclosure(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        widget_idx: usize,
        default_open: bool,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            let cur = st.disclosures.get(&widget_idx).copied().unwrap_or(default_open);
            st.disclosures.insert(widget_idx, !cur);
        });
    }

    /// Update chart hover band on chart widget `widget_idx` inside `card_key`.
    pub fn set_hover(&mut self, scope_key: &str, entry_key: &str, card_key: &str, widget_idx: usize, band: Option<usize>) {
        let unchanged = self.cards.get(card_key).and_then(|st| st.hovers.get(&widget_idx).copied()) == band;
        if unchanged {
            return;
        }
        self.mutate(scope_key, entry_key, card_key, |st| match band {
            Some(i) => {
                st.hovers.insert(widget_idx, i);
            }
            None => {
                st.hovers.remove(&widget_idx);
            }
        });
    }

    /// Borrow `&mut TextEdit` for `DataTable` `widget_idx`'s search box (creating state if needed).
    pub fn table_filter_mut(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        widget_idx: usize,
    ) -> &mut TextEdit {
        self.touch_lru(scope_key, entry_key, card_key);
        let st = self.cards.entry(card_key.to_owned()).or_default();
        let tbl = st.tables.entry(widget_idx).or_default();
        &mut tbl.filter
    }

    /// Reset `DataTable` `widget_idx` to page 0 and bump revisions when its filter text changes.
    pub fn on_table_filter_change(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        widget_idx: usize,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.tables.entry(widget_idx).or_default().page = 0;
        });
    }

    /// Toggle sort on column `col_idx` of `DataTable` `widget_idx`.
    pub fn toggle_table_sort(&mut self, scope_key: &str, entry_key: &str, card_key: &str, widget_idx: usize, col_idx: usize) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            let tbl = st.tables.entry(widget_idx).or_default();
            tbl.sort_col = match tbl.sort_col {
                Some((c, SortOrder::Asc)) if c == col_idx => Some((col_idx, SortOrder::Desc)),
                Some((c, SortOrder::Desc)) if c == col_idx => None,
                _ => Some((col_idx, SortOrder::Asc)),
            };
            tbl.page = 0;
        });
    }

    /// Move `DataTable` `widget_idx` to `page`.
    pub fn set_table_page(&mut self, scope_key: &str, entry_key: &str, card_key: &str, widget_idx: usize, page: usize) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.tables.entry(widget_idx).or_default().page = page;
        });
    }

    /// Borrow `&mut TextEdit` for a named form field (creating state if needed, without bumping rev).
    pub fn field_edit_mut(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        field_name: &str,
        initial: &str,
    ) -> &mut TextEdit {
        self.touch_lru(scope_key, entry_key, card_key);
        let st = self.cards.entry(card_key.to_owned()).or_default();
        st.text_edits
            .entry(field_name.to_owned())
            .or_insert_with(|| TextEdit::new(initial))
    }

    /// Sync a text field's `FieldValue` and clear any validation error when its text changes.
    pub fn on_field_text_change(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        field_name: &str,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            if let Some(txt) = st.text_edits.get(field_name).map(|te| te.text.to_owned()) {
                st.values.insert(field_name.to_owned(), FieldValue::Text(txt));
            }
            st.errors.remove(field_name);
        });
    }

    /// Set a named form field's `FieldValue` and clear any validation error for that field.
    pub fn set_field_value(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        field_name: &str,
        value: FieldValue,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.values.insert(field_name.to_owned(), value);
            st.errors.remove(field_name);
        });
    }

    /// Toggle the open/closed state of a `Select` dropdown inside `card_key`.
    pub fn toggle_select(&mut self, scope_key: &str, entry_key: &str, card_key: &str, field_name: &str) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            if st.open_select.as_deref() == Some(field_name) {
                st.open_select = None;
            } else {
                st.open_select = Some(field_name.to_owned());
            }
        });
    }

    /// Toggle an item in a `Checklist` field's `FieldValue::List` inside `card_key`.
    pub fn toggle_checklist_item(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        field_name: &str,
        index: usize,
        defaults: &[bool],
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            let entry = st
                .values
                .entry(field_name.to_owned())
                .or_insert_with(|| FieldValue::List(defaults.to_vec()));
            if let FieldValue::List(bits) = entry {
                if index < bits.len() {
                    bits[index] = !bits[index];
                }
            } else {
                let mut bits = defaults.to_vec();
                if index < bits.len() {
                    bits[index] = !bits[index];
                }
                *entry = FieldValue::List(bits);
            }
            st.errors.remove(field_name);
        });
    }

    /// Set validation errors on a card's form fields.
    pub fn set_form_errors(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        errors: HashMap<String, String>,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.errors = errors;
        });
    }

    /// Clear all validation errors on a card's form fields.
    pub fn clear_form_errors(&mut self, scope_key: &str, entry_key: &str, card_key: &str) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.errors.clear();
        });
    }

    /// Lock a card after its `@ToAssistant` button or choice option sent a reply.
    pub fn mark_answered(
        &mut self,
        scope_key: &str,
        entry_key: &str,
        card_key: &str,
        label: String,
        message: String,
    ) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.lock = CardLock::Answered { label, message };
        });
    }

    /// Unlock a previously answered card when the user presses "Change".
    pub fn unlock(&mut self, scope_key: &str, entry_key: &str, card_key: &str) {
        self.mutate(scope_key, entry_key, card_key, |st| {
            st.lock = CardLock::Unlocked;
        });
    }

    /// Retire all open interactive cards in `scope_key` when the user submits a new composer message.
    pub fn retire_scope(&mut self, scope_key: &str) {
        let keys: Vec<(String, String)> = self
            .owners
            .iter()
            .filter(|(_, (sc, _))| sc == scope_key)
            .map(|(card_key, (_, entry_key))| (card_key.clone(), entry_key.clone()))
            .collect();
        for (card_key, entry_key) in keys {
            if let Some(st) = self.cards.get_mut(&card_key)
                && matches!(st.lock, CardLock::Open | CardLock::Unlocked)
            {
                st.lock = CardLock::Retired;
                st.rev = st.rev.wrapping_add(1);
                let erev = self.entry_revs.entry(entry_key).or_insert(0);
                *erev = erev.wrapping_add(1);
            }
        }
    }
}

/// Canonical scope prefix for a coordinator or thread target.
pub fn scope_key_for(slug: &str, tid: Option<&str>) -> String {
    match tid {
        Some(t) => format!("{slug}:thread:{t}"),
        None => format!("{slug}:coord"),
    }
}

/// Canonical entry prefix combining scope and message key (e.g. `"demo:coord:entry:2"`).
pub fn entry_key_for(scope_key: &str, msg_key: &str) -> String {
    format!("{scope_key}:{msg_key}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutations_bump_entry_rev_and_retire_scope_locks_only_open_cards() {
        let mut store = GenUiStore::default();
        let sc = scope_key_for("demo", None);
        let e1 = entry_key_for(&sc, "entry:2");
        let e2 = entry_key_for(&sc, "entry:4");
        assert_eq!(store.entry_rev(&e1), 0);

        store.set_tab(&sc, &e1, "c1", 0, 2);
        assert_eq!(store.entry_rev(&e1), 1);
        assert_eq!(store.snapshot(&e1, false).get("c1").unwrap().tabs.get(&0), Some(&2));

        store.mark_answered(&sc, &e2, "c2", "Ship".into(), "Ship it".into());
        store.retire_scope(&sc);

        // Open card `c1` becomes Retired; already-Answered card `c2` keeps its Answered receipt.
        assert_eq!(store.snapshot(&e1, false).get("c1").unwrap().lock, CardLock::Retired);
        assert_eq!(
            store.snapshot(&e2, false).get("c2").unwrap().lock,
            CardLock::Answered { label: "Ship".into(), message: "Ship it".into() }
        );

        // Unlocking transitions to Unlocked, and a subsequent retire_scope retires it.
        store.unlock(&sc, &e2, "c2");
        assert_eq!(store.snapshot(&e2, false).get("c2").unwrap().lock, CardLock::Unlocked);
        store.retire_scope(&sc);
        assert_eq!(store.snapshot(&e2, false).get("c2").unwrap().lock, CardLock::Retired);
    }

    #[test]
    fn lru_evicts_oldest_cards_beyond_cap() {
        let mut store = GenUiStore::default();
        let sc = scope_key_for("demo", None);
        for i in 0..(MAX_CARDS + 10) {
            let ek = entry_key_for(&sc, &format!("entry:{i}"));
            store.set_tab(&sc, &ek, &format!("card:{i}"), 0, 1);
        }
        assert_eq!(store.cards.len(), MAX_CARDS);
        assert!(!store.cards.contains_key("card:0"));
        assert!(store.cards.contains_key(&format!("card:{}", MAX_CARDS + 9)));
    }

    #[test]
    fn table_filter_mut_does_not_bump_rev_or_reset_page_until_change() {
        let mut store = GenUiStore::default();
        let sc = scope_key_for("demo", None);
        let ek = entry_key_for(&sc, "entry:1");

        store.set_table_page(&sc, &ek, "c1", 0, 3);
        assert_eq!(store.entry_rev(&ek), 1);
        assert_eq!(store.snapshot(&ek, false).get("c1").unwrap().tables.get(&0).unwrap().page, 3);

        let _ = store.table_filter_mut(&sc, &ek, "c1", 0);
        assert_eq!(store.entry_rev(&ek), 1);
        assert_eq!(store.snapshot(&ek, false).get("c1").unwrap().tables.get(&0).unwrap().page, 3);

        store.on_table_filter_change(&sc, &ek, "c1", 0);
        assert_eq!(store.entry_rev(&ek), 2);
        assert_eq!(store.snapshot(&ek, false).get("c1").unwrap().tables.get(&0).unwrap().page, 0);
    }
}
