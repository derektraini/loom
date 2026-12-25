//! Typed component constructors and field validators for the `loom-genui` catalog.

use crate::catalog::{
    BADGE_TONES, CARD_STYLES, NOTICE_TONES, STEP_STATUSES, TABLE_HIGHLIGHTS, TEXT_TONES, VARIANTS,
};
use crate::eval::{Args, Eval, Val, as_text, field, kind, parse_tone};
use crate::form::{FieldRule, InputKind, slug_bind, validate_pattern};
use crate::{
    Align, CardStyle, ChartPoint, ChartSeries, ChoiceOption, Column, FieldOption, MAX_CHART_POINTS, MAX_CONFIRM,
    MAX_LIST_ITEMS, MAX_MESSAGE, MAX_TABLE_CELLS, MetricItem, Node, ParseError, PieSegment,
    StepItem, StepStatus, SuggestionItem, TabPane, TableDensity, TableHighlight, TableOpts,
    TableStyle, TableTotal, Tone, Variant, err, number,
};

pub(crate) fn build(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    match a.spec.name {
        "Card" => build_card(a),
        "Stack" => Ok(Node::Stack { children: a.children("children")?, gap: a.gap()? }),
        "Row" => Ok(Node::Row { children: a.children("children")?, gap: a.gap()?, wrap: a.bool_opt("wrap")?.unwrap_or(false) }),
        "Heading" => Ok(Node::Heading { text: a.text("text")?, level: a.num_opt("level")?.unwrap_or(2.0).round().clamp(1.0, 3.0) as u8 }),
        "Text" => Ok(Node::Text { text: a.text("text")?, tone: a.tone(TEXT_TONES, Tone::Base)? }),
        "Badge" => Ok(Node::Badge { label: a.text("label")?, tone: a.tone(BADGE_TONES, Tone::Neutral)? }),
        "Notice" => Ok(Node::Notice { title: a.text_opt("title")?, text: a.text("text")?, tone: a.tone(NOTICE_TONES, Tone::Accent)? }),
        "KeyValue" => Ok(Node::KeyValue { items: key_values(a.take("items"), line)? }),
        "Metrics" => Ok(Node::Metrics { items: metrics_list(a.take("items"), line)? }),
        "Metric" => build_metric(a),
        "Table" => build_table(ev, a),
        "DataTable" => build_data_table(ev, a),
        "Checklist" => Ok(Node::Checklist { items: checklist(a.take("items"), line)?, bind: bind_opt(a)? }),
        "Progress" => build_progress(a),
        "Button" => build_button(a),
        "BarChart" => build_bar_chart(a),
        "BarList" => Ok(Node::BarList { title: a.text_opt("title")?, items: chart_points(a.take("items"), "BarList", line)?, unit: a.text_opt("unit")? }),
        "LineChart" => build_line_or_area(a, false),
        "AreaChart" => build_line_or_area(a, true),
        "ShareBar" => Ok(Node::ShareBar { title: a.text_opt("title")?, segments: pie_segments(a.take("segments"), "ShareBar", line)?, unit: a.text_opt("unit")? }),
        "DonutChart" => Ok(Node::DonutChart { title: a.text_opt("title")?, segments: pie_segments(a.take("segments"), "DonutChart", line)?, center: a.text_opt("center")?, unit: a.text_opt("unit")? }),
        "Ring" => build_ring(a),
        "Sparkline" => Ok(Node::Sparkline { values: f32_vec(a.take("values"), "Sparkline", line)?, label: a.text_opt("label")?, tone: a.tone(BADGE_TONES, Tone::Accent)? }),
        "Tabs" => Ok(Node::Tabs { items: tabs(a.take("items"), line)? }),
        "Disclosure" => Ok(Node::Disclosure { title: a.text("title")?, content: Box::new(a.node("content")?), open: a.bool_opt("open")?.unwrap_or(false) }),
        "Steps" => Ok(Node::Steps { items: steps(a.take("items"), line)? }),
        "Choice" => Ok(Node::Choice { prompt: a.text_opt("prompt")?, options: choice_options(a.take("options"), line)? }),
        "Suggestions" => Ok(Node::Suggestions { items: suggestions(a.take("items"), line)? }),
        "Form" => build_form(a),
        "Submit" => build_submit(a),
        "Input" => build_input(ev, a),
        "TextArea" => build_textarea(ev, a),
        "Select" => build_select_or_radio(ev, a, false),
        "Radio" => build_select_or_radio(ev, a, true),
        "Segmented" => build_segmented(ev, a),
        "Toggle" => build_toggle_or_checkbox(ev, a, false),
        "Checkbox" => build_toggle_or_checkbox(ev, a, true),
        "Stepper" => build_stepper_or_slider(ev, a, false),
        "Slider" => build_stepper_or_slider(ev, a, true),
        other => err(line, format!("unknown component `{other}`")),
    }
}

fn build_card(a: &mut Args) -> Result<Node, ParseError> {
    let style = match a.choice("style", CARD_STYLES)? {
        Some("flat") => CardStyle::Flat,
        _ => CardStyle::Card,
    };
    Ok(Node::Card {
        children: a.children("children")?,
        title: a.text_opt("title")?,
        subtitle: a.text_opt("subtitle")?,
        badge: a.text_opt("badge")?,
        style,
        expandable: a.bool_opt("expandable")?.unwrap_or(false),
        badge_tone: parse_tone(a.choice("badge_tone", BADGE_TONES)?, Tone::Neutral),
    })
}

fn build_metric(a: &mut Args) -> Result<Node, ParseError> {
    let sparkline = match a.take("sparkline") {
        None | Some(Val::Null) => Vec::new(),
        other => f32_vec(other, "Metric.sparkline", a.line)?,
    };
    Ok(Node::Metric(MetricItem {
        label: a.text("label")?,
        value: a.text("value")?,
        delta: a.text_opt("delta")?,
        tone: a.tone(BADGE_TONES, Tone::Neutral)?,
        sparkline,
    }))
}

fn build_table(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let columns = columns(a.take("columns"), line)?;
    let rows = rows(a.take("rows"), &columns, line)?;
    count_cells(ev, columns.len(), rows.len(), line)?;
    let highlight = match a.choice("highlight", TABLE_HIGHLIGHTS)? {
        None => None,
        Some("min") => Some(TableHighlight::Min),
        Some("max") => Some(TableHighlight::Max),
        Some("rowmin") => Some(TableHighlight::RowMin),
        Some(_) => Some(TableHighlight::RowMax),
    };
    let opts = TableOpts {
        style: if a.bool_opt("striped")?.unwrap_or(false) { TableStyle::Striped } else { TableStyle::Plain },
        density: if a.bool_opt("compact")?.unwrap_or(false) { TableDensity::Compact } else { TableDensity::Regular },
        total: if a.bool_opt("total")?.unwrap_or(false) { TableTotal::LastRow } else { TableTotal::None },
        highlight,
        caption: a.text_opt("caption")?,
    };
    Ok(Node::Table { columns, rows, opts })
}

fn build_data_table(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let columns = columns(a.take("columns"), line)?;
    let rows = rows(a.take("rows"), &columns, line)?;
    count_cells(ev, columns.len(), rows.len(), line)?;
    let searchable = a.bool_opt("searchable")?.unwrap_or(true);
    let page_size = a.num_opt("page_size")?.unwrap_or(10.0).round().clamp(2.0, 50.0) as usize;
    let opts = TableOpts {
        style: if a.bool_opt("striped")?.unwrap_or(true) { TableStyle::Striped } else { TableStyle::Plain },
        density: TableDensity::Regular,
        total: TableTotal::None,
        highlight: None,
        caption: a.text_opt("caption")?,
    };
    Ok(Node::DataTable { columns, rows, searchable, page_size, opts })
}

fn count_cells(ev: &mut Eval<'_>, cols: usize, row_count: usize, line: usize) -> Result<(), ParseError> {
    let cells = cols.saturating_mul(row_count.max(1));
    ev.cells = ev.cells.saturating_add(cells);
    if cells > MAX_TABLE_CELLS || ev.cells > MAX_TABLE_CELLS {
        return err(line, format!("more than {MAX_TABLE_CELLS} table cells"));
    }
    Ok(())
}

fn build_progress(a: &mut Args) -> Result<Node, ParseError> {
    let value = a.num("value")?;
    let max = a.num_opt("max")?.unwrap_or(if value > 1.0 { 100.0 } else { 1.0 });
    if max <= 0.0 {
        return err(a.line, "Progress needs a max above 0");
    }
    Ok(Node::Progress { fraction: (value / max).clamp(0.0, 1.0) as f32, label: a.text_opt("label")? })
}

fn build_ring(a: &mut Args) -> Result<Node, ParseError> {
    let value = a.num("value")?;
    let max = a.num_opt("max")?.unwrap_or(if value > 1.0 { 100.0 } else { 1.0 });
    if max <= 0.0 {
        return err(a.line, "Ring needs a max above 0");
    }
    let fraction = (value / max).clamp(0.0, 1.0) as f32;
    let pct = format!("{}%", (fraction * 100.0).round() as i32);
    Ok(Node::Ring { fraction, label: a.text_opt("label")?, value_text: Some(pct), tone: a.tone(BADGE_TONES, Tone::Accent)? })
}

fn build_button(a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let label = a.text("label")?;
    if label.trim().is_empty() {
        return err(line, "a Button needs a label");
    }
    let action = match a.take("action") {
        Some(Val::Action(act)) => act,
        other => {
            return err(line, format!("a Button's action must be @ToAssistant(...), @OpenUrl(...) or @Copy(...), not {}", kind(&other)));
        }
    };
    let variant = parse_variant(a.choice("variant", VARIANTS)?);
    let confirm = validate_confirm(a.text_opt("confirm")?, "Button", line)?;
    Ok(Node::Button { label, action, variant, confirm })
}

fn build_bar_chart(a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let data = chart_points(a.take("data"), "BarChart", line)?;
    let horizontal = a.bool_opt("horizontal")?.unwrap_or(false);
    let height = a.num_opt("height")?.unwrap_or(160.0).clamp(80.0, 320.0) as f32;
    Ok(Node::BarChart { title: a.text_opt("title")?, data, horizontal, height, unit: a.text_opt("unit")? })
}

fn build_line_or_area(a: &mut Args, area: bool) -> Result<Node, ParseError> {
    let line = a.line;
    let name = if area { "AreaChart" } else { "LineChart" };
    let labels = string_list(a.take("labels"), name, line)?;
    if labels.len() > MAX_CHART_POINTS {
        return err(line, format!("{name} has more than {MAX_CHART_POINTS} points"));
    }
    let series = chart_series(a.take("series"), name, line)?;
    let height = a.num_opt("height")?.unwrap_or(160.0).clamp(80.0, 320.0) as f32;
    let title = a.text_opt("title")?;
    let unit = a.text_opt("unit")?;
    Ok(if area {
        Node::AreaChart { title, labels, series, height, unit }
    } else {
        Node::LineChart { title, labels, series, height, unit }
    })
}

fn parse_variant(v: Option<&str>) -> Variant {
    match v {
        None | Some("neutral") => Variant::Neutral,
        Some("contrast") => Variant::Contrast,
        Some("outline") => Variant::Outline,
        Some("ghost") => Variant::Ghost,
        Some(_) => Variant::Danger,
    }
}

fn validate_confirm(raw: Option<String>, owner: &str, line: usize) -> Result<Option<String>, ParseError> {
    match raw.map(|c| c.trim().to_owned()) {
        None => Ok(None),
        Some(c) if c.is_empty() => err(line, format!("a {owner}'s confirm must say what the action does, not be empty")),
        Some(c) if c.chars().count() > MAX_CONFIRM => err(line, format!("a {owner}'s confirm is over {MAX_CONFIRM} characters")),
        Some(c) => Ok(Some(c)),
    }
}

fn key_values(v: Option<Val>, line: usize) -> Result<Vec<(String, String)>, ParseError> {
    match v {
        Some(Val::Obj(fields)) => fields.iter().map(|(k, v)| Ok((k.clone(), as_text(v, line)?))).collect(),
        Some(Val::List(items)) => items
            .iter()
            .map(|it| match it {
                Val::List(pair) if pair.len() == 2 => Ok((as_text(&pair[0], line)?, as_text(&pair[1], line)?)),
                Val::Obj(f) => match (field(f, &["key", "label"]), field(f, &["value"])) {
                    (Some(k), Some(v)) => Ok((as_text(k, line)?, as_text(v, line)?)),
                    _ => err(line, "a KeyValue item is {key, value} (or {label, value})"),
                },
                Val::Null | Val::Bool(_) | Val::Num(_) | Val::Str(_) | Val::List(_) | Val::Node(_) | Val::Action(_) | Val::Missing => {
                    err(line, format!("a KeyValue item is a [key, value] pair or {{key, value}}, not {}", it.kind()))
                }
            })
            .collect(),
        other => err(line, format!("KeyValue's items must be a list or an object, not {}", kind(&other))),
    }
}

fn columns(v: Option<Val>, line: usize) -> Result<Vec<Column>, ParseError> {
    let Some(Val::List(cols)) = v else {
        return err(line, format!("columns must be a list, not {}", kind(&v)));
    };
    if cols.is_empty() {
        return err(line, "a table needs at least one column");
    }
    cols.iter()
        .map(|c| {
            if let Val::Obj(f) = c {
                let label = field(f, &["label", "title", "name"]).map(|v| as_text(v, line)).transpose()?.unwrap_or_default();
                let align = match field(f, &["align"]) {
                    None | Some(Val::Null) => Align::Start,
                    Some(Val::Str(s)) => match s.to_ascii_lowercase().as_str() {
                        "start" | "left" => Align::Start,
                        "center" => Align::Center,
                        "end" | "right" => Align::End,
                        _ => return err(line, format!("a column's align is start, center or end, not \"{s}\"")),
                    },
                    Some(other) => return err(line, format!("a column's align is text, not {}", other.kind())),
                };
                Ok(Column { label, align })
            } else {
                Ok(Column { label: as_text(c, line)?, align: Align::Start })
            }
        })
        .collect()
}

fn rows(v: Option<Val>, cols: &[Column], line: usize) -> Result<Vec<Vec<String>>, ParseError> {
    let Some(Val::List(rows)) = v else {
        return err(line, format!("rows must be a list, not {}", kind(&v)));
    };
    if rows.len().saturating_mul(cols.len()) > MAX_TABLE_CELLS {
        return err(line, format!("more than {MAX_TABLE_CELLS} table cells"));
    }
    rows.iter()
        .map(|r| match r {
            Val::List(cells) => {
                if cells.len() > cols.len() {
                    return err(line, format!("a row has {} cells for {} columns", cells.len(), cols.len()));
                }
                let mut out: Vec<String> = cells.iter().map(|c| as_text(c, line)).collect::<Result<_, _>>()?;
                out.resize(cols.len(), String::new());
                Ok(out)
            }
            Val::Obj(f) => cols
                .iter()
                .map(|c| field(f, &[c.label.as_str()]).map_or(Ok(String::new()), |v| as_text(v, line)))
                .collect(),
            Val::Null | Val::Bool(_) | Val::Num(_) | Val::Str(_) | Val::Node(_) | Val::Action(_) | Val::Missing => {
                err(line, format!("a table row is a list of cells or an object, not {}", r.kind()))
            }
        })
        .collect()
}

fn checklist(v: Option<Val>, line: usize) -> Result<Vec<(String, bool)>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Checklist's items must be a list, not {}", kind(&v)));
    };
    items
        .iter()
        .map(|it| match it {
            Val::Str(s) => Ok((s.clone(), false)),
            Val::List(pair) if pair.len() == 2 => {
                if let Val::Bool(b) = &pair[1] {
                    Ok((as_text(&pair[0], line)?, *b))
                } else {
                    err(line, format!("a Checklist pair is [label, true|false], found {}", pair[1].kind()))
                }
            }
            Val::Obj(f) => {
                let label = field(f, &["label", "text"]).map(|v| as_text(v, line)).transpose()?;
                let checked = match field(f, &["checked", "done"]) {
                    None | Some(Val::Null) => false,
                    Some(Val::Bool(b)) => *b,
                    Some(other) => return err(line, format!("a Checklist item's checked is true or false, not {}", other.kind())),
                };
                label.map(|l| (l, checked)).ok_or_else(|| ParseError { line, message: "a Checklist item needs a label".into() })
            }
            Val::Null | Val::Bool(_) | Val::Num(_) | Val::List(_) | Val::Node(_) | Val::Action(_) | Val::Missing => {
                err(line, format!("a Checklist item is {{label, checked}}, [label, checked] or a string, not {}", it.kind()))
            }
        })
        .collect()
}

fn metrics_list(v: Option<Val>, line: usize) -> Result<Vec<MetricItem>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Metrics' items must be a list, not {}", kind(&v)));
    };
    items
        .into_iter()
        .map(|it| {
            if let Val::Node(boxed) = it {
                if let Node::Metric(m) = *boxed {
                    Ok(m)
                } else {
                    err(line, "a Metrics item must be {label, value} or Metric(...), not node")
                }
            } else if let Val::Obj(f) = it {
                let label = field(&f, &["label", "title", "name"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Metrics item needs `label`".into(),
                })?;
                let value = field(&f, &["value"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Metrics item needs `value`".into(),
                })?;
                let delta = field(&f, &["delta", "change"]).map(|v| as_text(v, line)).transpose()?;
                let tone = parse_tone(field(&f, &["tone"]).and_then(|v| if let Val::Str(s) = v { Some(s.as_str()) } else { None }), Tone::Neutral);
                let sparkline = match field(&f, &["sparkline"]).cloned() {
                    None | Some(Val::Null) => Vec::new(),
                    Some(sv) => f32_vec(Some(sv), "Metrics.sparkline", line)?,
                };
                Ok(MetricItem { label, value, delta, tone, sparkline })
            } else {
                err(line, format!("a Metrics item must be {{label, value}} or Metric(...), not {}", it.kind()))
            }
        })
        .collect()
}

fn chart_points(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<ChartPoint>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} data must be a list, not {}", kind(&v)));
    };
    if items.is_empty() {
        return err(line, format!("{owner} needs at least one point"));
    }
    if items.len() > MAX_CHART_POINTS {
        return err(line, format!("{owner} has more than {MAX_CHART_POINTS} points"));
    }
    items
        .iter()
        .map(|it| {
            if let Val::List(pair) = it {
                if pair.len() != 2 {
                    return err(line, format!("{owner} point must be [label, value] or {{label, value}}, not {}", it.kind()));
                }
                if let Val::Num(n) = &pair[1] {
                    Ok(ChartPoint { label: as_text(&pair[0], line)?, value: *n as f32 })
                } else {
                    err(line, format!("{owner} pair value must be a number, not {}", pair[1].kind()))
                }
            } else if let Val::Obj(f) = it {
                let label = field(f, &["label", "name", "x"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: format!("{owner} point needs `label`"),
                })?;
                let Some(Val::Num(n)) = field(f, &["value", "y"]) else {
                    return err(line, format!("{owner} point needs numeric `value`"));
                };
                Ok(ChartPoint { label, value: *n as f32 })
            } else {
                err(line, format!("{owner} point must be [label, value] or {{label, value}}, not {}", it.kind()))
            }
        })
        .collect()
}

fn chart_series(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<ChartSeries>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} series must be a list, not {}", kind(&v)));
    };
    if items.is_empty() {
        return err(line, format!("{owner} needs at least one series"));
    }
    if items.iter().all(|x| matches!(x, Val::Num(_) | Val::Null)) {
        return Ok(vec![ChartSeries { name: String::new(), values: f32_vec(Some(Val::List(items)), owner, line)? }]);
    }
    if items.len() > 8 {
        return err(line, format!("{owner} supports at most 8 series"));
    }
    items
        .into_iter()
        .enumerate()
        .map(|(idx, it)| {
            if let Val::Obj(f) = it {
                let name = field(&f, &["name", "label"]).map(|v| as_text(v, line)).transpose()?.unwrap_or_else(|| format!("Series {}", idx + 1));
                let values = f32_vec(field(&f, &["values", "data"]).cloned(), owner, line)?;
                Ok(ChartSeries { name, values })
            } else if let Val::List(_) = it {
                Ok(ChartSeries { name: format!("Series {}", idx + 1), values: f32_vec(Some(it), owner, line)? })
            } else {
                err(line, format!("{owner} series entry must be {{name, values}} or [numbers], not {}", it.kind()))
            }
        })
        .collect()
}

fn pie_segments(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<PieSegment>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} segments must be a list, not {}", kind(&v)));
    };
    if items.is_empty() {
        return err(line, format!("{owner} needs at least one segment"));
    }
    if items.len() > 24 {
        return err(line, format!("{owner} supports at most 24 segments"));
    }
    items
        .iter()
        .map(|it| {
            if let Val::List(pair) = it {
                if pair.len() != 2 {
                    return err(line, format!("{owner} segment must be [label, value] or {{label, value}}, not {}", it.kind()));
                }
                if let Val::Num(n) = &pair[1] {
                    if *n >= 0.0 {
                        Ok(PieSegment { label: as_text(&pair[0], line)?, value: *n as f32, tone: None })
                    } else {
                        err(line, format!("{owner} segment values cannot be negative"))
                    }
                } else {
                    err(line, format!("{owner} segment value must be a number, not {}", pair[1].kind()))
                }
            } else if let Val::Obj(f) = it {
                let label = field(f, &["label", "name"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: format!("{owner} segment needs `label`"),
                })?;
                let Some(Val::Num(n)) = field(f, &["value"]) else {
                    return err(line, format!("{owner} segment needs numeric `value`"));
                };
                if *n < 0.0 {
                    return err(line, format!("{owner} segment values cannot be negative"));
                }
                let tone = field(f, &["tone"])
                    .and_then(|v| if let Val::Str(s) = v { Some(parse_tone(Some(s.as_str()), Tone::Accent)) } else { None });
                Ok(PieSegment { label, value: *n as f32, tone })
            } else {
                err(line, format!("{owner} segment must be [label, value] or {{label, value}}, not {}", it.kind()))
            }
        })
        .collect()
}

fn f32_vec(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<f32>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} needs a list of numbers, not {}", kind(&v)));
    };
    if items.len() > MAX_CHART_POINTS {
        return err(line, format!("{owner} has more than {MAX_CHART_POINTS} points"));
    }
    items
        .iter()
        .map(|it| {
            if let Val::Num(n) = it {
                Ok(*n as f32)
            } else if let Val::Null = it {
                Ok(f32::NAN)
            } else {
                err(line, format!("{owner} expects numbers, found {}", it.kind()))
            }
        })
        .collect()
}

fn field_options(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<FieldOption>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} options must be a list, not {}", kind(&v)));
    };
    items
        .iter()
        .map(|it| {
            let Val::Obj(f) = it else {
                let label = as_text(it, line)?;
                return Ok(FieldOption { value: label.clone(), label, description: None });
            };
            let text = |keys: &[&str]| field(f, keys).map(|v| as_text(v, line)).transpose();
            let (label, value) = (text(&["label", "title", "name"])?, text(&["value", "id"])?);
            let Some(label) = label.or_else(|| value.clone()).filter(|l| !l.trim().is_empty()) else {
                return err(line, format!("a {owner} option needs `label`"));
            };
            Ok(FieldOption { value: value.unwrap_or_else(|| label.clone()), label, description: text(&["description", "detail"])? })
        })
        .collect()
}

/// The starting value of a picker, which may also name an option by its label.
fn picked_value(value: String, options: &[FieldOption]) -> String {
    if options.iter().any(|o| o.value == value) {
        return value;
    }
    options.iter().find(|o| o.label == value).map_or(value, |o| o.value.clone())
}

fn string_list(v: Option<Val>, owner: &str, line: usize) -> Result<Vec<String>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("{owner} labels must be a list, not {}", kind(&v)));
    };
    items.iter().map(|it| as_text(it, line)).collect()
}

fn tabs(v: Option<Val>, line: usize) -> Result<Vec<TabPane>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Tabs items must be a list, not {}", kind(&v)));
    };
    if items.is_empty() {
        return err(line, "Tabs needs at least one tab");
    }
    items
        .into_iter()
        .map(|it| {
            if let Val::List(mut pair) = it {
                if pair.len() != 2 {
                    return err(line, format!("a Tabs item must be {{label, content}} or [label, content], not {}", Val::List(pair).kind()));
                }
                let content = pair.pop();
                let label = pair.pop();
                match (label, content) {
                    (Some(l), Some(Val::Node(n))) => Ok(TabPane { label: as_text(&l, line)?, content: *n }),
                    (_, other) => err(line, format!("Tabs pair content must be a component, not {}", kind(&other))),
                }
            } else if let Val::Obj(mut f) = it {
                let label = field(&f, &["label", "title"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Tabs item needs `label`".into(),
                })?;
                let pos = f.iter().position(|(k, _)| k.eq_ignore_ascii_case("content") || k.eq_ignore_ascii_case("body"));
                match pos.map(|i| f.swap_remove(i).1) {
                    Some(Val::Node(content)) => Ok(TabPane { label, content: *content }),
                    other => err(line, format!("a Tabs item's `content` must be a component, not {}", kind(&other))),
                }
            } else {
                err(line, format!("a Tabs item must be {{label, content}} or [label, content], not {}", it.kind()))
            }
        })
        .collect()
}

fn steps(v: Option<Val>, line: usize) -> Result<Vec<StepItem>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Steps items must be a list, not {}", kind(&v)));
    };
    items
        .iter()
        .map(|it| {
            if let Val::Str(s) = it {
                Ok(StepItem { title: s.clone(), detail: None, status: StepStatus::Pending })
            } else if let Val::Obj(f) = it {
                let title = field(f, &["title", "label"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Steps item needs `title`".into(),
                })?;
                let detail = field(f, &["detail", "description", "meta"]).map(|v| as_text(v, line)).transpose()?;
                let status = match field(f, &["status", "state"]) {
                    None | Some(Val::Null) => StepStatus::Pending,
                    Some(Val::Str(s)) => match s.trim().to_ascii_lowercase().as_str() {
                        "done" | "complete" | "completed" => StepStatus::Done,
                        "active" | "current" | "running" => StepStatus::Active,
                        "pending" | "todo" => StepStatus::Pending,
                        "warning" | "warn" => StepStatus::Warning,
                        "error" | "failed" | "danger" => StepStatus::Error,
                        _ => return err(line, format!("Steps status is one of {}, not \"{s}\"", STEP_STATUSES.join(", "))),
                    },
                    Some(other) => return err(line, format!("Steps status must be text, not {}", other.kind())),
                };
                Ok(StepItem { title, detail, status })
            } else {
                err(line, format!("a Steps item must be {{title, detail?, status?}} or string, not {}", it.kind()))
            }
        })
        .collect()
}

fn choice_options(v: Option<Val>, line: usize) -> Result<Vec<ChoiceOption>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Choice options must be a list, not {}", kind(&v)));
    };
    if items.is_empty() {
        return err(line, "Choice needs at least one option");
    }
    items
        .iter()
        .map(|it| {
            if let Val::Str(s) = it {
                if !s.trim().is_empty() {
                    return Ok(ChoiceOption {
                        label: s.clone(),
                        description: None,
                        message: s.trim().to_owned(),
                        badge: None,
                        variant: Variant::Neutral,
                        confirm: None,
                    });
                }
            } else if let Val::Obj(f) = it {
                let label = field(f, &["label", "title"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Choice option needs `label`".into(),
                })?;
                if label.trim().is_empty() {
                    return err(line, "a Choice option label cannot be empty");
                }
                let description = field(f, &["description", "detail"]).map(|v| as_text(v, line)).transpose()?;
                let message = field(f, &["message", "reply", "value"])
                    .map(|v| as_text(v, line))
                    .transpose()?
                    .unwrap_or_else(|| label.clone());
                let message = message.trim().to_owned();
                if message.is_empty() || message.chars().count() > MAX_MESSAGE {
                    return err(line, format!("a Choice option message must be 1..={MAX_MESSAGE} characters"));
                }
                let badge = field(f, &["badge"]).map(|v| as_text(v, line)).transpose()?;
                let variant = match field(f, &["variant"]) {
                    None | Some(Val::Null) => Variant::Neutral,
                    Some(Val::Str(s)) => match VARIANTS.iter().find(|a| a.eq_ignore_ascii_case(s.trim())) {
                        Some(v) => parse_variant(Some(*v)),
                        None => return err(line, format!("Choice variant is one of {}, not \"{s}\"", VARIANTS.join(", "))),
                    },
                    Some(other) => return err(line, format!("Choice variant must be text, not {}", other.kind())),
                };
                let confirm = validate_confirm(
                    field(f, &["confirm"]).map(|v| as_text(v, line)).transpose()?,
                    "Choice option",
                    line,
                )?;
                return Ok(ChoiceOption { label, description, message, badge, variant, confirm });
            } else if let Val::Num(n) = it {
                let s = number(*n);
                return Ok(ChoiceOption { label: s.clone(), description: None, message: s, badge: None, variant: Variant::Neutral, confirm: None });
            }
            err(line, format!("a Choice option must be {{label, ...}} or a string, not {}", it.kind()))
        })
        .collect()
}

fn suggestions(v: Option<Val>, line: usize) -> Result<Vec<SuggestionItem>, ParseError> {
    let Some(Val::List(items)) = v else {
        return err(line, format!("Suggestions items must be a list, not {}", kind(&v)));
    };
    items
        .iter()
        .map(|it| {
            if let Val::Str(s) = it {
                if !s.trim().is_empty() {
                    return Ok(SuggestionItem { label: s.clone(), message: s.trim().to_owned() });
                }
            } else if let Val::Obj(f) = it {
                let label = field(f, &["label", "title"]).map(|v| as_text(v, line)).transpose()?.ok_or_else(|| ParseError {
                    line,
                    message: "a Suggestions item needs `label`".into(),
                })?;
                let message = field(f, &["message", "reply", "text"])
                    .map(|v| as_text(v, line))
                    .transpose()?
                    .unwrap_or_else(|| label.clone());
                let message = message.trim().to_owned();
                if label.trim().is_empty() || message.is_empty() || message.chars().count() > MAX_MESSAGE {
                    return err(line, "a Suggestions item needs non-empty label and message");
                }
                return Ok(SuggestionItem { label, message });
            }
            err(line, format!("a Suggestions item must be a string or {{label, message}}, not {}", it.kind()))
        })
        .collect()
}

fn bind_opt(a: &mut Args) -> Result<Option<String>, ParseError> {
    Ok(a.text_opt("bind")?
        .map(|s| s.trim().trim_start_matches('$').to_owned())
        .filter(|s| !s.is_empty()))
}

fn resolve_bind(ev: &mut Eval<'_>, a: &mut Args, label: &str) -> Result<String, ParseError> {
    Ok(bind_opt(a)?.unwrap_or_else(|| slug_bind(label, ev.next_auto_bind())))
}

fn validate_message(raw: Option<String>, owner: &str, line: usize) -> Result<Option<String>, ParseError> {
    match raw.map(|m| m.trim().to_owned()) {
        None => Ok(None),
        Some(m) if m.is_empty() => err(line, format!("a {owner}'s message cannot be empty")),
        Some(m) if m.chars().count() > MAX_MESSAGE => err(line, format!("a {owner}'s message is over {MAX_MESSAGE} characters")),
        Some(m) => Ok(Some(m)),
    }
}

fn field_rule(a: &mut Args) -> Result<FieldRule, ParseError> {
    let pattern = a.text_opt("pattern")?;
    if let Some(ref pat) = pattern
        && let Err(msg) = validate_pattern(pat)
    {
        return err(a.line, msg);
    }
    Ok(FieldRule {
        required: a.bool_opt("required")?.unwrap_or(false),
        min_len: a.num_opt("min_len")?.map(|n| n.max(0.0).round() as usize),
        max_len: a.num_opt("max_len")?.map(|n| n.max(0.0).round() as usize),
        min: a.num_opt("min")?,
        max: a.num_opt("max")?,
        pattern,
    })
}

fn build_form(a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let children = a.children("children")?;
    let title = a.text_opt("title")?;
    let submit_label = a.text_opt("submit_label")?;
    let message = validate_message(a.text_opt("message")?, "Form", line)?;
    let confirm = validate_confirm(a.text_opt("confirm")?, "Form", line)?;
    Ok(Node::Form { children, title, submit_label, message, confirm })
}

fn build_submit(a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let label = a.text("label")?;
    if label.trim().is_empty() {
        return err(line, "a Submit button needs a label");
    }
    let message = validate_message(a.text_opt("message")?, "Submit", line)?;
    let variant = parse_variant(a.choice("variant", VARIANTS)?);
    let confirm = validate_confirm(a.text_opt("confirm")?, "Submit", line)?;
    Ok(Node::Submit { label, message, variant, confirm })
}

fn build_input(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let label = a.text("label")?;
    let bind = resolve_bind(ev, a, &label)?;
    let kind = match a.text_opt("type")?.as_deref().map(str::trim) {
        None | Some("text") => InputKind::Text,
        Some("number") => InputKind::Number,
        Some("email") => InputKind::Email,
        Some("url") => InputKind::Url,
        Some("password") => return err(line, "password inputs are not supported in generative UI"),
        Some(other) => return err(line, format!("Input type must be text, number, email or url, not \"{other}\"")),
    };
    let value = a.text_opt("value")?.or_else(|| ev.var_default_text(&bind)).unwrap_or_default();
    let placeholder = a.text_opt("placeholder")?;
    let rule = field_rule(a)?;
    Ok(Node::Input { label, bind, value, placeholder, kind, rule })
}

fn build_textarea(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let label = a.text("label")?;
    let bind = resolve_bind(ev, a, &label)?;
    let value = a.text_opt("value")?.or_else(|| ev.var_default_text(&bind)).unwrap_or_default();
    let placeholder = a.text_opt("placeholder")?;
    let rows = a.num_opt("rows")?.unwrap_or(3.0).round().clamp(2.0, 10.0) as u8;
    let rule = field_rule(a)?;
    Ok(Node::TextArea { label, bind, value, placeholder, rows, rule })
}

fn build_select_or_radio(ev: &mut Eval<'_>, a: &mut Args, radio: bool) -> Result<Node, ParseError> {
    let line = a.line;
    let name = if radio { "Radio" } else { "Select" };
    let label = a.text("label")?;
    let options = field_options(a.take("options"), name, line)?;
    if options.is_empty() {
        return err(line, format!("{name} needs at least one option"));
    }
    if options.len() > MAX_LIST_ITEMS {
        return err(line, format!("{name} has more than {MAX_LIST_ITEMS} options"));
    }
    let bind = resolve_bind(ev, a, &label)?;
    let value = picked_value(a.text_opt("value")?.or_else(|| ev.var_default_text(&bind)).unwrap_or_default(), &options);
    let required = a.bool_opt("required")?.unwrap_or(false);
    if radio {
        Ok(Node::Radio { label, bind, options, value, required })
    } else {
        Ok(Node::Select { label, bind, options, value, required })
    }
}

fn build_segmented(ev: &mut Eval<'_>, a: &mut Args) -> Result<Node, ParseError> {
    let line = a.line;
    let label = a.text("label")?;
    let options = field_options(a.take("options"), "Segmented", line)?;
    if !(2..=6).contains(&options.len()) {
        return err(line, "Segmented needs between 2 and 6 options");
    }
    let bind = resolve_bind(ev, a, &label)?;
    let value = a.text_opt("value")?.or_else(|| ev.var_default_text(&bind)).map_or_else(|| options[0].value.clone(), |v| picked_value(v, &options));
    Ok(Node::Segmented { label, bind, options, value })
}

fn build_toggle_or_checkbox(ev: &mut Eval<'_>, a: &mut Args, checkbox: bool) -> Result<Node, ParseError> {
    let label = a.text("label")?;
    let bind = resolve_bind(ev, a, &label)?;
    let value = a.bool_opt("value")?.or_else(|| ev.var_default_bool(&bind)).unwrap_or(false);
    let description = a.text_opt("description")?;
    if checkbox {
        Ok(Node::Checkbox { label, bind, value, description })
    } else {
        Ok(Node::Toggle { label, bind, value, description })
    }
}

fn build_stepper_or_slider(ev: &mut Eval<'_>, a: &mut Args, slider: bool) -> Result<Node, ParseError> {
    let line = a.line;
    let name = if slider { "Slider" } else { "Stepper" };
    let label = a.text("label")?;
    let bind = resolve_bind(ev, a, &label)?;
    let min = a.num_opt("min")?.unwrap_or(0.0);
    let max = a.num_opt("max")?.unwrap_or(100.0);
    if min >= max {
        return err(line, format!("{name} needs min < max"));
    }
    let step = a.num_opt("step")?.unwrap_or(1.0);
    let unit = a.text_opt("unit")?;
    let raw = a.num_opt("value")?.or_else(|| ev.var_default_num(&bind)).unwrap_or(min);
    let value = raw.clamp(min, max);
    if slider {
        Ok(Node::Slider { label, bind, value, min, max, step, unit })
    } else {
        Ok(Node::Stepper { label, bind, value, min, max, step, unit })
    }
}
