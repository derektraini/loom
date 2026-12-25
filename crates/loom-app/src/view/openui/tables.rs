//! Upgraded `Table` (striped, compact, total row, min/max highlights, caption, Copy CSV) and
//! interactive `DataTable` (local search filter, column header sort, pagination, Copy CSV).

use std::sync::LazyLock;

use loom_core::openui::{
    Align, Column, SortOrder, TableDensity, TableOpts, TableStyle, TableTotal, build_csv, compute_highlights,
    filter_and_sort_indices, format_usd_cell, is_usd_column,
};
use loom_core::pills::{self, PillTone};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};

use super::{Cx, selectable};
use crate::genui::TableUiState;
use crate::state::UiState;
use crate::{emphasis, theme};

static EMPTY_EDIT: LazyLock<TextEdit> = LazyLock::new(|| TextEdit::new(""));

/// A plain `Table` shorter than this carries no Copy CSV button: the header row would be louder
/// than the data. `DataTable` always has one.
const CSV_MIN_ROWS: usize = 5;

/// One resolved table cell. `pill` is set when the whole cell is a status word.
#[derive(Clone)]
struct Cell {
    text: String,
    tip: Option<String>,
    pill: Option<(&'static str, PillTone)>,
}

/// A whole cell that reads as status: `[[Word]]` (any known word, with or without a detail) in any
/// column, or a bare canonical state word in any column but the first, which names the row.
fn status_cell(s: &str, column: usize) -> Option<(String, &'static str, PillTone)> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix("[[").and_then(|r| r.strip_suffix("]]")) {
        let (label, tone, detail) = pills::lookup_with_detail(inner)?;
        return Some((format!("{label}{detail}"), label, tone));
    }
    if column == 0 {
        return None;
    }
    let (label, tone) = pills::PILLS.iter().find(|(label, _)| *label == s).copied()?;
    matches!(tone, PillTone::Error | PillTone::Warning | PillTone::Success | PillTone::Danger)
        .then(|| (label.to_owned(), label, tone))
}

impl Cx<'_> {
    pub(super) fn table(&mut self, columns: &[Column], rows: &[Vec<String>], opts: &TableOpts) -> El {
        let idx = self.next_table();
        let resolved = self.resolve_rows(columns, rows);
        let grid = render_grid(self.k, columns, &resolved, opts, None);
        wrap_with_chrome(self.k, self, grid, columns, &resolved, opts.caption.as_deref(), idx)
    }

    pub(super) fn data_table(
        &mut self,
        columns: &[Column],
        rows: &[Vec<String>],
        searchable: bool,
        page_size: usize,
        opts: &TableOpts,
    ) -> El {
        let k = self.k;
        let idx = self.next_table();
        let resolved = self.resolve_rows(columns, rows);
        let plain_rows: Vec<Vec<String>> =
            resolved.iter().map(|r| r.iter().map(|c| c.text.clone()).collect()).collect();
        let state: Option<&TableUiState> = self.card_state().and_then(|st| st.tables.get(&idx));
        let query = state.map(|t| t.filter.text.trim().to_ascii_lowercase()).unwrap_or_default();
        let sort_col = state.and_then(|t| t.sort_col);
        let mut indices = filter_and_sort_indices(&plain_rows, &query, sort_col);
        let filtered_len = indices.len();
        let page_size = page_size.max(1);
        let page_count = filtered_len.div_ceil(page_size).max(1);
        let page = state.map_or(0, |t| t.page).min(page_count - 1);
        let start = page * page_size;
        let end = (start + page_size).min(filtered_len);
        let page_rows: Vec<Vec<Cell>> =
            indices.drain(start..end).map(|ri| resolved[ri].clone()).collect();

        let (sc, ek, ck) = self.owner_keys();
        let sort_ctx = SortHeaderCtx {
            scope: sc,
            entry: ek,
            card: ck,
            table_idx: idx,
            sort_col,
            el_key: self.key.to_owned(),
        };
        let grid = render_grid(k, columns, &page_rows, opts, Some(&sort_ctx));

        let count_text = if query.is_empty() {
            format!("{} rows", resolved.len())
        } else {
            format!("{filtered_len} of {} rows", resolved.len())
        };
        let toolbar = self.datatable_toolbar(idx, searchable, state, count_text, columns, &resolved);

        let mut wrap = col().w_full().gap(6.0);
        if let Some(cap) = &opts.caption {
            let (shown, _) = self.resolve(cap);
            wrap = wrap.child(selectable(k, text(shown).font(k.ty.caption()).color(k.c.text_muted)));
        }
        wrap = wrap.child(toolbar).child(grid);

        if page_count > 1 {
            let win = PageWindow { page, count: page_count, start, end, total: filtered_len };
            wrap = wrap.child(self.datatable_pager(idx, win));
        }
        wrap
    }

    fn datatable_toolbar(
        &self,
        idx: usize,
        searchable: bool,
        state: Option<&TableUiState>,
        count_text: String,
        columns: &[Column],
        resolved: &[Vec<Cell>],
    ) -> El {
        let k = self.k;
        let mut toolbar = row().w_full().gap(8.0).center_y().justify_between();
        if searchable {
            let edit = state.map_or_else(|| &*EMPTY_EDIT, |t| &t.filter);
            let (sc_e, ek_e, ck_e) = self.owner_keys();
            let (sc_c, ek_c, ck_c) = (sc_e.clone(), ek_e.clone(), ck_e.clone());
            let input = TextInput::new(edit)
                .label("Filter table rows")
                .placeholder("Filter rows\u{2026}")
                .leading_icon(&rune_kit::glyphs::SEARCH)
                .width(None)
                .on_edit(move |s: &mut UiState| s.genui_cards.table_filter_mut(&sc_e, &ek_e, &ck_e, idx))
                .on_change(move |s: &mut UiState, _: &mut Tx| s.genui_cards.on_table_filter_change(&sc_c, &ek_c, &ck_c, idx))
                .build(k)
                .key(format!("{}:tbl:{idx}:filter", self.key));
            toolbar = toolbar.child(col().grow(1.0).shrink().min_w(140.0).max_w(260.0).child(input));
        }
        let plain_rows: Vec<Vec<String>> =
            resolved.iter().map(|r| r.iter().map(|c| c.text.clone()).collect()).collect();
        let csv_btn = copy_csv_button(k, format!("{}:tbl:{idx}:csv", self.key), build_csv(columns, &plain_rows));
        toolbar.child(row().gap(8.0).center_y().child(theme::faint(k, count_text)).child(csv_btn))
    }

    fn datatable_pager(&self, idx: usize, win: PageWindow) -> El {
        let k = self.k;
        let (sc, ek, ck) = self.owner_keys();
        let range_label = if win.total == 0 {
            "0 rows".to_owned()
        } else {
            format!("{}\u{2013}{} of {}", win.start + 1, win.end, win.total)
        };
        let (sc_p, ek_p, ck_p) = (sc.clone(), ek.clone(), ck.clone());
        let prev_btn = Button::new("Previous")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .disabled(win.page == 0)
            .on_press(move |s: &mut UiState| s.genui_cards.set_table_page(&sc_p, &ek_p, &ck_p, idx, win.page.saturating_sub(1)))
            .build(k)
            .key(format!("{}:tbl:{idx}:prev", self.key));
        let next_btn = Button::new("Next")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .disabled(win.page + 1 >= win.count)
            .on_press(move |s: &mut UiState| s.genui_cards.set_table_page(&sc, &ek, &ck, idx, win.page + 1))
            .build(k)
            .key(format!("{}:tbl:{idx}:next", self.key));
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(theme::faint(k, range_label))
            .child(row().gap(4.0).center_y().child(prev_btn).child(next_btn))
    }

    fn resolve_rows(&self, columns: &[Column], rows: &[Vec<String>]) -> Vec<Vec<Cell>> {
        let usd_cols: Vec<bool> = columns.iter().map(is_usd_column).collect();
        rows.iter()
            .map(|r| {
                r.iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let (shown, tip) = self.resolve(s);
                        if let Some((text, label, tone)) = status_cell(&shown, i) {
                            return Cell { text, tip, pill: Some((label, tone)) };
                        }
                        let text = if usd_cols.get(i).copied().unwrap_or(false) { format_usd_cell(&shown) } else { shown };
                        Cell { text, tip, pill: None }
                    })
                    .collect()
            })
            .collect()
    }
}

struct PageWindow {
    page: usize,
    count: usize,
    start: usize,
    end: usize,
    total: usize,
}

struct SortHeaderCtx {
    scope: String,
    entry: String,
    card: String,
    table_idx: usize,
    sort_col: Option<(usize, SortOrder)>,
    el_key: String,
}

fn wrap_with_chrome(
    k: &Kit,
    cx: &Cx<'_>,
    grid: El,
    columns: &[Column],
    resolved: &[Vec<Cell>],
    caption: Option<&str>,
    idx: usize,
) -> El {
    let show_csv = resolved.len() >= CSV_MIN_ROWS;
    if caption.is_none() && !show_csv {
        return grid;
    }
    let mut head = row().w_full().justify_between().center_y().gap(8.0);
    if let Some(cap) = caption {
        let (shown, tip) = cx.resolve(cap);
        let mut lbl = selectable(k, text(shown).font(k.ty.caption()).color(k.c.text_muted)).grow(1.0).shrink().min_w(0.0);
        if let Some(tip) = tip {
            lbl = lbl.help(tip);
        }
        head = head.child(lbl);
    } else {
        head = head.child(rune::spacer());
    }
    if show_csv {
        let plain_rows: Vec<Vec<String>> =
            resolved.iter().map(|r| r.iter().map(|c| c.text.clone()).collect()).collect();
        head = head.child(copy_csv_button(k, format!("{}:tbl:{idx}:csv", cx.key), build_csv(columns, &plain_rows)));
    }
    col().w_full().gap(4.0).child(head).child(grid)
}

fn copy_csv_button(k: &Kit, key: String, csv: String) -> El {
    Button::new("Copy CSV")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Copy this table as CSV")
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.copy(csv.clone());
            s.toast("Copied CSV.");
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

fn render_grid(
    k: &Kit,
    columns: &[Column],
    resolved: &[Vec<Cell>],
    opts: &TableOpts,
    sort: Option<&SortHeaderCtx>,
) -> El {
    let font = k.ty.text_small;
    let advance = font.size * 0.6;
    let (px, py) = match opts.density {
        TableDensity::Compact => (10.0, 4.0),
        TableDensity::Regular => (12.0, 7.0),
    };
    let widths: Vec<f32> = (0..columns.len())
        .map(|i| {
            let header = columns[i].label.chars().count() as f32 * advance;
            let longest = resolved
                .iter()
                .filter_map(|r| r.get(i))
                // A pill adds its icon and side padding to the word.
                .map(|c| c.text.chars().count() as f32 * advance + if c.pill.is_some() { 32.0 } else { 0.0 })
                .fold(header, f32::max);
            (longest + 24.0).clamp(64.0, 280.0)
        })
        .collect();
    let plain_rows: Vec<Vec<String>> =
        resolved.iter().map(|r| r.iter().map(|c| c.text.clone()).collect()).collect();
    let highlights =
        opts.highlight.map(|mode| compute_highlights(&plain_rows, columns.len(), mode, opts.total == TableTotal::LastRow));
    let total_row = matches!(opts.total, TableTotal::LastRow).then(|| resolved.len().saturating_sub(1));

    let header_row = render_header_row(k, columns, &widths, px, py, sort);
    let mut body = col().w_full().child(header_row);
    let hl_fill = k.c.success.icon.alpha(if k.dark { 0.16 } else { 0.12 });
    for (ri, r) in resolved.iter().enumerate() {
        let is_total = total_row == Some(ri);
        let rule_color = if is_total { k.c.border_base } else { k.c.border_weak };
        let mut r_el = row().w_full();
        if matches!(opts.style, TableStyle::Striped) && ri % 2 == 1 && !is_total {
            r_el = r_el.fill(k.c.hover);
        }
        r_el = r_el.children(r.iter().enumerate().map(|(ci, c)| {
            let is_hl = highlights.as_ref().and_then(|h| h.get(ri)).and_then(|row_h| row_h.get(ci)).copied().unwrap_or(false);
            let align = rune_align(columns[ci].align);
            let mut inner = match c.pill {
                Some((label, tone)) => status_pill(k, &c.text, label, tone, align),
                None => {
                    let cell_font = if is_total || is_hl { k.ty.text_small_medium } else { font };
                    let ink = if is_hl { k.c.success.icon } else { k.c.text_base };
                    selectable(k, text(c.text.clone()).font(cell_font).color(ink).align(align)).w_full()
                }
            };
            if let Some(tip) = &c.tip {
                inner = inner.help(tip.clone());
            }
            let mut cell = col().px(px).py(py).justify_center().child(inner);
            if is_hl {
                cell = cell.fill(hl_fill);
            }
            if ci + 1 == columns.len() { cell.min_w(widths[ci]).grow(1.0) } else { cell.w(widths[ci]) }
        }));
        body = body.child(rune::hairline(rule_color).w_full()).child(r_el);
    }
    col()
        .radius(k.radius.md)
        .border(1.0, k.c.border_weak)
        .clip_rounded(k.radius.md)
        .role("table")
        .child(col().w_full().scroll_x().scroll_edge_fade(theme::SCROLL_FADE).child(body))
}

/// The prose status pill, in a table cell: the group's tint and ink, its icon, and the word.
fn status_pill(k: &Kit, shown: &str, label: &str, tone: PillTone, align: rune::Align) -> El {
    let (bg, ink) = emphasis::tone_inks(k, tone, false);
    let chip = row()
        .h(20.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(10.0)
        .fill(bg)
        .child(rune::icon(emphasis::pill_icon(label), 12.0).color(ink).a11y_hidden())
        .child(selectable(k, text(shown.to_owned()).font(k.ty.text_xsmall_medium).color(ink).nowrap()));
    let line = row().w_full().child(chip);
    match align {
        rune::Align::Start => line,
        rune::Align::Center => line.justify_center(),
        rune::Align::End => line.justify_end(),
    }
}

fn render_header_row(
    k: &Kit,
    columns: &[Column],
    widths: &[f32],
    px: f32,
    py: f32,
    sort: Option<&SortHeaderCtx>,
) -> El {
    let header_cells = columns.iter().enumerate().map(|(i, c)| {
        let align = rune_align(c.align);
        let title_el = text(c.label.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_muted).align(align);
        let inner = match sort {
            Some(sc) => {
                let mut r = row().w_full().gap(4.0).center_y().child(title_el);
                if let Some((col_idx, dir)) = sc.sort_col
                    && col_idx == i
                {
                    let icon = match dir {
                        SortOrder::Asc => &rune_kit::glyphs::CHEVRON_UP,
                        SortOrder::Desc => &rune_kit::glyphs::CHEVRON_DOWN,
                    };
                    r = r.child(rune::icon(icon, 12.0).color(k.c.text_accent).a11y_hidden());
                }
                let (scope, entry, card, tidx) = (sc.scope.clone(), sc.entry.clone(), sc.card.clone(), sc.table_idx);
                k.interactive(r)
                    .role("button")
                    .label(format!("Sort by {}", c.label))
                    .on_press(move |s: &mut UiState| s.genui_cards.toggle_table_sort(&scope, &entry, &card, tidx, i))
                    .key(format!("{}:tbl:{}:sort:{i}", sc.el_key, sc.table_idx))
            }
            None => selectable(k, title_el).w_full(),
        };
        let cell = col().px(px).py(py).child(inner);
        if i + 1 == columns.len() { cell.min_w(widths[i]).grow(1.0) } else { cell.w(widths[i]) }
    });
    row().w_full().fill(k.c.layer_02).children(header_cells)
}

fn rune_align(a: Align) -> rune::Align {
    match a {
        Align::Start => rune::Align::Start,
        Align::Center => rune::Align::Center,
        Align::End => rune::Align::End,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_status_word_becomes_a_pill() {
        let pill = |s, column| status_cell(s, column).map(|(text, label, _)| (text, label));
        assert_eq!(pill("Passed", 1), Some(("Passed".to_owned(), "Passed")));
        assert_eq!(pill(" [[in progress 40%]] ", 0), Some(("In progress 40%".to_owned(), "In progress")));
        // The first column names the row; prose, lower case and kind-of-work words stay text.
        for (s, column) in [("Passed", 0), ("passed", 1), ("Fixed (lifted thumb)", 1), ("Preview", 1), ("[[Nope]]", 1)] {
            assert_eq!(pill(s, column), None, "{s}");
        }
    }
}
