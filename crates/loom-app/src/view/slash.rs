//! The slash-skill picker on both composers. Typing `/` at the start of a message or after a
//! space or new line anywhere in it lists the skills a pi worker can load (name and
//! description), filtered as the name is typed. Up and Down move, Enter or Tab puts
//! `/skill-name ` in place of the typed `/word` (the rest of the draft stays), Esc closes it for
//! that word. A path (`/Users/x`), a URL or a slash inside a word opens nothing
//! ([`skills::picker_at`]).
//! Focus stays in the composer the whole time: the composer's own key hook drives the list.

use crate::compose::{GAP, Target};
use crate::listbox::{self, ComboboxA11y, ListAction};
use crate::state::{Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::skills::{self, Catalog};
use rune::{Align, El, KeyEvent, Side, TextEdit, Tx, col, row, text};
use rune_kit::Kit;

/// Rows shown at once; the list scrolls with the selection.
pub const ROWS: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct SlashState {
    /// The composer the list is open for, and the highlighted row (an index into the ranked
    /// matches).
    pub open: Option<(Target, usize)>,
    /// Esc closed the list for the `/` at this byte: it stays closed while the caret is in that
    /// word, and a later `/` opens it again.
    pub dismissed: Option<(Target, usize)>,
    /// Every skill, re-read when the list opens and the skill folders changed.
    pub catalog: Catalog,
    /// The first row drawn, kept as the highlight moves so going up past the window scrolls it
    /// by one row instead of jumping.
    pub top: usize,
}

impl SlashState {
    /// Close the list and forget an Esc: the draft was sent, replaced, or left behind.
    pub fn close(&mut self) {
        self.open = None;
        self.dismissed = None;
        self.top = 0;
    }
}

/// The `/` the caret is typing a skill name after, and the query: [`skills::picker_at`], outside
/// thread chips (a `/` in a thread's title is not a skill).
fn typing(d: &TextEdit) -> Option<(usize, &str)> {
    skills::picker_at(&d.text, d.focus).filter(|&(at, _)| !d.pills().any(|(r, _)| r.start <= at && at < r.end))
}

/// A composer's text changed: open, keep, or close its list.
pub fn edited(s: &mut UiState, target: Target) {
    let at = typing(s.draft(target)).map(|(at, _)| at);
    let repos: Vec<std::path::PathBuf> = s.project().map(|p| p.repos.iter().map(|r| std::path::PathBuf::from(&r.path)).collect()).unwrap_or_default();
    let st = &mut s.slash;
    // The other composer's list is not this one's.
    if st.open.is_some_and(|(t, _)| t != target) {
        st.open = None;
        st.top = 0;
    }
    let Some(at) = at else {
        if st.open.is_some_and(|(t, _)| t == target) {
            st.open = None;
            st.top = 0;
        }
        if st.dismissed.is_some_and(|(t, _)| t == target) {
            st.dismissed = None;
        }
        return;
    };
    if st.dismissed == Some((target, at)) {
        return;
    }
    st.dismissed = None;
    if st.open.map(|(t, _)| t) != Some(target) {
        // Opening: pick up user and project skills added or changed since the last time.
        st.catalog.refresh_for_repos(&repos);
    }
    st.open = Some((target, 0));
    st.top = 0;
}

/// One row in the slash picker: a built-in Loom command (`/btw`, `/better`) or an installed skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashEntry {
    Btw,
    Better,
    Skill(usize),
}

const BTW_NAME: &str = "btw";
const BTW_DESC: &str = "Read-only side question (not added to conversation)";
const BETTER_NAME: &str = "better";
const BETTER_DESC: &str = "Improve prompt with read-only repo context (⇧⌘P)";

impl SlashEntry {
    fn name(self, skills: &[skills::Skill]) -> &str {
        match self {
            SlashEntry::Btw => BTW_NAME,
            SlashEntry::Better => BETTER_NAME,
            SlashEntry::Skill(i) => &skills[i].name,
        }
    }
    fn description(self, skills: &[skills::Skill]) -> &str {
        match self {
            SlashEntry::Btw => BTW_DESC,
            SlashEntry::Better => BETTER_DESC,
            SlashEntry::Skill(i) => &skills[i].description,
        }
    }
}

/// The open list: its composer, the ranked matches, and the highlighted row (clamped). `None`
/// when nothing is open, a modal or another screen is in front, the composer is not live, the
/// caret has left the `/word`, or nothing matches.
pub fn visible(s: &UiState) -> Option<(Target, Vec<SlashEntry>, usize)> {
    let (target, sel) = s.slash.open?;
    if !composer_live(s, target) {
        return None;
    }
    let (at, q) = typing(s.draft(target))?;
    if s.slash.dismissed == Some((target, at)) {
        return None;
    }
    let provider = match target {
        Target::Coordinator => s.project().map(|p| s.effective(p).coordinator.provider).unwrap_or_else(|| "pi".to_owned()),
        Target::Thread => s.open_thread.as_deref().and_then(|tid| s.thread(tid)).map(|t| t.provider.clone()).unwrap_or_else(|| "pi".to_owned()),
    };
    let all = &s.slash.catalog.skills;
    let mut list: Vec<SlashEntry> = Vec::new();
    let leading = s.draft(target).text[..at].trim().is_empty();
    let ql = q.to_ascii_lowercase();
    // `/btw` is a built-in Coordinator-only read-only side question (must lead the message).
    if target == Target::Coordinator && leading && (ql.is_empty() || BTW_NAME.starts_with(&ql)) {
        list.push(SlashEntry::Btw);
    }
    // `/better` is Loom's native prompt-improvement command on both Coordinator and Thread composers.
    let show_better = leading && (ql.is_empty() || BETTER_NAME.starts_with(&ql));
    if show_better {
        list.push(SlashEntry::Better);
    }
    list.extend(
        skills::rank(q, all)
            .into_iter()
            .filter(|&i| all[i].loads_on(&provider) && !(show_better && all[i].name == BETTER_NAME))
            .map(SlashEntry::Skill),
    );
    (!list.is_empty()).then(|| {
        let sel = sel.min(list.len() - 1);
        (target, list, sel)
    })
}

/// A composer's picker can show: the main screen of a project is in front with no blocking modal
/// over it (the Checkpoints sheet is one), and for the thread composer, the open thread takes
/// messages.
pub fn composer_live(s: &UiState, target: Target) -> bool {
    if s.screen != Screen::Main || s.project().is_none() || crate::layers::has_blocking_modal(s) {
        return false;
    }
    target == Target::Coordinator || s.open_thread.as_deref().is_some_and(|tid| s.thread(tid).is_some_and(|t| !t.read_only()))
}

/// Combobox accessibility state for `target`'s composer while the slash list is open on it.
pub fn combobox(s: &UiState, target: Target) -> Option<ComboboxA11y> {
    let (t, list, sel) = visible(s)?;
    if t != target {
        return None;
    }
    let name = list[sel].name(&s.slash.catalog.skills);
    Some(ComboboxA11y { list_key: "slash-list", active_option: Some(format!("slash-item:{name}")), expanded: true })
}

/// The composer's key hook: Up, Down, Home, End, Enter, Tab and Esc drive an open list. `true`
/// consumes.
pub fn key(s: &mut UiState, target: Target, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some((t, list, sel)) = visible(s) else { return false };
    if t != target {
        return false;
    }
    let Some(action) = listbox::handle_key(ev, sel, list.len(), true) else { return false };
    tx.instant();
    match action {
        ListAction::Move(next) => {
            s.slash.top = listbox::follow_window(s.slash.top, next, list.len(), ROWS);
            s.slash.open = Some((t, next));
        }
        ListAction::Accept => {
            let name = list[sel].name(&s.slash.catalog.skills).to_owned();
            pick(s, t, &name, tx);
        }
        ListAction::Dismiss => {
            let Some((at, _)) = typing(s.draft(t)) else { return false };
            s.slash.dismissed = Some((t, at));
            s.slash.open = None;
            s.slash.top = 0;
        }
    }
    true
}

/// Put `/name` in place of the active `/query` span (up to the caret), the caret after it and a
/// space after that, and close the list. Text after the caret stays, a horizontal space that
/// already follows is not doubled, and the edit is one undo step. Nothing is sent.
pub fn pick(s: &mut UiState, target: Target, name: &str, tx: &mut Tx) {
    let edit = s.draft_mut(target);
    if let Some((at, end, spaced)) = typing(edit).map(|(at, q)| {
        let slash_len = edit.text[at..].chars().next().map_or(0, char::len_utf8);
        let end = at + slash_len + q.len();
        let spaced = edit.text[end..].starts_with([' ', '\t']);
        (at, end, spaced)
    }) {
        edit.set_selection(at, end);
        if spaced {
            edit.insert(&format!("/{name}"));
            // Step over the horizontal space that was already there.
            let after = edit.focus + edit.text[edit.focus..].chars().next().map_or(0, char::len_utf8);
            edit.set_caret(after);
        } else {
            edit.insert(&format!("/{name} "));
        }
    }
    s.slash.close();
    tx.focus(target.input(), false);
}

fn slash_item_row(k: &Kit, target: Target, name: String, desc: String, selected: bool) -> El {
    let desc_bounded = trunc::cap_words(&desc, 160);
    let item = row()
        .key(format!("slash-item:{name}")).w_full().px(10.0).py(6.0).gap(8.0).center_y().radius(k.radius.md)
        .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT }).hover(k.c.hover)
        .role("option").label(format!("/{name}")).description(desc_bounded.clone()).checked(selected)
        .on_press({ let name = name.clone(); move |s: &mut UiState, tx: &mut Tx| pick(s, target, &name, tx) })
        .child(trunc::end(text(format!("/{name}")).font(k.ty.small_medium).color(k.c.text_base), format!("/{name}")).shrink().min_w(0.0))
        .child(trunc::end(theme::faint(k, desc_bounded.clone()), desc_bounded).grow(1.0).shrink().min_w(0.0));
    col().w_full().px(4.0).child(item)
}

fn slash_footer(k: &Kit, list: &[SlashEntry]) -> El {
    let cmd_n = list.iter().filter(|e| matches!(e, SlashEntry::Btw | SlashEntry::Better)).count();
    let skill_n = list.len().saturating_sub(cmd_n);
    let count_label = if cmd_n > 0 && skill_n > 0 {
        format!("{} · {}", loom_core::words::plural(cmd_n, "command"), loom_core::words::plural(skill_n, "skill"))
    } else if cmd_n > 0 {
        loom_core::words::plural(cmd_n, "command")
    } else {
        loom_core::words::plural(skill_n, "skill")
    };
    let hint = "↑↓ move · ↩ pick · Esc close";
    row()
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(trunc::end(theme::faint(k, hint), hint).grow(1.0).shrink())
        .child(theme::faint(k, count_label).nowrap().key("slash-count"))
}

/// The list over its composer, when open.
pub fn popup(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some((target, list, sel)) = visible(s) else { return };
    let start = listbox::follow_window(s.slash.top, sel, list.len(), ROWS);
    let mut body = col().key("slash-list").w_full().py(4.0).role("listbox").label("Skills");
    for (i, &entry) in list.iter().enumerate().skip(start).take(ROWS) {
        let name = entry.name(&s.slash.catalog.skills).to_owned();
        let desc = entry.description(&s.slash.catalog.skills).to_owned();
        body = body.child(slash_item_row(k, target, name, desc, i == sel));
    }
    let width = match target {
        Target::Coordinator => s.composer_w,
        Target::Thread => s.thread_composer_w,
    };
    let panel = col()
        .key("slash")
        .w(if width > 1.0 { width } else { 460.0 })
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.alpha(k.c.std_border, 0.5))
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Skills")
        .anchored_fit(target.anchor(), Side::Top, Align::Start, GAP)
        .origin(0.0, 1.0)
        .child(super::popover_hit_shield())
        .child(body)
        .child(slash_footer(k, &list));
    layer.push(theme::motion::appear(k.elevate(panel, &k.elevation.md), theme::motion::POPOVER));
}
