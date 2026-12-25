//! Generative UI in agent messages: a ```` ```openui ```` fence parsed by `loom-genui`
//! (`loom_core::openui`) and drawn natively on `rune` + `rune-kit` (`DESIGN.md`).
//!
//! Wired into [`crate::prose::markdown_with`] through `Markdown::code_frame`: a parsed `openui`
//! fence becomes native UI keyed `<message key>:openui:<i>`; an invalid fence falls back to the
//! ordinary code card. Buttons and Choice options stay disabled while streaming, read-only, or
//! locked/retired, re-check live state on press, and honor `confirm:` via `Confirm::OpenUi`.

mod charts;
mod forms;
mod tables;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use loom_core::hub::{Command, SendMode, Target};
use loom_core::model::ProjectStatus;
use loom_core::openui::{
    Action, CardStyle, ChoiceOption, Document, Node, StepItem, StepStatus, SuggestionItem, TabPane,
    Tone, Variant,
};
use rune::{El, TextStyle, Tx, col, row, text};
use rune_kit::markdown::CodeFrame;
use rune_kit::{Button, ButtonVariant, Collapsible, ControlSize, Kit, Progress, SegmentedControl};

use crate::genui::{CardLock, CardSnapshot, GenUiCardState, entry_key_for, scope_key_for};
use crate::prose::ThreadRef;
use crate::state::{Confirm, UiState};
use crate::{theme, trunc};

/// Who a card's `@ToAssistant` message goes to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ActionTarget {
    Coordinator { slug: String },
    Thread { slug: String, tid: String },
    ReadOnly,
}

impl ActionTarget {
    pub fn coordinator(slug: &str, status: ProjectStatus) -> ActionTarget {
        if status == ProjectStatus::Active {
            ActionTarget::Coordinator { slug: slug.to_owned() }
        } else {
            ActionTarget::ReadOnly
        }
    }

    pub fn thread(slug: &str, tid: &str, status: ProjectStatus) -> ActionTarget {
        if status == ProjectStatus::Active {
            ActionTarget::Thread { slug: slug.to_owned(), tid: tid.to_owned() }
        } else {
            ActionTarget::ReadOnly
        }
    }

    pub fn scope_key(&self) -> String {
        match self {
            ActionTarget::Coordinator { slug } => scope_key_for(slug, None),
            ActionTarget::Thread { slug, tid } => scope_key_for(slug, Some(tid)),
            ActionTarget::ReadOnly => "readonly".to_owned(),
        }
    }

    fn refused(&self, s: &UiState) -> Option<&'static str> {
        let active = |slug: &str| s.projects.iter().any(|p| p.slug == slug && p.status == ProjectStatus::Active);
        match self {
            ActionTarget::ReadOnly => Some("This message is read-only: its buttons do nothing here."),
            ActionTarget::Coordinator { slug } if !active(slug) => Some("The project is paused: resume it to send messages."),
            ActionTarget::Thread { slug, .. } if !active(slug) => Some("The project is paused: resume it to send messages."),
            ActionTarget::Thread { slug, tid } if s.views.get(slug).is_none_or(|v| !v.threads.iter().any(|t| t.id == *tid)) => {
                Some("This thread no longer exists.")
            }
            ActionTarget::Coordinator { .. } | ActionTarget::Thread { .. } => None,
        }
    }
}

/// Is this fence generative UI?
pub fn is_openui(language: Option<&str>) -> bool {
    language.is_some_and(|l| l.eq_ignore_ascii_case("openui"))
}

/// What `Markdown::code_frame` draws for one fence: native UI for a parsed `openui` fence, else
/// the kit's code `card` with hover/focus corner actions (`crate::prose::code_actions`).
#[expect(clippy::too_many_arguments, reason = "forwards code-frame render inputs including thread titles and card snapshot")]
pub fn code_frame(
    k: &Kit,
    card: El,
    f: &CodeFrame<'_>,
    key: &str,
    streaming: bool,
    target: &ActionTarget,
    cwd: Option<&std::path::Path>,
    threads: &BTreeMap<String, ThreadRef>,
    snapshot: &CardSnapshot,
) -> El {
    let arriving = streaming || f.open;
    if is_openui(f.language)
        && let Ok(doc) = parsed(f.source, arriving).as_ref()
    {
        let scope_key = target.scope_key();
        let entry_key = entry_key_for(&scope_key, key);
        let block_key = format!("{key}:openui:{}", f.index);
        return col().w_full().child(render_with_state(
            k,
            doc,
            &block_key,
            &scope_key,
            &entry_key,
            !arriving,
            target,
            threads,
            snapshot,
        ));
    }
    let spec = (!arriving && !f.source.trim().is_empty())
        .then(|| loom_core::runnable::runnable(f.source, loom_core::runnable::Source::Fence(f.language.unwrap_or("")), cwd))
        .flatten();
    let label = if spec.is_some() { "Copy command" } else { "Copy code" };
    let run_key = spec.as_ref().map(|_| format!("{key}:code-run:{}", f.index));
    crate::prose::code_actions(k, card, f.source, format!("{key}:code-copy:{}", f.index), run_key, label, spec, cwd, arriving)
}

const PARSED_MAX: usize = 256;
type Parsed = Rc<Result<Document, loom_core::openui::ParseError>>;

thread_local! {
    static PARSED: RefCell<HashMap<(u64, usize, bool), Parsed>> = RefCell::new(HashMap::new());
}

fn parsed(source: &str, streaming: bool) -> Parsed {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    let key = (h.finish(), source.len(), streaming);
    if let Some(hit) = PARSED.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let out = Rc::new(loom_core::openui::parse(source, streaming));
    PARSED.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= PARSED_MAX {
            c.clear();
        }
        c.insert(key, out.clone());
    });
    out
}

/// Resolve known `t-NNNN` (or `@t-NNNN`) thread IDs inside `src` to their human titles per
/// DESIGN.md ("The Title, Not the Id Rule").
pub fn resolve_thread_ids(src: &str, threads: &HashMap<String, String>) -> (String, Option<String>) {
    if threads.is_empty() || !src.contains("t-") {
        return (src.to_owned(), None);
    }
    let trimmed = src.trim();
    let bare = trimmed.strip_prefix('@').unwrap_or(trimmed);
    if let Some(title) = threads.get(bare) {
        return (title.clone(), Some(trunc::thread_help(title, bare)));
    }
    let bytes = src.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut out = String::with_capacity(src.len());
    let mut tips: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let at_prefix = bytes[i] == b'@' && i + 3 < bytes.len() && bytes[i + 1] == b't' && bytes[i + 2] == b'-';
        let bare_prefix = bytes[i] == b't' && i + 2 < bytes.len() && bytes[i + 1] == b'-';
        if (at_prefix || bare_prefix) && (i == 0 || !is_word(bytes[i - 1])) {
            let id_start = if at_prefix { i + 1 } else { i };
            let mut j = id_start + 2;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > id_start + 2 && (j == bytes.len() || !is_word(bytes[j])) {
                let id = &src[id_start..j];
                if let Some(title) = threads.get(id) {
                    out.push_str(title);
                    if !seen.iter().any(|x| x == id) {
                        seen.push(id.to_owned());
                        tips.push(trunc::thread_help(title, id));
                    }
                    i = j;
                    continue;
                }
            }
        }
        let Some(ch) = src[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    if tips.is_empty() { (src.to_owned(), None) } else { (out, Some(tips.join("; "))) }
}

pub fn target_threads(s: &UiState, target: &ActionTarget) -> HashMap<String, String> {
    let slug = match target {
        ActionTarget::Coordinator { slug } | ActionTarget::Thread { slug, .. } => Some(slug.as_str()),
        ActionTarget::ReadOnly => s.current.as_deref(),
    };
    slug.and_then(|sl| s.views.get(sl))
        .map(|v| v.threads.iter().map(|t| (t.id.clone(), t.title.clone())).collect())
        .unwrap_or_default()
}

/// Render a parsed `Document` with default (empty) card state (used by playground & unit callers).
pub fn render(k: &Kit, doc: &Document, key: &str, live: bool, target: &ActionTarget) -> El {
    let empty = BTreeMap::new();
    let snap = CardSnapshot::default();
    let scope = target.scope_key();
    let entry = entry_key_for(&scope, key);
    render_with_state(k, doc, key, &scope, &entry, live, target, &empty, &snap)
}

/// Render with explicit `UiState::genui_cards` snapshot (for playground labs with live state).
pub fn render_live(s: &UiState, k: &Kit, doc: &Document, key: &str, live: bool, target: &ActionTarget) -> El {
    let empty = BTreeMap::new();
    let scope = target.scope_key();
    let entry = entry_key_for(&scope, key);
    let snap = s.genui_cards.snapshot(&entry, false);
    render_with_state(k, doc, key, &scope, &entry, live, target, &empty, &snap)
}

#[expect(clippy::too_many_arguments, reason = "forwards message scope, entry key, thread titles, and card snapshot")]
pub fn render_with_state(
    k: &Kit,
    doc: &Document,
    key: &str,
    scope_key: &str,
    entry_key: &str,
    live: bool,
    target: &ActionTarget,
    threads: &BTreeMap<String, ThreadRef>,
    snapshot: &CardSnapshot,
) -> El {
    let titles: HashMap<String, String> = threads.iter().map(|(id, r)| (id.clone(), r.title.clone())).collect();
    let card_key = format!("{scope_key}:{key}");
    let stored = snapshot.get(&card_key);
    let effective_lock = match stored.map(|st| &st.lock) {
        Some(CardLock::Answered { label, message }) => CardLock::Answered { label: label.clone(), message: message.clone() },
        Some(CardLock::Retired) => CardLock::Retired,
        Some(CardLock::Unlocked) => CardLock::Unlocked,
        Some(CardLock::Open) | None if snapshot.scope_retired => CardLock::Retired,
        Some(CardLock::Open) | None => CardLock::Open,
    };
    let mut cx = Cx {
        k,
        key,
        scope_key,
        entry_key,
        card_key: &card_key,
        live: live && *target != ActionTarget::ReadOnly,
        target,
        titles: &titles,
        stored,
        lock: &effective_lock,
        doc,
        controls: forms::doc_controls(&doc.root),
        mode: ModalMode::Inline,
        buttons: 0,
        charts: 0,
        tables: 0,
        tabs: 0,
        disclosures: 0,
        has_reply_controls: false,
    };
    let root_el = cx.node(&doc.root, false);
    let mut group = col().key(key.to_owned()).w_full().gap(6.0).role("group").label("Generated view").child(root_el);
    if cx.has_reply_controls
        && let Some(footer) = cx.lock_footer()
    {
        group = group.child(footer);
    }
    group
}

static EXPAND_ICON: rune::Icon = rune::Icon {
    name: "openui-expand",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2.5h4v4M13.5 2.5L9 7M6.5 13.5h-4v-4M2.5 13.5L7 9"/></g>"#,
};

/// Render the expanded modal dialog for `s.genui_expanded`, if any.
pub fn expanded_dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(exp) = s.genui_expanded.as_ref() else { return };
    let snap = s.genui_cards.snapshot(&exp.entry_key, false);
    let card_key = format!("{}:{}", exp.scope_key, exp.key);
    let stored = snap.get(&card_key);
    let effective_lock = match stored.map(|st| &st.lock) {
        Some(CardLock::Answered { label, message }) => CardLock::Answered { label: label.clone(), message: message.clone() },
        Some(CardLock::Retired) => CardLock::Retired,
        Some(CardLock::Unlocked) => CardLock::Unlocked,
        Some(CardLock::Open) | None if snap.scope_retired => CardLock::Retired,
        Some(CardLock::Open) | None => CardLock::Open,
    };
    let mut cx = Cx {
        k,
        key: &exp.key,
        scope_key: &exp.scope_key,
        entry_key: &exp.entry_key,
        card_key: &card_key,
        live: exp.target != ActionTarget::ReadOnly,
        target: &exp.target,
        titles: &exp.threads,
        stored,
        lock: &effective_lock,
        doc: &exp.doc,
        controls: forms::doc_controls(&exp.doc.root),
        mode: ModalMode::Expanded,
        buttons: 0,
        charts: 0,
        tables: 0,
        tabs: 0,
        disclosures: 0,
        has_reply_controls: false,
    };
    let body = cx.node(&exp.doc.root, false);
    crate::view::dialog::Dialog::new("openui-expand", &exp.title)
        .open(true)
        .width(920.0)
        .max_height(680.0)
        .on_close(|s| s.genui_expanded = None)
        .child(body)
        .build(k, layer);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModalMode {
    Inline,
    Expanded,
}

pub(super) struct Cx<'a> {
    pub(super) k: &'a Kit,
    pub(super) key: &'a str,
    scope_key: &'a str,
    entry_key: &'a str,
    card_key: &'a str,
    live: bool,
    target: &'a ActionTarget,
    titles: &'a HashMap<String, String>,
    stored: Option<&'a GenUiCardState>,
    lock: &'a CardLock,
    pub(super) doc: &'a Document,
    pub(super) controls: Rc<Vec<loom_core::openui::FormControlMeta>>,
    pub(super) mode: ModalMode,
    buttons: usize,
    charts: usize,
    tables: usize,
    tabs: usize,
    disclosures: usize,
    has_reply_controls: bool,
}

struct CardHeader<'a> {
    title: Option<&'a str>,
    subtitle: Option<&'a str>,
    badge: Option<&'a str>,
    badge_tone: Tone,
    style: CardStyle,
    expandable: bool,
}

impl<'a> Cx<'a> {
    pub(super) fn next_btn(&mut self) -> usize {
        let idx = self.buttons;
        self.buttons += 1;
        self.has_reply_controls = true;
        idx
    }

    #[expect(clippy::wildcard_enum_match_arm, reason = "non-form components are rendered by node()")]
    fn form_el(&mut self, n: &Node, in_row: bool) -> Option<El> {
        let el = match n {
            Node::Form { title, submit_label, message, confirm, children } => {
                self.form_node(title.as_deref(), submit_label.as_deref(), message.as_deref(), confirm.as_deref(), children)
            }
            Node::Submit { label, message, variant, confirm } => {
                self.submit_node(label, message.as_deref(), *variant, confirm.as_deref(), None)
            }
            Node::Input { label, bind, value, placeholder, kind, rule } => {
                self.input_node(label, bind, value, placeholder.as_deref(), *kind, rule.required)
            }
            Node::TextArea { label, bind, value, placeholder, rows, rule } => {
                self.textarea_node(label, bind, value, placeholder.as_deref(), *rows, rule.required)
            }
            Node::Select { label, bind, options, value, required } => self.select_node(label, bind, options, value, *required),
            Node::Segmented { label, bind, options, value } => self.segmented_node(label, bind, options, value),
            Node::Radio { label, bind, options, value, required } => self.radio_node(label, bind, options, value, *required),
            Node::Toggle { label, bind, value, description } => self.toggle_node(label, bind, *value, description.as_deref()),
            Node::Checkbox { label, bind, value, description } => self.checkbox_node(label, bind, *value, description.as_deref()),
            Node::Stepper { label, bind, value, min, max, step, unit } => {
                self.stepper_node(label, bind, forms::RangeSpec { default: *value, min: *min, max: *max, step: *step, unit: unit.as_deref() })
            }
            Node::Slider { label, bind, value, min, max, step, unit } => {
                self.slider_node(label, bind, forms::RangeSpec { default: *value, min: *min, max: *max, step: *step, unit: unit.as_deref() })
            }
            _ => return None,
        };
        Some(if in_row { el.grow(1.0).shrink().min_w(0.0) } else { el.w_full() })
    }

    pub(super) fn resolve(&self, s: &str) -> (String, Option<String>) {
        resolve_thread_ids(s, self.titles)
    }
    pub(super) fn card_state(&self) -> Option<&'a GenUiCardState> {
        self.stored
    }
    pub(super) fn owner_keys(&self) -> (String, String, String) {
        (self.scope_key.to_owned(), self.entry_key.to_owned(), self.card_key.to_owned())
    }
    pub(super) fn card_ctx(&self) -> (String, String, String) {
        (self.scope_key.to_owned(), self.entry_key.to_owned(), self.card_key.to_owned())
    }
    pub(super) fn next_chart(&mut self) -> usize {
        let i = self.charts;
        self.charts += 1;
        i
    }
    pub(super) fn next_table(&mut self) -> usize {
        let i = self.tables;
        self.tables += 1;
        i
    }
    fn replies_live(&self) -> bool {
        self.live && matches!(self.lock, CardLock::Open | CardLock::Unlocked)
    }

    fn lock_footer(&self) -> Option<El> {
        let k = self.k;
        match self.lock {
            CardLock::Open | CardLock::Unlocked => None,
            CardLock::Answered { label, .. } => {
                let (shown, _) = self.resolve(label);
                let (sc, ek, ck) = self.owner_keys();
                let change = Button::new("Change")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .help("Unlock this card to pick again")
                    .on_press(move |s: &mut UiState| s.genui_cards.unlock(&sc, &ek, &ck))
                    .build(k)
                    .key(format!("{}:unlock", self.key));
                Some(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .px(4.0)
                        .child(
                            row()
                                .gap(6.0)
                                .center_y()
                                .child(rune::icon(&rune_kit::glyphs::CHECK_SMALL, 13.0).color(k.c.success.icon).a11y_hidden())
                                .child(text(format!("Sent \u{00b7} {shown}")).font(k.ty.caption()).color(k.c.text_muted)),
                        )
                        .child(change)
                        .key(format!("{}:answered", self.key)),
                )
            }
            CardLock::Retired => Some(
                row()
                    .w_full()
                    .px(4.0)
                    .child(text("Superseded by a newer message").font(k.ty.caption()).color(k.c.text_faint))
                    .key(format!("{}:retired", self.key)),
            ),
        }
    }

    #[expect(clippy::too_many_lines, reason = "exhaustive dispatch across catalog components")]
    fn node(&mut self, n: &Node, in_row: bool) -> El {
        if let Some(el) = self.viz_node(n, in_row) {
            return el;
        }
        if let Some(el) = self.form_el(n, in_row) {
            return el;
        }
        let k = self.k;
        let fill = |e: El| if in_row { e.grow(1.0).shrink().min_w(0.0) } else { e.w_full() };
        match n {
            Node::Card { title, subtitle, badge, badge_tone, style, expandable, children } => {
                self.card(
                    CardHeader {
                        title: title.as_deref(),
                        subtitle: subtitle.as_deref(),
                        badge: badge.as_deref(),
                        badge_tone: *badge_tone,
                        style: *style,
                        expandable: *expandable,
                    },
                    children,
                    in_row,
                )
            }
            Node::Stack { gap, children } => fill(self.children(col().gap(*gap), children)),
            Node::Row { gap, wrap, children } => {
                let r = self.row_node(*gap, *wrap, children);
                if in_row { r.grow(1.0).shrink().min_w(0.0) } else { r }
            }
            Node::Heading { text: t, level } => self.heading(t, *level, in_row),
            Node::Text { text: t, tone } => self.text_node(t, *tone, in_row),
            Node::Badge { label, tone } => theme::pill(k, label.clone(), ink(k, *tone)),
            Node::Notice { title, text: body, tone } => fill(self.notice(title.as_deref(), body, *tone)),
            Node::KeyValue { items } => fill(self.key_values(items)),
            Node::Table { columns, rows, opts } => fill(self.table(columns, rows, opts)),
            Node::DataTable { columns, rows, searchable, page_size, opts } => {
                fill(self.data_table(columns, rows, *searchable, *page_size, opts))
            }
            Node::Checklist { items, bind } => {
                if let Some(b) = bind {
                    fill(self.interactive_checklist(items, b))
                } else {
                    fill(self.checklist(items))
                }
            }
            Node::Progress { fraction, label } => fill(self.progress_node(*fraction, label.as_deref())),
            Node::Tabs { items } => fill(self.tabs(items)),
            Node::Disclosure { title, content, open } => fill(self.disclosure(title, content, *open)),
            Node::Steps { items } => fill(self.steps(items)),
            Node::Choice { prompt, options } => fill(self.choice(prompt.as_deref(), options)),
            Node::Suggestions { items } => fill(self.suggestions(items)),
            Node::Button { label, action, variant, confirm } => {
                let btn = self.button(label, action, *variant, confirm.as_deref());
                if in_row { btn } else { row().w_full().child(btn) }
            }
            Node::Metrics { .. }
            | Node::Metric(_)
            | Node::BarChart { .. }
            | Node::BarList { .. }
            | Node::LineChart { .. }
            | Node::AreaChart { .. }
            | Node::ShareBar { .. }
            | Node::DonutChart { .. }
            | Node::Ring { .. }
            | Node::Sparkline { .. }
            | Node::Form { .. }
            | Node::Submit { .. }
            | Node::Input { .. }
            | Node::TextArea { .. }
            | Node::Select { .. }
            | Node::Segmented { .. }
            | Node::Radio { .. }
            | Node::Toggle { .. }
            | Node::Checkbox { .. }
            | Node::Stepper { .. }
            | Node::Slider { .. } => col(),
        }
    }

    fn row_node(&mut self, gap: f32, wrap: bool, children: &[Node]) -> El {
        let mut r = row().w_full().gap(gap).center_y();
        if wrap {
            r = r.flex_wrap();
        }
        for c in children {
            r = r.child(self.node(c, true));
        }
        r
    }

    fn text_node(&self, t: &str, tone: Tone, in_row: bool) -> El {
        let k = self.k;
        let (shown, tip) = self.resolve(t);
        let mut e = selectable(k, text(shown).font(k.ty.body).color(ink(k, tone)));
        if let Some(tip) = tip {
            e = e.help(tip);
        }
        if in_row { e.shrink().min_w(0.0) } else { e.w_full() }
    }

    fn progress_node(&self, fraction: f32, label: Option<&str>) -> El {
        let mut p = Progress::new(Some(fraction)).show_value();
        if let Some(l) = label {
            let (shown, _) = self.resolve(l);
            p = p.label(shown);
        }
        p.build(self.k)
    }

    fn viz_node(&mut self, n: &Node, in_row: bool) -> Option<El> {
        let fill = |e: El| if in_row { e.grow(1.0).shrink().min_w(0.0) } else { e.w_full() };
        match n {
            Node::Metrics { items } => Some(fill(self.metrics(items))),
            Node::Metric(m) => Some(fill(self.metric_tile(m, in_row))),
            Node::BarChart { title, data, horizontal, height, unit } => {
                Some(fill(self.bar_chart(title.as_deref(), data, *horizontal, *height, unit.as_deref())))
            }
            Node::BarList { title, items, unit } => {
                Some(fill(self.bar_chart(title.as_deref(), items, true, 160.0, unit.as_deref())))
            }
            Node::LineChart { title, labels, series, height, unit } => {
                Some(fill(self.line_chart(title.as_deref(), labels, series, *height, unit.as_deref())))
            }
            Node::AreaChart { title, labels, series, height, unit } => {
                Some(fill(self.area_chart(title.as_deref(), labels, series, *height, unit.as_deref())))
            }
            Node::ShareBar { title, segments, unit } => Some(fill(self.share_bar(title.as_deref(), segments, unit.as_deref()))),
            Node::DonutChart { title, segments, center, unit } => {
                Some(fill(self.donut_chart(title.as_deref(), segments, center.as_deref(), unit.as_deref())))
            }
            Node::Ring { fraction, label, value_text, tone } => {
                Some(fill(self.ring(*fraction, label.as_deref(), value_text.as_deref(), *tone)))
            }
            Node::Sparkline { values, label, tone } => Some(fill(self.sparkline(values, label.as_deref(), *tone))),
            Node::Card { .. }
            | Node::Stack { .. }
            | Node::Row { .. }
            | Node::Heading { .. }
            | Node::Text { .. }
            | Node::Badge { .. }
            | Node::Notice { .. }
            | Node::KeyValue { .. }
            | Node::Table { .. }
            | Node::DataTable { .. }
            | Node::Checklist { .. }
            | Node::Progress { .. }
            | Node::Tabs { .. }
            | Node::Disclosure { .. }
            | Node::Steps { .. }
            | Node::Choice { .. }
            | Node::Suggestions { .. }
            | Node::Button { .. }
            | Node::Form { .. }
            | Node::Submit { .. }
            | Node::Input { .. }
            | Node::TextArea { .. }
            | Node::Select { .. }
            | Node::Segmented { .. }
            | Node::Radio { .. }
            | Node::Toggle { .. }
            | Node::Checkbox { .. }
            | Node::Stepper { .. }
            | Node::Slider { .. } => None,
        }
    }

    fn card(&mut self, header: CardHeader<'_>, children: &[Node], in_row: bool) -> El {
        let k = self.k;
        let mut c = match header.style {
            CardStyle::Card => theme::card(k).px(14.0).py(12.0).gap(10.0),
            CardStyle::Flat => col().w_full().gap(10.0),
        };
        let show_expand =
            (header.expandable || forms::has_expandable_viz(children)) && self.mode == ModalMode::Inline && self.live;
        if header.title.is_some() || header.subtitle.is_some() || header.badge.is_some() || show_expand {
            let mut head_col = col().gap(2.0).grow(1.0).shrink().min_w(0.0);
            if let Some(t) = header.title {
                let (shown, tip) = self.resolve(t);
                let mut h = selectable(k, text(shown).font(k.ty.ui_medium).color(k.c.text_base)).role("heading").level(3);
                if let Some(tip) = tip {
                    h = h.help(tip);
                }
                head_col = head_col.child(h);
            }
            if let Some(sub) = header.subtitle {
                let (shown, tip) = self.resolve(sub);
                let mut s = selectable(k, text(shown).font(k.ty.caption()).color(k.c.text_muted));
                if let Some(tip) = tip {
                    s = s.help(tip);
                }
                head_col = head_col.child(s);
            }
            let mut head_row = row().w_full().gap(8.0).center_y().justify_between().child(head_col);
            if let Some(b) = header.badge {
                head_row = head_row.child(theme::pill(k, b.to_owned(), ink(k, header.badge_tone)));
            }
            if show_expand {
                let exp_title = header.title.unwrap_or("Expanded view").to_owned();
                let exp_doc = self.doc.clone();
                let exp_key = self.key.to_owned();
                let exp_scope = self.scope_key.to_owned();
                let exp_entry = self.entry_key.to_owned();
                let exp_card = self.card_key.to_owned();
                let exp_target = self.target.clone();
                let exp_threads = self.titles.clone();
                let expand_btn = theme::icon_button(k, &EXPAND_ICON, "Expand view")
                    .row()
                    .on_press(move |s: &mut UiState| {
                        s.genui_expanded = Some(crate::genui::ExpandedGenUi {
                            title: exp_title.clone(),
                            doc: exp_doc.clone(),
                            target: exp_target.clone(),
                            scope_key: exp_scope.clone(),
                            entry_key: exp_entry.clone(),
                            card_key: exp_card.clone(),
                            key: exp_key.clone(),
                            threads: Rc::new(exp_threads.clone()),
                        });
                    })
                    .build()
                    .key(format!("{}:expand", self.key));
                head_row = head_row.child(expand_btn);
            }
            c = c.child(head_row);
        }
        let c = self.children(c, children);
        if in_row { c.grow(1.0).shrink().min_w(0.0) } else { c }
    }

    fn heading(&self, t: &str, level: u8, in_row: bool) -> El {
        let k = self.k;
        let font = match level {
            1 => TextStyle { size: 20.0, line_height: 26.0, ..k.ty.body_medium },
            2 => TextStyle { size: 16.0, line_height: 22.0, ..k.ty.body_medium },
            _ => k.ty.ui_medium,
        };
        let (shown, tip) = self.resolve(t);
        let mut e = selectable(k, text(shown).font(font).color(k.c.text_base)).role("heading").level(u32::from(level));
        if let Some(tip) = tip {
            e = e.help(tip);
        }
        if in_row { e.shrink().min_w(0.0) } else { e.w_full() }
    }

    /// Mix 2 compliant notice banner: concentric 28 pt semantic icon tile + soft tinted fill (zero edge bars).
    fn notice(&self, title: Option<&str>, body: &str, tone: Tone) -> El {
        let k = self.k;
        let c = ink(k, tone);
        let icon = match tone {
            Tone::Success => &rune_kit::glyphs::CIRCLE_CHECK,
            Tone::Warning => &rune_kit::glyphs::WARNING,
            Tone::Danger => &rune_kit::glyphs::CIRCLE_X,
            Tone::Base | Tone::Muted | Tone::Faint | Tone::Accent | Tone::Neutral => &rune_kit::glyphs::INFO,
        };
        let mut copy = col().gap(2.0).grow(1.0).shrink().min_w(0.0);
        if let Some(t) = title {
            let (shown, tip) = self.resolve(t);
            let mut h = selectable(k, text(shown).font(k.ty.text_small_medium).color(k.c.text_base));
            if let Some(tip) = tip {
                h = h.help(tip);
            }
            copy = copy.child(h);
        }
        let (shown, tip) = self.resolve(body);
        let mut b = selectable(k, text(shown).font(k.ty.text_small).color(k.c.text_base));
        if let Some(tip) = tip {
            b = b.help(tip);
        }
        copy = copy.child(b);
        row()
            .w_full()
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .radius(k.radius.md)
            .fill(c.alpha(if k.dark { 0.12 } else { 0.08 }))
            .child(theme::state_tile(k, icon, c))
            .child(copy)
    }

    fn tabs(&mut self, items: &[TabPane]) -> El {
        let k = self.k;
        let idx = self.tabs;
        self.tabs += 1;
        let active = self.stored.and_then(|st| st.tabs.get(&idx).copied()).unwrap_or(0).min(items.len().saturating_sub(1));
        let labels: Vec<String> = items.iter().map(|t| self.resolve(&t.label).0).collect();
        let (sc, ek, ck) = self.owner_keys();
        let seg = SegmentedControl::new(&labels, Some(active))
            .label("Section tabs")
            .fit()
            .as_tabs()
            .scrolls(false)
            .on_pick(move |s: &mut UiState, picked, _| s.genui_cards.set_tab(&sc, &ek, &ck, idx, picked))
            .build(&theme::segmented_kit(k))
            .key(format!("{}:tabs:{idx}", self.key));
        let mut wrap = col().w_full().gap(10.0).child(row().w_full().child(seg));
        if let Some(pane) = items.get(active) {
            wrap = wrap.child(self.node(&pane.content, false));
        }
        wrap
    }

    fn disclosure(&mut self, title: &str, content: &Node, default_open: bool) -> El {
        let k = self.k;
        let idx = self.disclosures;
        self.disclosures += 1;
        let is_open = self.stored.and_then(|st| st.disclosures.get(&idx).copied()).unwrap_or(default_open);
        let (shown, _) = self.resolve(title);
        let (sc, ek, ck) = self.owner_keys();
        let mut c = Collapsible::new(shown, is_open)
            .arrow_always()
            .control_size(ControlSize::Regular)
            .on_toggle(move |s: &mut UiState| s.genui_cards.toggle_disclosure(&sc, &ek, &ck, idx, default_open));
        if is_open {
            c = c.child(col().w_full().pt(6.0).child(self.node(content, false)));
        }
        c.build(k).key(format!("{}:disc:{idx}", self.key))
    }

    fn steps(&self, items: &[StepItem]) -> El {
        let k = self.k;
        let mut list = col().w_full().gap(0.0).role("list");
        for (i, step) in items.iter().enumerate() {
            let last = i + 1 == items.len();
            let (title_shown, title_tip) = self.resolve(&step.title);
            let marker = step_marker(k, step.status);
            let mut rail = col().w(18.0).items_center().child(marker);
            if !last {
                rail = rail.child(rune::el().w(1.0).grow(1.0).min_h(12.0).fill(k.c.border_weak).a11y_hidden());
            }
            let mut body = col().grow(1.0).shrink().min_w(0.0).gap(2.0).pb(if last { 0.0 } else { 10.0 });
            let mut ttl = selectable(
                k,
                text(title_shown).font(k.ty.text_small_medium).color(if step.status == StepStatus::Pending {
                    k.c.text_muted
                } else {
                    k.c.text_base
                }),
            );
            if let Some(tip) = title_tip {
                ttl = ttl.help(tip);
            }
            body = body.child(ttl);
            if let Some(detail) = &step.detail {
                let (d_shown, d_tip) = self.resolve(detail);
                let mut d = selectable(k, text(d_shown).font(k.ty.caption()).color(k.c.text_muted));
                if let Some(tip) = d_tip {
                    d = d.help(tip);
                }
                body = body.child(d);
            }
            list = list.child(row().w_full().gap(10.0).role("listitem").child(rail).child(body));
        }
        list
    }

    fn choice(&mut self, prompt: Option<&str>, options: &[ChoiceOption]) -> El {
        let k = self.k;
        self.has_reply_controls = true;
        let enabled = self.replies_live();
        let mut wrap = col().w_full().gap(6.0);
        if let Some(p) = prompt {
            let (shown, tip) = self.resolve(p);
            let mut h = selectable(k, text(shown).font(k.ty.text_small_medium).color(k.c.text_base));
            if let Some(tip) = tip {
                h = h.help(tip);
            }
            wrap = wrap.child(h);
        }
        for opt in options {
            wrap = wrap.child(self.choice_row(opt, enabled));
        }
        wrap
    }

    /// One option row, drawn like the report card's decision rows (DESIGN.md, "Decision card"): the
    /// label leads, the consequence sits under it, and the whole row is the button.
    fn choice_row(&mut self, opt: &ChoiceOption, enabled: bool) -> El {
        let k = self.k;
        let key = format!("{}:btn:{}", self.key, self.buttons);
        self.buttons += 1;
        let action = Action::ToAssistant(opt.message.clone());
        let mut help = what_it_does(self.target, &action);
        if opt.confirm.is_some() {
            help = format!("Asks you first. {help}");
        }
        let danger = opt.variant == Variant::Danger;
        let recommended = !danger && opt.badge.as_deref().is_some_and(|b| b.trim().eq_ignore_ascii_case("recommended"));
        let (words, mut said) = self.choice_words(opt, enabled);

        let border = if danger && enabled {
            k.c.danger.icon
        } else if recommended || (opt.variant == Variant::Contrast && enabled) {
            k.c.text_accent
        } else {
            k.c.border_weak
        };
        let mut r = row()
            .w_full()
            .gap(8.0)
            .px(10.0)
            .py(8.0)
            .center_y()
            .radius(k.radius.md)
            .border(1.0, border)
            .child(words);
        // Colour alone does not say it: a danger option names itself.
        if danger {
            r = r.child(theme::pill(k, "Destructive", k.c.danger.icon));
            said.push("Destructive".to_owned());
        }
        if let Some(b) = &opt.badge {
            let tone = if recommended { k.c.text_accent } else { k.c.text_muted };
            r = r.child(theme::pill(k, b.clone(), tone));
            said.push(b.clone());
        }
        // One sentence per part, whether or not the part brought its own full stop.
        let said = said.iter().map(|p| p.trim_end_matches('.')).collect::<Vec<_>>().join(". ");
        if !enabled {
            return r.role("listitem").label(said).key(key);
        }
        let (target, label_owned, confirm) = (self.target.clone(), opt.label.clone(), opt.confirm.clone());
        let card_ctx = self.owner_keys();
        let r = r
            .role("button")
            .label(said)
            .focusable(true)
            .help(help)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                trigger_action(s, tx, &target, &action, &label_owned, confirm.as_deref(), danger, Some(&card_ctx));
            })
            .press_scale(theme::motion::PRESS_SCALE)
            .key(key);
        k.interactive(r)
    }

    /// A Choice row's leading column, and the parts its accessible label reads.
    fn choice_words(&self, opt: &ChoiceOption, enabled: bool) -> (El, Vec<String>) {
        let k = self.k;
        let (shown, tip) = self.resolve(&opt.label);
        let ink = if enabled { k.c.text_base } else { k.c.text_muted };
        let mut title = text(shown.clone()).font(k.ty.ui_medium).color(ink).wrap_anywhere().shrink().min_w(0.0);
        if let Some(tip) = tip {
            title = title.help(tip);
        }
        let mut words = col().gap(2.0).grow(1.0).shrink().min_w(0.0).child(title);
        let mut said = vec![shown];
        if let Some(desc) = &opt.description {
            let (d_shown, d_tip) = self.resolve(desc);
            said.push(d_shown.clone());
            let mut d = text(d_shown).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere();
            if let Some(tip) = d_tip {
                d = d.help(tip);
            }
            words = words.child(d);
        }
        (words, said)
    }

    fn suggestions(&mut self, items: &[SuggestionItem]) -> El {
        let k = self.k;
        self.has_reply_controls = true;
        let enabled = self.replies_live();
        let mut r = row().w_full().gap(6.0).flex_wrap().center_y();
        for item in items {
            let key = format!("{}:btn:{}", self.key, self.buttons);
            self.buttons += 1;
            let action = Action::ToAssistant(item.message.clone());
            let help = what_it_does(self.target, &action);
            let (shown, _) = self.resolve(&item.label);
            let (target, label_owned, card_ctx) = (self.target.clone(), item.label.clone(), self.owner_keys());
            let chip = Button::new(shown)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .disabled(!enabled)
                .help(help)
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    trigger_action(s, tx, &target, &action, &label_owned, None, false, Some(&card_ctx));
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(key);
            r = r.child(chip);
        }
        r
    }

    fn children(&mut self, mut c: El, children: &[Node]) -> El {
        for n in children {
            c = c.child(self.node(n, false));
        }
        c
    }

    fn key_values(&self, items: &[(String, String)]) -> El {
        let k = self.k;
        let mut c = col().gap(6.0);
        for (key, value) in items {
            let (shown, tip) = self.resolve(value);
            let mut val = selectable(k, text(shown).font(k.ty.text_small).color(k.c.text_base)).grow(1.0).shrink().min_w(0.0);
            if let Some(tip) = tip {
                val = val.help(tip);
            }
            c = c.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .child(selectable(k, text(key.clone()).font(k.ty.text_small).color(k.c.text_muted)).w(120.0).shrink())
                    .child(val),
            );
        }
        c
    }

    fn checklist(&self, items: &[(String, bool)]) -> El {
        let k = self.k;
        let mut c = col().gap(6.0).role("list");
        for (label, checked) in items {
            let (shown, tip) = self.resolve(label);
            let mut mark = row().size(16.0, 16.0).center().radius(4.0).a11y_hidden();
            mark = if *checked {
                mark.fill(k.c.text_accent).child(rune::icon(k.glyph.check_small, 12.0).color(k.c.bg_base))
            } else {
                mark.border(1.0, k.c.border_base)
            };
            let mut lbl = selectable(
                k,
                text(shown.clone()).font(k.ty.text_small).color(if *checked { k.c.text_muted } else { k.c.text_base }),
            )
            .grow(1.0)
            .shrink()
            .min_w(0.0);
            if let Some(tip) = tip {
                lbl = lbl.help(tip);
            }
            c = c.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .role("listitem")
                    .label(format!("{shown}: {}", if *checked { "done" } else { "not done" }))
                    .child(mark)
                    .child(lbl),
            );
        }
        c
    }

    fn button(&mut self, label: &str, action: &Action, variant: Variant, confirm: Option<&str>) -> El {
        let k = self.k;
        let key = format!("{}:btn:{}", self.key, self.buttons);
        self.buttons += 1;
        let is_reply = matches!(action, Action::ToAssistant(_));
        if is_reply {
            self.has_reply_controls = true;
        }
        let enabled = match action {
            Action::Copy(_) => true,
            Action::OpenUrl(_) => self.live,
            Action::ToAssistant(_) => self.replies_live(),
        };
        let mut help = what_it_does(self.target, action);
        if confirm.is_some() {
            help = format!("Asks you first. {help}");
        }
        let (target, action, label_owned, confirm, danger) =
            (self.target.clone(), action.clone(), label.to_owned(), confirm.map(str::to_owned), variant == Variant::Danger);
        let card_ctx = self.owner_keys();
        Button::new(label.to_owned())
            .variant(button_variant(variant))
            .control_size(ControlSize::Regular)
            .disabled(!enabled)
            .help(help)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                trigger_action(s, tx, &target, &action, &label_owned, confirm.as_deref(), danger, Some(&card_ctx));
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key(key)
    }
}

fn button_variant(v: Variant) -> ButtonVariant {
    match v {
        Variant::Neutral => ButtonVariant::Neutral,
        Variant::Contrast => ButtonVariant::Contrast,
        Variant::Outline => ButtonVariant::Outline,
        Variant::Ghost => ButtonVariant::Ghost,
        Variant::Danger => ButtonVariant::Danger,
    }
}

fn step_marker(k: &Kit, status: StepStatus) -> El {
    match status {
        StepStatus::Done => row()
            .size(18.0, 18.0)
            .center()
            .radius(9.0)
            .fill(k.c.success.icon.alpha(0.16))
            .child(rune::icon(&rune_kit::glyphs::CHECK_SMALL, 12.0).color(k.c.success.icon))
            .a11y_hidden(),
        StepStatus::Active => row()
            .size(18.0, 18.0)
            .center()
            .radius(9.0)
            .fill(k.c.text_accent.alpha(0.16))
            .child(theme::dot(k.c.text_accent))
            .a11y_hidden(),
        StepStatus::Warning => row()
            .size(18.0, 18.0)
            .center()
            .radius(9.0)
            .fill(k.c.warning.icon.alpha(0.16))
            .child(rune::icon(&rune_kit::glyphs::WARNING, 11.0).color(k.c.warning.icon))
            .a11y_hidden(),
        StepStatus::Error => row()
            .size(18.0, 18.0)
            .center()
            .radius(9.0)
            .fill(k.c.danger.icon.alpha(0.16))
            .child(rune::icon(&rune_kit::glyphs::CIRCLE_X, 11.0).color(k.c.danger.icon))
            .a11y_hidden(),
        StepStatus::Pending => row()
            .size(18.0, 18.0)
            .center()
            .child(rune::el().size(8.0, 8.0).radius(4.0).border(1.5, k.c.border_strong))
            .a11y_hidden(),
    }
}

#[expect(clippy::too_many_arguments, reason = "forwards action dispatch inputs including optional confirmation and card context")]
fn trigger_action(
    s: &mut UiState,
    tx: &mut Tx,
    target: &ActionTarget,
    action: &Action,
    label: &str,
    confirm: Option<&str>,
    danger: bool,
    card_ctx: Option<&(String, String, String)>,
) {
    match confirm {
        Some(c) => match matches!(action, Action::ToAssistant(_)).then(|| target.refused(s)).flatten() {
            Some(why) => s.toast(why),
            None => {
                s.confirm = Some(Confirm::OpenUi {
                    target: target.clone(),
                    action: action.clone(),
                    label: label.to_owned(),
                    confirm: c.to_owned(),
                    danger,
                    card: card_ctx.cloned().map(Box::new),
                });
            }
        },
        None => {
            if press(s, tx, target, action)
                && let Action::ToAssistant(msg) = action
                && let Some((sc, ek, ck)) = card_ctx
            {
                s.genui_cards.mark_answered(sc, ek, ck, label.to_owned(), msg.clone());
            }
        }
    }
}

/// What a button's action does, in one line: its tooltip, and the confirmation's detail.
pub fn what_it_does(target: &ActionTarget, action: &Action) -> String {
    match action {
        Action::ToAssistant(m) => format!(
            "Sends \u{201c}{m}\u{201d} {}",
            if matches!(target, ActionTarget::Thread { .. }) { "to this thread" } else { "to the coordinator" }
        ),
        Action::OpenUrl(u) => format!("Opens {u}"),
        Action::Copy(_) => "Copies text to clipboard".to_owned(),
    }
}

/// The confirmation's title from the button's label: "Ship it?" from "Ship it", "Ship it?" or
/// "Ship it…", never "Ship it??".
pub fn confirm_title(label: &str) -> String {
    format!("{}?", label.trim_end_matches(['?', '\u{2026}', '.', '!', ' ']))
}

/// Execute an action after re-checking live state; returns `true` when the action succeeded.
pub fn press(s: &mut UiState, tx: &mut Tx, target: &ActionTarget, action: &Action) -> bool {
    match action {
        Action::Copy(text) => {
            tx.copy(text.clone());
            s.toast("Copied.");
            true
        }
        Action::OpenUrl(url) => match loom_core::openui::web_url(url) {
            Some(u) => {
                if tx.open_url(&u).is_err() {
                    s.toast("Could not open the link.");
                    false
                } else {
                    true
                }
            }
            None => {
                s.toast("That link is not a web address, so it was not opened.");
                false
            }
        },
        Action::ToAssistant(text) => {
            if let Some(why) = target.refused(s) {
                s.toast(why);
                return false;
            }
            match target {
                ActionTarget::Coordinator { slug } => {
                    s.send(Command::Send { slug: slug.clone(), target: Target::Coordinator, text: text.clone(), mode: SendMode::Now });
                    true
                }
                ActionTarget::Thread { slug, tid } => {
                    s.send(Command::Send { slug: slug.clone(), target: Target::Thread(tid.clone()), text: text.clone(), mode: SendMode::Now });
                    true
                }
                ActionTarget::ReadOnly => false,
            }
        }
    }
}

pub(super) fn selectable(k: &Kit, t: El) -> El {
    t.wrap_anywhere().selectable(true).selection_color(k.selection())
}

pub(super) fn ink(k: &Kit, tone: Tone) -> rune::Color {
    match tone {
        Tone::Base => k.c.text_base,
        Tone::Muted | Tone::Neutral => k.c.text_muted,
        Tone::Faint => k.c.text_faint,
        Tone::Accent => k.c.text_accent,
        Tone::Success => k.c.success.icon,
        Tone::Warning => k.c.warning.icon,
        Tone::Danger => k.c.danger.icon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::openui::{Align, Column, build_csv, format_usd_cell, is_usd_column};

    #[test]
    fn only_openui_fences_are_generative() {
        assert!(is_openui(Some("openui")) && is_openui(Some("OpenUI")));
        assert!(!is_openui(None) && !is_openui(Some("json")) && !is_openui(Some("rust")));
    }

    #[test]
    fn a_paused_project_reads_only() {
        assert_eq!(ActionTarget::coordinator("p", ProjectStatus::Active), ActionTarget::Coordinator { slug: "p".into() });
        assert_eq!(ActionTarget::coordinator("p", ProjectStatus::Paused), ActionTarget::ReadOnly);
        assert_eq!(ActionTarget::thread("p", "t", ProjectStatus::Active), ActionTarget::Thread { slug: "p".into(), tid: "t".into() });
        assert_eq!(ActionTarget::thread("p", "t", ProjectStatus::Paused), ActionTarget::ReadOnly);
    }

    #[test]
    fn a_confirmation_title_ends_in_one_question_mark() {
        assert_eq!(confirm_title("Ship it"), "Ship it?");
        assert_eq!(confirm_title("Ship it?"), "Ship it?");
        assert_eq!(confirm_title("Delete all\u{2026}"), "Delete all?");
        assert_eq!(confirm_title("Go!  "), "Go?");
    }

    #[test]
    fn usd_columns_format_numbers_to_two_decimals() {
        assert!(
            is_usd_column(&Column { label: "USD".into(), align: Align::End })
                && is_usd_column(&Column { label: "Cost (USD)".into(), align: Align::End })
                && !is_usd_column(&Column { label: "Item".into(), align: Align::Start })
        );
        assert_eq!(format_usd_cell("12.5"), "12.50");
        assert_eq!(format_usd_cell("30"), "30.00");
        assert_eq!(format_usd_cell("$42.5"), "$42.50");
        assert_eq!(format_usd_cell("\u{2013}"), "\u{2013}");
    }

    #[test]
    fn csv_escapes_commas_and_quotes() {
        let cols = vec![Column { label: "Name".into(), align: Align::Start }, Column { label: "Note".into(), align: Align::Start }];
        let rows: Vec<Vec<String>> = vec![vec!["a,b".into(), "say \"hi\"".into()]];
        assert_eq!(build_csv(&cols, &rows), "Name,Note\n\"a,b\",\"say \"\"hi\"\"\"");
    }

    #[test]
    fn parses_are_cached_per_source_and_mode() {
        let a = parsed("root = Text(\"x\")", false);
        assert!(Rc::ptr_eq(&a, &parsed("root = Text(\"x\")", false)));
        assert!(!Rc::ptr_eq(&a, &parsed("root = Text(\"x\")", true)));
        assert!(parsed("root = Nope()", false).is_err());
    }

    #[test]
    fn resolve_thread_ids_replaces_known_ids_and_preserves_id_in_tooltip() {
        let mut threads = HashMap::new();
        threads.insert("t-0001".into(), "Fix flaky checkout total test".into());
        threads.insert("t-0002".into(), "Add Apple Pay button to cart".into());
        let (shown, tip) = resolve_thread_ids("t-0001", &threads);
        assert_eq!(shown, "Fix flaky checkout total test");
        assert!(tip.as_deref().is_some_and(|t| t.contains("t-0001")));
        let (shown2, tip2) = resolve_thread_ids("Merges t-0001 and @t-0002 into main.", &threads);
        assert_eq!(shown2, "Merges Fix flaky checkout total test and Add Apple Pay button to cart into main.");
        assert!(tip2.as_deref().is_some_and(|t| t.contains("t-0001") && t.contains("t-0002")));
        let (unchanged, no_tip) = resolve_thread_ids("t-9999 stays literal", &threads);
        assert_eq!(unchanged, "t-9999 stays literal");
        assert!(no_tip.is_none());
    }
}
