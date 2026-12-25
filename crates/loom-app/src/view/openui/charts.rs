//! Native GPU data visualizations for `view::openui`: `Metrics`, `Metric`, `BarChart`, `BarList`,
//! `LineChart`, `AreaChart`, `ShareBar`, `DonutChart`, `Ring`, and `Sparkline`.
//!
//! Uses `rune_kit::{BarChart, LineChart}` and `rune::Shape` exclusively — zero SVG rasterization,
//! zero `ProgressCircle`, zero text/emoji glyphs. Colors come from Loom's `Kit` + Value Inks.

use std::f32::consts::{FRAC_PI_2, TAU};

use loom_core::openui::{ChartPoint, ChartSeries, MetricItem, PieSegment, Tone, format_num, series_bounds};
use rune::{Color, El, LineCap, Shape, TextStyle, canvas_with, col, row, text};
use rune_kit::{BarChart, Kit, LineChart};

use super::{Cx, ink, selectable};
use crate::state::UiState;
use crate::{theme, trunc};

/// Six-color chart series palette derived strictly from Loom's `Kit` + Value Inks.
pub(super) fn series_color(k: &Kit, idx: usize) -> Color {
    let v = theme::value_inks(k);
    [k.c.text_accent, v.string, v.number, v.path, v.info, k.c.danger.icon][idx % 6]
}

const METRIC_COMPACT_CHARS: usize = 10;

fn metric_value_font(k: &Kit, compact: bool) -> TextStyle {
    let (size, line_height) = if compact { (15.0, 20.0) } else { (20.0, 24.0) };
    TextStyle { size, weight: 600.0, line_height, ..theme::mono(k.ty.body) }.features("'tnum' 1")
}

fn chart_title(cx: &Cx<'_>, title: Option<&str>) -> Option<El> {
    let t = title?;
    let (shown, tip) = cx.resolve(t);
    let mut el = selectable(cx.k, text(shown).font(cx.k.ty.text_small_medium).color(cx.k.c.text_base));
    if let Some(tip) = tip {
        el = el.help(tip);
    }
    Some(el)
}

impl Cx<'_> {
    pub(super) fn metrics(&self, items: &[MetricItem]) -> El {
        let compact = items
            .iter()
            .any(|item| self.resolve(&item.value).0.chars().count() > METRIC_COMPACT_CHARS);
        let min_w = if !compact {
            136.0
        } else if items.len() == 4 {
            240.0
        } else {
            196.0
        };
        let mut r = row().w_full().min_w(0.0).gap(8.0).flex_wrap();
        for item in items {
            r = r.child(self.metric_tile_sized(item, Some(min_w), compact));
        }
        r
    }

    pub(super) fn metric_tile(&self, m: &MetricItem, in_strip: bool) -> El {
        let compact = self.resolve(&m.value).0.chars().count() > METRIC_COMPACT_CHARS;
        let min_w = in_strip.then_some(if compact { 196.0 } else { 136.0 });
        self.metric_tile_sized(m, min_w, compact)
    }

    fn metric_tile_sized(&self, m: &MetricItem, strip_min_w: Option<f32>, compact: bool) -> El {
        let k = self.k;
        let (lbl_shown, lbl_tip) = self.resolve(&m.label);
        let (val_shown, val_tip) = self.resolve(&m.value);
        let mut lbl = selectable(k, text(lbl_shown).font(k.ty.caption()).color(k.c.text_muted))
            .wrap_anywhere()
            .w_full()
            .min_w(0.0);
        if let Some(tip) = lbl_tip {
            lbl = lbl.help(tip);
        }
        let mut val = selectable(k, text(val_shown).font(metric_value_font(k, compact)).color(k.c.text_base))
            .wrap_anywhere()
            .grow(1.0)
            .shrink()
            .min_w(0.0);
        if let Some(tip) = val_tip {
            val = val.help(tip);
        }
        let mut val_row = row().w_full().min_w(0.0).gap(8.0).center_y().justify_between().child(val);
        if let Some(delta) = &m.delta {
            val_row = val_row.child(theme::pill(k, delta.clone(), ink(k, m.tone)));
        }
        let mut tile = col()
            .px(12.0)
            .py(10.0)
            .gap(4.0)
            .radius(k.radius.md)
            .clip_rounded(k.radius.md)
            .fill(k.c.layer_02)
            .border(1.0, k.c.border_weak)
            .child(lbl)
            .child(val_row);
        if m.sparkline.len() >= 2 {
            tile = tile.child(sparkline_canvas(&m.sparkline, ink(k, m.tone), 22.0, k.dark));
        }
        if let Some(min_w) = strip_min_w {
            tile.min_w(min_w).max_w_full().grow(1.0).shrink()
        } else {
            tile.w_full().min_w(0.0)
        }
    }

    pub(super) fn bar_chart(
        &mut self,
        title: Option<&str>,
        data: &[ChartPoint],
        horizontal: bool,
        height: f32,
        unit: Option<&str>,
    ) -> El {
        let k = self.k;
        let idx = self.next_chart();
        let chart_key = format!("{}:chart:{idx}", self.key);
        let hovered = self.card_state().and_then(|st| st.hovers.get(&idx).copied());
        let (sc, ek, ck) = self.owner_keys();
        let unit_owned = unit.map(str::to_owned);
        let mut chart = BarChart::new(chart_key)
            .height(height)
            .color(series_color(k, 0))
            .hovered(hovered)
            .format(move |v| format_num(v, unit_owned.as_deref()))
            .on_hover(move |s: &mut UiState, band| {
                s.genui_cards.set_hover(&sc, &ek, &ck, idx, band);
            });
        if let Some(t) = title {
            let (shown, _) = self.resolve(t);
            chart = chart.label(shown);
        }
        if horizontal {
            chart = chart.horizontal();
        }
        for pt in data {
            let (lbl, _) = self.resolve(&pt.label);
            chart = chart.bar(lbl, pt.value);
        }
        let mut wrap = col().w_full().gap(6.0);
        if let Some(h) = chart_title(self, title) {
            wrap = wrap.child(h);
        }
        wrap.child(chart.build(k))
    }

    pub(super) fn line_chart(
        &mut self,
        title: Option<&str>,
        labels: &[String],
        series: &[ChartSeries],
        height: f32,
        unit: Option<&str>,
    ) -> El {
        let k = self.k;
        let idx = self.next_chart();
        let chart_key = format!("{}:chart:{idx}", self.key);
        let hovered = self.card_state().and_then(|st| st.hovers.get(&idx).copied());
        let (sc, ek, ck) = self.owner_keys();
        let unit_owned = unit.map(str::to_owned);
        let resolved_labels: Vec<String> = labels.iter().map(|l| self.resolve(l).0).collect();
        let mut chart = LineChart::new(chart_key)
            .labels(resolved_labels)
            .height(height)
            .hovered(hovered)
            .format(move |v| format_num(v, unit_owned.as_deref()))
            .on_hover(move |s: &mut UiState, band| {
                s.genui_cards.set_hover(&sc, &ek, &ck, idx, band);
            });
        if let Some(t) = title {
            let (shown, _) = self.resolve(t);
            chart = chart.label(shown);
        }
        for (i, ser) in series.iter().enumerate() {
            let name = if ser.name.is_empty() { format!("Series {}", i + 1) } else { self.resolve(&ser.name).0 };
            chart = chart.series_colored(name, ser.values.clone(), series_color(k, i));
        }
        let mut wrap = col().w_full().gap(6.0);
        if let Some(h) = chart_title(self, title) {
            wrap = wrap.child(h);
        }
        wrap.child(chart.build(k))
    }

    pub(super) fn area_chart(
        &mut self,
        title: Option<&str>,
        labels: &[String],
        series: &[ChartSeries],
        height: f32,
        unit: Option<&str>,
    ) -> El {
        let k = self.k;
        let idx = self.next_chart();
        let chart_key = format!("{}:area:{idx}", self.key);
        let (lo, hi) = series_bounds(series);
        let colors: Vec<Color> = (0..series.len()).map(|i| series_color(k, i)).collect();
        let grid_color = k.c.border_weak;
        let dark = k.dark;
        let owned_series: Vec<Vec<f32>> = series.iter().map(|s| s.values.clone()).collect();
        let plot = canvas_with(move |size, _| {
            area_shape(size, &owned_series, &colors, lo, hi, grid_color, dark)
        })
        .w_full()
        .h(height)
        .key(chart_key);

        let mut wrap = col().w_full().gap(6.0).role("group");
        if let Some(h) = chart_title(self, title) {
            wrap = wrap.child(h);
        }
        if series.len() > 1 || series.first().is_some_and(|s| !s.name.is_empty()) {
            let mut legend = row().w_full().gap(12.0).flex_wrap().center_y();
            for (i, s) in series.iter().enumerate() {
                if !s.name.is_empty() {
                    let (shown, _) = self.resolve(&s.name);
                    legend = legend.child(
                        row()
                            .max_w_full()
                            .min_w(0.0)
                            .gap(5.0)
                            .center_y()
                            .child(theme::dot(series_color(k, i)))
                            .child(trunc::end(text(shown.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), shown).shrink().min_w(0.0)),
                    );
                }
            }
            wrap = wrap.child(legend);
        }
        let y_axis = col()
            .h(height)
            .justify_between()
            .child(theme::tech(k, format_num(hi, unit)))
            .child(theme::tech(k, format_num(lo, unit)));
        wrap = wrap.child(row().w_full().gap(6.0).child(y_axis).child(plot.grow(1.0).shrink().min_w(0.0)));
        if !labels.is_empty() {
            wrap = wrap.child(x_label_strip(k, self, labels));
        }
        wrap
    }

    pub(super) fn share_bar(&self, title: Option<&str>, segments: &[PieSegment], unit: Option<&str>) -> El {
        let k = self.k;
        let total: f32 = segments.iter().map(|s| s.value.max(0.0)).sum();
        let mut bar = row().w_full().h(10.0).gap(2.0).radius(5.0).clip_rounded(5.0).fill(k.c.layer_03);
        if total > 0.0 {
            for (i, seg) in segments.iter().enumerate() {
                if seg.value > 0.0 {
                    let c = seg.tone.map_or_else(|| series_color(k, i), |t| ink(k, t));
                    bar = bar.child(rune::el().h(10.0).grow(seg.value).fill(c));
                }
            }
        }
        let mut wrap = col().w_full().gap(8.0).role("group");
        if let Some(h) = chart_title(self, title) {
            wrap = wrap.child(h);
        }
        wrap.child(bar).child(segment_legend(k, self, segments, total, unit))
    }

    pub(super) fn donut_chart(
        &self,
        title: Option<&str>,
        segments: &[PieSegment],
        center: Option<&str>,
        unit: Option<&str>,
    ) -> El {
        let k = self.k;
        let total: f32 = segments.iter().map(|s| s.value.max(0.0)).sum();
        let slices: Vec<(f32, Color)> = segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.value > 0.0)
            .map(|(i, s)| (s.value, s.tone.map_or_else(|| series_color(k, i), |t| ink(k, t))))
            .collect();
        let track = k.c.layer_03;
        let ring_el = canvas_with(move |size, _| donut_shape(size, &slices, total, track)).size(96.0, 96.0);
        let center_text = center.map_or_else(|| format_num(total, unit), |c| self.resolve(c).0);
        let donut = row()
            .size(96.0, 96.0)
            .center()
            .child(ring_el.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .child(trunc::end(text(center_text.clone()).font(theme::mono(k.ty.text_small_medium)).color(k.c.text_base), center_text).max_w(60.0));
        let body = row()
            .w_full()
            .gap(16.0)
            .center_y()
            .child(donut)
            .child(col().grow(1.0).shrink().min_w(0.0).child(segment_legend(k, self, segments, total, unit)));
        let mut wrap = col().w_full().gap(8.0).role("group");
        if let Some(h) = chart_title(self, title) {
            wrap = wrap.child(h);
        }
        wrap.child(body)
    }

    pub(super) fn ring(&self, fraction: f32, label: Option<&str>, value_text: Option<&str>, tone: Tone) -> El {
        let k = self.k;
        let c = ink(k, tone);
        let track = k.c.layer_03;
        let pct_text = value_text.map_or_else(|| format!("{}%", (fraction * 100.0).round() as i32), str::to_owned);
        let gauge = canvas_with(move |size, _| ring_shape(size, fraction, c, track)).size(64.0, 64.0);
        let dial = row()
            .size(64.0, 64.0)
            .center()
            .child(gauge.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .child(trunc::end(text(pct_text.clone()).font(theme::mono(k.ty.text_xsmall_medium)).color(k.c.text_base), pct_text).max_w(44.0));
        let mut r = row().w_full().min_w(0.0).gap(12.0).center_y().child(dial);
        if let Some(lbl) = label {
            let (shown, tip) = self.resolve(lbl);
            let mut t = selectable(k, text(shown).font(k.ty.text_small).color(k.c.text_base)).grow(1.0).shrink().min_w(0.0);
            if let Some(tip) = tip {
                t = t.help(tip);
            }
            r = r.child(t);
        }
        r
    }

    pub(super) fn sparkline(&self, values: &[f32], label: Option<&str>, tone: Tone) -> El {
        let k = self.k;
        let mut wrap = col().w_full().gap(4.0);
        if let Some(lbl) = label {
            let (shown, tip) = self.resolve(lbl);
            let mut t = selectable(k, text(shown).font(k.ty.caption()).color(k.c.text_muted));
            if let Some(tip) = tip {
                t = t.help(tip);
            }
            wrap = wrap.child(t);
        }
        wrap.child(sparkline_canvas(values, ink(k, tone), 28.0, k.dark))
    }
}

fn segment_legend(k: &Kit, cx: &Cx<'_>, segments: &[PieSegment], total: f32, unit: Option<&str>) -> El {
    let mut wrap = row().w_full().gap(10.0).flex_wrap().center_y();
    for (i, seg) in segments.iter().enumerate() {
        let c = seg.tone.map_or_else(|| series_color(k, i), |t| ink(k, t));
        let (shown, tip) = cx.resolve(&seg.label);
        let share = if total > 0.0 { format!("{} ({:.0}%)", format_num(seg.value, unit), (seg.value / total) * 100.0) } else { format_num(seg.value, unit) };
        let mut item = row()
            .max_w_full()
            .min_w(0.0)
            .gap(5.0)
            .center_y()
            .child(theme::dot(c))
            .child(trunc::end(text(shown.clone()).font(k.ty.text_xsmall).color(k.c.text_base), shown).shrink().min_w(0.0))
            .child(theme::tech(k, share).nowrap());
        if let Some(tip) = tip {
            item = item.help(tip);
        }
        wrap = wrap.child(item);
    }
    wrap
}

fn x_label_strip(k: &Kit, cx: &Cx<'_>, labels: &[String]) -> El {
    let stride = labels.len().div_ceil(8).max(1);
    let mut r = row().w_full().justify_between().gap(4.0);
    for (i, lbl) in labels.iter().enumerate() {
        if i % stride == 0 || i + 1 == labels.len() {
            let (shown, _) = cx.resolve(lbl);
            r = r.child(text(shown).font(k.ty.small).color(k.c.text_faint));
        }
    }
    r
}

fn area_shape(size: [f32; 2], series: &[Vec<f32>], colors: &[Color], lo: f32, hi: f32, grid: Color, dark: bool) -> Shape {
    let (w, h) = (size[0], size[1]);
    let mut shape = Shape::new();
    if w <= 2.0 || h <= 2.0 {
        return shape;
    }
    let pad_y = 6.0_f32;
    let inner_h = (h - pad_y * 2.0).max(1.0);
    for step in 0..=3 {
        let y = pad_y + inner_h * (step as f32 / 3.0);
        shape = shape.stroke_with([[0.0, y], [w, y]], false, 1.0, LineCap::Butt, grid);
    }
    let span = (hi - lo).max(1e-6);
    let baseline = pad_y + inner_h;
    let fill_alpha = if dark { 0.20 } else { 0.14 };
    for (si, vals) in series.iter().enumerate() {
        if vals.len() < 2 {
            continue;
        }
        let color = colors[si % colors.len()];
        let denom = (vals.len() - 1) as f32;
        let pts: Vec<[f32; 2]> = vals
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .map(|(i, &v)| {
                let x = (i as f32 / denom) * w;
                let frac = ((v - lo) / span).clamp(0.0, 1.0);
                [x, pad_y + (1.0 - frac) * inner_h]
            })
            .collect();
        if pts.len() < 2 {
            continue;
        }
        let mut poly = Vec::with_capacity(pts.len() + 2);
        poly.push([pts[0][0], baseline]);
        poly.extend_from_slice(&pts);
        if let Some(last) = pts.last() {
            poly.push([last[0], baseline]);
        }
        shape = shape.fill(poly, color.alpha(color.a * fill_alpha));
        shape = shape.stroke_with(pts, false, 2.0, LineCap::Round, color);
    }
    shape
}

fn sparkline_canvas(values: &[f32], color: Color, height: f32, dark: bool) -> El {
    let owned = values.to_vec();
    canvas_with(move |size, _| sparkline_shape(size, &owned, color, dark)).w_full().h(height).a11y_hidden()
}

fn sparkline_shape(size: [f32; 2], values: &[f32], color: Color, dark: bool) -> Shape {
    let (w, h) = (size[0], size[1]);
    let mut shape = Shape::new();
    let finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if w <= 2.0 || h <= 2.0 || finite.len() < 2 {
        return shape;
    }
    let lo = finite.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = finite.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let span = (hi - lo).max(1e-6);
    let pad = 3.0_f32;
    let inner_h = (h - pad * 2.0).max(1.0);
    let denom = (finite.len() - 1) as f32;
    let pts: Vec<[f32; 2]> = finite
        .iter()
        .enumerate()
        .map(|(i, &v)| [pad + (i as f32 / denom) * (w - pad * 2.0).max(1.0), pad + (1.0 - (v - lo) / span) * inner_h])
        .collect();
    let mut poly = Vec::with_capacity(pts.len() + 2);
    poly.push([pts[0][0], h - pad]);
    poly.extend_from_slice(&pts);
    if let Some(last) = pts.last() {
        poly.push([last[0], h - pad]);
    }
    shape = shape.fill(poly, color.alpha(color.a * if dark { 0.16 } else { 0.11 }));
    shape = shape.stroke_with(pts.clone(), false, 1.75, LineCap::Round, color);
    if let Some(&[lx, ly]) = pts.last() {
        shape = shape.rounded_rect([lx - 2.25, ly - 2.25, 4.5, 4.5], 2.25, color);
    }
    shape
}

fn arc_sector(cx: f32, cy: f32, r_inner: f32, r_outer: f32, start: f32, sweep: f32) -> Vec<[f32; 2]> {
    let steps = ((sweep.abs() / TAU) * 64.0).ceil().clamp(6.0, 64.0) as usize;
    let mut pts = Vec::with_capacity((steps + 1) * 2);
    for i in 0..=steps {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push([cx + r_outer * a.cos(), cy + r_outer * a.sin()]);
    }
    for i in (0..=steps).rev() {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push([cx + r_inner * a.cos(), cy + r_inner * a.sin()]);
    }
    pts
}

fn donut_shape(size: [f32; 2], slices: &[(f32, Color)], total: f32, track: Color) -> Shape {
    let mut shape = Shape::new();
    let side = size[0].min(size[1]);
    if side <= 4.0 {
        return shape;
    }
    let (cx, cy) = (size[0] * 0.5, size[1] * 0.5);
    let r_outer = side * 0.48;
    let r_inner = r_outer * 0.64;
    if total <= 0.0 || slices.is_empty() {
        return shape.fill(arc_sector(cx, cy, r_inner, r_outer, -FRAC_PI_2, TAU - 0.001), track);
    }
    let gap = if slices.len() > 1 { 0.035 } else { 0.0 };
    let mut angle = -FRAC_PI_2;
    for &(val, color) in slices {
        let raw = (val / total) * TAU;
        let sweep = (raw - gap).max(0.02);
        shape = shape.fill(arc_sector(cx, cy, r_inner, r_outer, angle + gap * 0.5, sweep), color);
        angle += raw;
    }
    shape
}

fn ring_shape(size: [f32; 2], fraction: f32, color: Color, track: Color) -> Shape {
    let mut shape = Shape::new();
    let side = size[0].min(size[1]);
    if side <= 4.0 {
        return shape;
    }
    let (cx, cy) = (size[0] * 0.5, size[1] * 0.5);
    let r_outer = side * 0.48;
    let r_inner = r_outer * 0.72;
    shape = shape.fill(arc_sector(cx, cy, r_inner, r_outer, -FRAC_PI_2, TAU - 0.001), track);
    let f = fraction.clamp(0.0, 1.0);
    if f > 0.005 {
        let sweep = (f * TAU).min(TAU - 0.001);
        shape = shape.fill(arc_sector(cx, cy, r_inner, r_outer, -FRAC_PI_2, sweep), color);
    }
    shape
}
