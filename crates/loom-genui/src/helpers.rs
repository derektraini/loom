//! Pure data, formatting, sorting, highlighting, and CSV helpers shared by `loom-genui` and
//! `loom-app`'s native renderers (unit-testable without Rune).

use std::cmp::Ordering;

use crate::{ChartSeries, Column, TableHighlight};

/// Sort direction for interactive `DataTable` columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

/// Format a numeric chart/axis value cleanly without trailing `.00` noise.
pub fn format_num(v: f32, unit: Option<&str>) -> String {
    let raw = format!("{v:.2}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    let num = if trimmed == "-0" || trimmed.is_empty() { "0" } else { trimmed };
    match unit {
        Some(u) if !u.is_empty() => format!("{num} {u}"),
        _ => num.to_owned(),
    }
}

/// Compute padded `(min, max)` vertical bounds for one or more numeric chart series.
pub fn series_bounds(series: &[ChartSeries]) -> (f32, f32) {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for s in series {
        for &v in &s.values {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    if lo > 0.0 {
        lo = 0.0;
    }
    if (hi - lo).abs() < 1e-6 {
        hi = lo + 1.0;
    }
    (lo, hi)
}

/// Whether a table column displays USD currency amounts (`"USD"` or `"$"`).
pub fn is_usd_column(col: &Column) -> bool {
    let label = col.label.trim();
    label.eq_ignore_ascii_case("usd") || label == "$" || label.to_ascii_lowercase().contains("(usd)")
}

/// Format a numeric USD table cell cleanly to two decimal places (`"30"` → `"30.00"`).
pub fn format_usd_cell(cell: &str) -> String {
    let trimmed = cell.trim();
    let (prefix, num_str) = match trimmed.strip_prefix('$') {
        Some(rest) => ("$", rest),
        None => ("", trimmed),
    };
    if let Ok(n) = num_str.parse::<f64>()
        && n.is_finite()
    {
        return format!("{prefix}{n:.2}");
    }
    cell.to_owned()
}

/// Parse a numeric value from a formatted table cell (stripping `$`, `,`, `%`, and trailing unit).
pub fn parse_cell_num(s: &str) -> Option<f64> {
    let clean: String = s
        .trim()
        .trim_start_matches('$')
        .trim_end_matches('%')
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | ','))
        .filter(|&c| c != ',')
        .collect();
    if clean.is_empty() {
        return None;
    }
    clean.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Numeric-aware cell comparison (numbers sort numerically; non-numbers sort case-insensitively).
pub fn compare_cells(a: &str, b: &str) -> Ordering {
    match (parse_cell_num(a), parse_cell_num(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

/// Filter table row indices by case-insensitive substring query and sort by optional `(col, dir)`.
pub fn filter_and_sort_indices(
    rows: &[Vec<String>],
    query: &str,
    sort_col: Option<(usize, SortOrder)>,
) -> Vec<usize> {
    let mut indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| query.is_empty() || r.iter().any(|c| c.to_lowercase().contains(query)))
        .map(|(i, _)| i)
        .collect();
    if let Some((col_idx, dir)) = sort_col {
        indices.sort_by(|&a, &b| {
            let va = rows.get(a).and_then(|r| r.get(col_idx)).map(String::as_str).unwrap_or("");
            let vb = rows.get(b).and_then(|r| r.get(col_idx)).map(String::as_str).unwrap_or("");
            let ord = compare_cells(va, vb);
            match dir {
                SortOrder::Asc => ord,
                SortOrder::Desc => ord.reverse(),
            }
        });
    }
    indices
}

/// Compute cell highlight mask (`true` = highlight) for `min`/`max` per column or `rowmin`/`rowmax`
/// per row, skipping the final row when `total_last_row` is set.
pub fn compute_highlights(
    rows: &[Vec<String>],
    cols: usize,
    mode: TableHighlight,
    total_last_row: bool,
) -> Vec<Vec<bool>> {
    let data_rows = if total_last_row && rows.len() > 1 { rows.len() - 1 } else { rows.len() };
    let mut out = vec![vec![false; cols]; rows.len()];
    match mode {
        TableHighlight::Min | TableHighlight::Max => {
            let want_max = matches!(mode, TableHighlight::Max);
            for ci in 0..cols {
                let mut best: Option<f64> = None;
                for row_cells in rows.iter().take(data_rows) {
                    if let Some(v) = row_cells.get(ci).and_then(|c| parse_cell_num(c)) {
                        best = Some(match best {
                            Some(b) if want_max => b.max(v),
                            Some(b) => b.min(v),
                            None => v,
                        });
                    }
                }
                if let Some(b) = best {
                    for (ri, row_cells) in rows.iter().enumerate().take(data_rows) {
                        if row_cells.get(ci).and_then(|c| parse_cell_num(c)).is_some_and(|v| (v - b).abs() < 1e-9)
                            && let Some(slot) = out.get_mut(ri).and_then(|r| r.get_mut(ci))
                        {
                            *slot = true;
                        }
                    }
                }
            }
        }
        TableHighlight::RowMin | TableHighlight::RowMax => {
            let want_max = matches!(mode, TableHighlight::RowMax);
            for (ri, row_out) in out.iter_mut().enumerate().take(data_rows) {
                let mut best: Option<f64> = None;
                for ci in 0..cols {
                    if let Some(v) = rows[ri].get(ci).and_then(|c| parse_cell_num(c)) {
                        best = Some(match best {
                            Some(b) if want_max => b.max(v),
                            Some(b) => b.min(v),
                            None => v,
                        });
                    }
                }
                if let Some(b) = best {
                    for (ci, slot) in row_out.iter_mut().enumerate().take(cols) {
                        if rows[ri].get(ci).and_then(|c| parse_cell_num(c)).is_some_and(|v| (v - b).abs() < 1e-9) {
                            *slot = true;
                        }
                    }
                }
            }
        }
    }
    out
}

/// Serialize a table into RFC 4180 CSV for clipboard copy.
pub fn build_csv(columns: &[Column], rows: &[Vec<String>]) -> String {
    fn esc(s: &str) -> String {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_owned()
        }
    }
    let mut out = String::new();
    let header: Vec<String> = columns.iter().map(|c| esc(&c.label)).collect();
    out.push_str(&header.join(","));
    for r in rows {
        out.push('\n');
        let line: Vec<String> = (0..columns.len()).map(|i| esc(r.get(i).map(String::as_str).unwrap_or(""))).collect();
        out.push_str(&line.join(","));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Align;

    #[test]
    fn numeric_parsing_sorting_and_highlights() {
        assert_eq!(parse_cell_num("$1,250.50"), Some(1250.5));
        assert_eq!(parse_cell_num("42%"), Some(42.0));
        assert_eq!(parse_cell_num("alpha"), None);
        assert_eq!(compare_cells("9 ms", "12 ms"), Ordering::Less);
        assert_eq!(format_usd_cell("30"), "30.00");
        assert_eq!(format_usd_cell("$42.5"), "$42.50");
        assert_eq!(format_num(12.50, Some("ms")), "12.5 ms");
        assert_eq!(format_num(-0.0, None), "0");

        let rows = vec![
            vec!["a".into(), "10".into()],
            vec!["b".into(), "30".into()],
            vec!["Total".into(), "40".into()],
        ];
        let mask = compute_highlights(&rows, 2, TableHighlight::Max, true);
        assert_eq!(mask, vec![vec![false, false], vec![false, true], vec![false, false]]);

        let sorted = filter_and_sort_indices(&rows, "", Some((1, SortOrder::Desc)));
        assert_eq!(sorted, vec![2, 1, 0]);
        let filtered = filter_and_sort_indices(&rows, "tot", None);
        assert_eq!(filtered, vec![2]);
    }

    #[test]
    fn csv_escapes_commas_and_quotes() {
        let cols = vec![
            Column { label: "Name".into(), align: Align::Start },
            Column { label: "Note".into(), align: Align::Start },
        ];
        let rows = vec![vec!["a,b".into(), "say \"hi\"".into()]];
        assert_eq!(build_csv(&cols, &rows), "Name,Note\n\"a,b\",\"say \"\"hi\"\"\"");
    }
}
