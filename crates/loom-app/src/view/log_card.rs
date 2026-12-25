//! A command's output as a log card (DESIGN.md, Components > Log card): a lifted card holding a
//! recessed well, with a quiet severity filter bar (only when there is something to filter) and
//! one Mono row per line. Each row is a single `rich` text (timestamp, level, message, `key=value`
//! fields in the Value Inks), led by a 6 pt severity dot for warn and error. The header names the
//! command and how it ended; the footer says what the stream is doing in words, beside the weave
//! while it streams.
//!
//! The parse lives in `loom_core::logstream`; this module keeps one parsed stream per card and
//! feeds it only the lines that are new, so a live card parses each line once.

use loom_core::logstream::{Columns, LogFilter, LogLevel, LogLine, LogStream, SpanRole, StyledSpan, ValueKind, parse_line};
use loom_core::words;
use rune::{Color, El, ScrollSpec, Span, col, el, rich, row, text};
use rune_kit::{Button, Kit};

use crate::state::UiState;
use crate::theme;
use crate::trunc;

/// Rows shown before the well scrolls.
pub const VISIBLE_ROWS: usize = 14;
/// One row: the 18 pt Mono line and 2 pt of air.
const ROW_H: f32 = 20.0;
/// The well's inset from the card's edge.
const WELL_INSET: f32 = 6.0;
/// The filter bar shows from this many lines, and only when more than one level is present.
pub const FILTER_FROM: usize = 6;

/// One card's own state: opened or folded by hand (`None` follows the command's status), its
/// filter, and the newest line it shows while paused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogCardState {
    pub open: Option<bool>,
    pub filter: LogFilter,
    pub paused_at: Option<u64>,
    /// Paused because the reader scrolled up: scrolling back to the end resumes.
    pub auto_paused: bool,
}

/// A card's parsed stream and how much of the text it has read: whole lines only while the
/// command runs, so a line split across two updates is parsed once, whole.
#[derive(Clone, Debug, Default)]
pub struct Parsed {
    text: String,
    consumed: usize,
    live: bool,
    stream: LogStream,
}

impl Parsed {
    /// Bring the stream up to `new`. Appended text parses only its new lines; text whose head was
    /// cut (the stored output keeps its tail) is matched against what was read, and only a
    /// different text starts over.
    pub fn update(&mut self, new: &str, live: bool) {
        if self.text == new && self.live == live && !self.text.is_empty() {
            return;
        }
        let end = if live { new.rfind('\n').map_or(0, |i| i + 1) } else { new.len() };
        let read = &self.text[..self.consumed];
        let from = if new.starts_with(read) {
            Some(self.consumed)
        } else {
            shifted(read, new)
        };
        match from {
            Some(from) if from <= end => self.stream.push_text(&new[from..end]),
            Some(_) => {}
            None => {
                self.stream = LogStream::default();
                self.stream.push_text(&new[..end]);
            }
        }
        self.consumed = end.max(from.unwrap_or(0).min(new.len()));
        self.text = new.to_owned();
        self.live = live;
    }

    pub fn stream(&self) -> &LogStream {
        &self.stream
    }

    /// The line still being written (no newline yet) while the command runs.
    pub fn partial(&self) -> Option<&str> {
        let rest = self.text.get(self.consumed..)?;
        (self.live && !rest.trim().is_empty()).then_some(rest)
    }
}

/// Where `new` continues text already read when its head was cut: the offset in `new` just past
/// what `read` covers. Only line starts are tried, and the whole overlap must match.
fn shifted(read: &str, new: &str) -> Option<usize> {
    if read.is_empty() {
        return None;
    }
    let first = new.split_inclusive('\n').next()?;
    if first.is_empty() || !first.ends_with('\n') {
        return None;
    }
    read.match_indices(first).filter(|(d, _)| *d == 0 || read.as_bytes()[d - 1] == b'\n').find_map(|(d, _)| new.starts_with(&read[d..]).then(|| read.len() - d))
}

/// What a card shows and where it lives.
pub struct Source<'a> {
    /// Its state's key in [`UiState::log_cards`] (`<tid>:<n>`).
    pub id: String,
    /// Its element key (`log:<n>`); every part's key starts with it.
    pub key: String,
    pub title: String,
    /// The quiet words at the header's end ("Bash · running"); the exit code joins them.
    pub meta: String,
    /// The command ended in failure: the header's words take the Failed ink.
    pub failed: bool,
    /// What produced the output (the command), in Mono on the header line after the title.
    pub source: String,
    pub text: &'a str,
    /// The command is still running.
    pub live: bool,
}

/// Whether a command's card is open: as the reader left it, else open while it runs or after it
/// failed.
pub fn is_open(s: &UiState, id: &str, status: loom_core::model::ToolStatus) -> bool {
    use loom_core::model::ToolStatus;
    s.log_cards.get(id).and_then(|c| c.open).unwrap_or(matches!(status, ToolStatus::Running | ToolStatus::Error))
}

/// Open or fold a card by hand, from what it shows now.
pub fn toggle(s: &mut UiState, id: &str, open_now: bool) {
    s.log_cards.entry(id.to_owned()).or_default().open = Some(!open_now);
}

fn card_head(k: &Kit, src: &Source<'_>, meta: &str, paused: bool, waiting: usize, latest: u64) -> El {
    let key = src.key.as_str();
    let source = src.source.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut head = row()
        .key(format!("{key}:head"))
        .w_full()
        .pl(14.0)
        .pr(10.0)
        .pt(10.0)
        .pb(8.0)
        .gap(8.0)
        .center_y()
        .child(text(src.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(row().grow(1.0).shrink().min_w(0.0).children((!source.is_empty()).then(|| trunc::middle(text(source.clone()).key(format!("{key}:source")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted), source.clone()).shrink().min_w(0.0))))
        .child(text(meta.to_owned()).key(format!("{key}:meta")).font(k.ty.small).color(if src.failed { theme::tool_ink(k, loom_core::model::ToolStatus::Error) } else { k.c.text_muted }).nowrap());
    if src.live || paused {
        let id = src.id.clone();
        let label = if paused { if waiting > 0 { format!("Resume · {} new", words::number(waiting)) } else { "Resume".to_owned() } } else { "Pause".to_owned() };
        let pause = Button::new(label)
            .variant(theme::SECONDARY_BUTTON)
            .icon(if paused { &theme::PLAY } else { &theme::PAUSE })
            .pressed(paused)
            .help(if paused { "Show the lines that came in while paused, and follow new ones" } else { "Hold the lines where they are while the command keeps running" })
            .on_press(move |s: &mut UiState| {
                let c = s.log_cards.entry(id.clone()).or_default();
                c.paused_at = if c.paused_at.is_some() { None } else { Some(latest) };
                c.auto_paused = false;
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key(format!("{key}:pause"));
        head = head.child(pause);
    }
    let id = src.id.clone();
    head.child(theme::icon_button(k, &theme::CHEVRON_DOWN, "Hide output").row().on_press(move |s: &mut UiState| toggle(s, &id, true)).build().key(format!("{key}:hide")))
}

fn card_filters(k: &Kit, src_id: &str, key: &str, filter: LogFilter, counts: loom_core::logstream::LogCounts, well_r: f32) -> El {
    let chip_r = theme::concentric_radius(well_r, 4.0, 4.0);
    let chip_fill = if k.dark { k.c.layer_02 } else { k.c.bg_base };
    let mut filters = row().key(format!("{key}:filters")).w_full().px(4.0).pt(4.0).gap(2.0).role("tablist").label("Filter lines by level");
    for f in LogFilter::ALL {
        let on = filter == f;
        let id = src_id.to_owned();
        let n = f.count(counts);
        let chip = row()
            .key(format!("{key}:filter:{}", f.label().to_ascii_lowercase()))
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(chip_r)
            .fill(if on { chip_fill } else { Color::TRANSPARENT })
            .role("tab")
            .checked(on)
            .label(format!("{} {}", f.label(), words::number(n)))
            .focusable(true)
            .on_press(move |s: &mut UiState| s.log_cards.entry(id.clone()).or_default().filter = f)
            .child(text(f.label()).font(k.ty.text_xsmall_medium).color(if on { k.c.text_base } else { k.c.text_muted }))
            .child(text(words::number(n)).font(theme::mono(k.ty.text_xsmall)).color(theme::log_faint(k)));
        filters = filters.child(theme::motion::press(k.interactive(chip.clip_rounded(chip_r))));
    }
    filters
}

fn card_well(
    k: &Kit,
    src: &Source<'_>,
    stream: &LogStream,
    partial: Option<&LogLine>,
    st: &LogCardState,
    counts: loom_core::logstream::LogCounts,
) -> El {
    let key = src.key.as_str();
    let levels = [counts.info, counts.warn, counts.error].iter().filter(|&&n| n > 0).count();
    let show_filters = counts.all >= FILTER_FROM && levels > 1;
    let filter = if show_filters { st.filter } else { LogFilter::All };
    let well_r = theme::concentric_radius(k.radius.lg, WELL_INSET, 6.0);
    let ts = stream.has_timestamps() || partial.is_some_and(|l| l.timestamp.is_some());
    let lv = stream.has_levels() || partial.is_some_and(|l| l.classified);
    let shown: Vec<&LogLine> = stream.visible_lines(filter, st.paused_at).into_iter().chain(partial.into_iter().filter(|l| filter.matches(l.level))).collect();
    let columns = Columns { timestamp: ts, level: lv };
    let version = (stream.version(), stream.latest_seq(), partial.map(|l| l.raw.clone()), filter, st.paused_at, k.dark, columns);
    let rows = rune::memo(format!("{key}:rows"), version, || {
        let mut list = col().key(format!("{key}:rows")).w_full().role("list").label("Log lines").selection_group(true);
        if shown.is_empty() {
            let words = if stream.is_empty() && partial.is_none() { "No output yet".to_owned() } else { format!("No {} lines", filter.label().to_ascii_lowercase()) };
            return list.child(row().key(format!("{key}:empty")).h(ROW_H).pl(11.0).center_y().child(text(words).font(k.ty.text_xsmall).color(theme::log_faint(k))));
        }
        if shown.len() > VISIBLE_ROWS * 4 {
            list = list.growth(rune::GrowthSpec::default()).virtualize(ROW_H);
        }
        list.children(shown.iter().map(|l| log_row(k, key, l, columns)))
    });
    let (id, latest, live) = (src.id.clone(), stream.latest_seq(), src.live);
    let scroll = col()
        .key(format!("{key}:scroll"))
        .w_full()
        .max_h(ROW_H * VISIBLE_ROWS as f32 + 12.0)
        .min_h(0.0)
        .px(6.0)
        .pt(if show_filters { 4.0 } else { 6.0 })
        .pb(6.0)
        .scroll(ScrollSpec::stick_bottom())
        .scroll_edge_fade(theme::SCROLL_FADE)
        .on_at_bottom_if(move |s: &mut UiState, at| {
            let c = s.log_cards.entry(id.clone()).or_default();
            match (at, c.paused_at, c.auto_paused) {
                (false, None, _) if live => {
                    (c.paused_at, c.auto_paused) = (Some(latest), true);
                    true
                }
                (true, Some(_), true) => {
                    (c.paused_at, c.auto_paused) = (None, false);
                    true
                }
                _ => false,
            }
        })
        .child(rows);
    let filters = show_filters.then(|| card_filters(k, &src.id, key, filter, counts, well_r));
    col().key(format!("{key}:well")).w_full().radius(well_r).fill(theme::log_well(k)).border(1.0, k.c.border_weak).clip_rounded(well_r).children(filters).child(k.scroll_bar(scroll))
}

fn card_foot(s: &UiState, k: &Kit, src: &Source<'_>, paused: bool, n: usize, waiting: usize) -> El {
    let key = src.key.as_str();
    let lines = words::plural_with(n, "line", "lines");
    let (status, weave) = match (src.live, paused) {
        (_, true) if waiting > 0 => (format!("Paused · {lines} · {} new", words::number(waiting)), false),
        (_, true) => (format!("Paused · {lines}"), false),
        (true, false) => (format!("Streaming · {lines}"), true),
        (false, false) => (lines, false),
    };
    let mut left = row().key(format!("{key}:status")).gap(8.0).center_y().role("status").label(status.clone());
    if weave && !crate::scope::centre_has_live_strand(s) {
        left = left.child(crate::dither::live(s, theme::log_faint(k), k.c.text_accent).key(format!("{key}:weave")).a11y_hidden());
    }
    left = left.child(text(status).key(format!("{key}:status-text")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap());
    row().key(format!("{key}:foot")).w_full().px(14.0).pt(8.0).pb(9.0).gap(16.0).center_y().child(left)
}

pub fn card(s: &UiState, k: &Kit, src: Source) -> El {
    let st = s.log_cards.get(&src.id).cloned().unwrap_or_default();
    let mut cache = s.log_streams.borrow_mut();
    let parsed = cache.entry(src.id.clone()).or_default();
    parsed.update(src.text, src.live);
    let stream = parsed.stream();
    let partial = if st.paused_at.is_none() { parsed.partial().map(|p| parse_line(stream.latest_seq() + 1, p)) } else { None };
    let counts = stream.counts_up_to(st.paused_at);
    let waiting = st.paused_at.map_or(0, |p| stream.buffered_since(p, LogFilter::All));
    let paused = st.paused_at.is_some();
    let meta = match stream.exit_code() {
        Some(code) => format!("{} · exit {code}", src.meta),
        None => src.meta.clone(),
    };
    let head = card_head(k, &src, &meta, paused, waiting, stream.latest_seq());
    let well = card_well(k, &src, stream, partial.as_ref(), &st, counts);
    let foot = card_foot(s, k, &src, paused, counts.all, waiting);
    theme::lifted_card(k)
        .key(src.key.clone())
        .max_w(theme::COLUMN)
        .role("group")
        .label(format!("{}, {}, {meta}", src.title, words::plural_with(counts.all, "line", "lines")))
        .child(head)
        .child(col().w_full().px(WELL_INSET).child(well))
        .child(foot)
}

/// One line: a 6 pt severity dot (empty gutter for info) and the line as one styled text, cut at
/// the end with the whole line on hover.
fn log_row(k: &Kit, key: &str, l: &LogLine, columns: Columns) -> El {
    let (line, spans) = l.layout_spans(columns);
    let spans: Vec<Span> = spans.iter().map(|sp: &StyledSpan| Span::new(sp.start, sp.end).color(span_ink(k, sp.role))).collect();
    let dot = el().size(6.0, 6.0).radius(3.0).fill(theme::severity_ink(k, l.level).unwrap_or(Color::TRANSPARENT)).a11y_hidden();
    let words = rich(line, spans).font(k.ty.mono).color(k.c.text_base).selectable(true).selection_color(k.selection());
    row()
        .key(format!("{key}:row:{}", l.seq))
        .w_full()
        .h(ROW_H)
        .gap(8.0)
        .center_y()
        .role("listitem")
        .label(l.raw.clone())
        .child(dot)
        .child(trunc::end(words, l.raw.clone()).grow(1.0).shrink().min_w(0.0))
}

fn span_ink(k: &Kit, role: SpanRole) -> Color {
    let v = theme::value_inks(k);
    match role {
        SpanRole::Timestamp | SpanRole::Separator | SpanRole::Key => theme::log_faint(k),
        SpanRole::Level(LogLevel::Info) => v.info,
        SpanRole::Level(level) => theme::severity_ink(k, level).unwrap_or(v.info),
        SpanRole::Message => k.c.text_base,
        SpanRole::Value(ValueKind::Str) => v.string,
        SpanRole::Value(ValueKind::Num) => v.number,
        SpanRole::Value(ValueKind::Path) => v.path,
        SpanRole::Value(ValueKind::Plain) => k.c.text_muted,
    }
}

#[cfg(test)]
mod tests {
    use super::Parsed;

    #[test]
    fn a_live_stream_parses_whole_lines_once() {
        let mut p = Parsed::default();
        p.update("18:23:02 info a\n18:23:03 warn b", true);
        assert_eq!(p.stream().len(), 1);
        assert_eq!(p.partial(), Some("18:23:03 warn b"));
        p.update("18:23:02 info a\n18:23:03 warn b\n18:23:04 error c\n", true);
        assert_eq!(p.stream().len(), 3);
        assert_eq!(p.partial(), None);
        assert_eq!(p.stream().counts().warn, 1);
        // Finished: the last line counts even without a newline.
        p.update("18:23:02 info a\n18:23:03 warn b\n18:23:04 error c\nok", false);
        assert_eq!(p.stream().len(), 4);
        assert_eq!(p.stream().latest_seq(), 4);
    }

    #[test]
    fn a_cut_head_keeps_the_lines_already_read() {
        let mut p = Parsed::default();
        p.update("one\ntwo\nthree\n", true);
        // The stored output kept its tail: "one" fell off the front, "four" arrived.
        p.update("two\nthree\nfour\n", true);
        assert_eq!(p.stream().len(), 4, "only the new line is parsed");
        assert_eq!(p.stream().latest_seq(), 4);
        // Unrelated text starts over.
        p.update("other\n", false);
        assert_eq!(p.stream().len(), 1);
    }
}
