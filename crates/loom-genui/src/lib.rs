//! Generative UI: a safe, pure-Rust OpenUI Lang engine that agents write in a fenced
//! ```` ```openui ```` block and Loom draws natively on `rune` + `rune-kit`.
//!
//! A program is assignment statements, one per line (expressions may span lines inside brackets):
//! `root = Card([summary, chart, actions], title: "…")`. Names may be used before they are
//! defined. Only the components in [`COMPONENTS`], built-ins in [`BUILTINS`], and actions in
//! [`ACTIONS`] exist; that single table drives both validation and [`prompt_section`], so what
//! agents are told and what parses never drift apart.
//!
//! Nothing here executes host code, touches disk, or touches the network: parsing yields a
//! [`Document`] of plain data or a [`ParseError`]. Actions are plain data and only run when a
//! person presses a control. Hard caps: [`MAX_SOURCE_BYTES`], [`MAX_STATEMENTS`], [`MAX_DEPTH`],
//! [`MAX_TABLE_CELLS`], [`MAX_WORK`], [`MAX_STRING_BYTES`], [`MAX_LIST_ITEMS`], and
//! [`MAX_CHART_POINTS`].

mod catalog;
mod components;
mod eval;
pub mod form;
pub mod helpers;
mod lex;
mod parse;
pub mod telemetry;

pub use catalog::{
    ACTIONS, BADGE_TONES, BUILTINS, CARD_STYLES, COMPONENTS, NOTICE_TONES, Param, STEP_STATUSES,
    Spec, TABLE_HIGHLIGHTS, TEXT_TONES, VARIANTS, prompt_section,
};
pub use telemetry::{ReplyTelemetry, component_family, inspect_reply, is_valid_mermaid_block};
pub use form::{
    FieldRule, FieldValue, FormControlMeta, FormValidation, InputKind, collect_controls,
    format_submit_message, slug_bind, validate_field, validate_form, validate_pattern,
};
pub use helpers::{
    SortOrder, build_csv, compare_cells, compute_highlights, filter_and_sort_indices, format_num,
    format_usd_cell, is_usd_column, parse_cell_num, series_bounds,
};

use std::collections::HashMap;
use std::fmt;

/// The largest program accepted.
pub const MAX_SOURCE_BYTES: usize = 32 * 1024;
/// The most statements in one program.
pub const MAX_STATEMENTS: usize = 200;
/// The deepest component nesting (`root` is level 1).
pub const MAX_DEPTH: usize = 16;
/// The most table cells, per table and across the whole program.
pub const MAX_TABLE_CELLS: usize = 500;
/// The deepest bracket/expression nesting the parser descends into.
pub const MAX_NEST: usize = 64;
/// The most evaluation steps permitted in one program (guards against DAG expansion).
pub const MAX_WORK: usize = 20_000;
/// The largest evaluated string (guards against `"a" + "a"` exponential growth via refs).
pub const MAX_STRING_BYTES: usize = 16 * 1024;
/// The most elements in any evaluated list.
pub const MAX_LIST_ITEMS: usize = 500;
/// The most data points in any chart series or bar list.
pub const MAX_CHART_POINTS: usize = 200;
/// The longest message a `@ToAssistant` or `@Copy` action may carry.
pub const MAX_MESSAGE: usize = 4_000;
/// The longest URL an `@OpenUrl` action may carry.
pub const MAX_URL: usize = 2_048;
/// The longest `confirm` text on a Button or Choice option.
pub const MAX_CONFIRM: usize = 200;

/// A parsed program: the tree `root` describes, plus any `$var` defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub root: Node,
    pub defaults: Vec<(String, FieldValue)>,
}

impl Document {
    /// Every node, `root` first, in pre-order (including nested `Tabs` and `Disclosure` content).
    pub fn nodes(&self) -> Vec<&Node> {
        fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
            out.push(n);
            match n {
                Node::Card { children, .. }
                | Node::Stack { children, .. }
                | Node::Row { children, .. }
                | Node::Form { children, .. } => {
                    children.iter().for_each(|c| walk(c, out));
                }
                Node::Tabs { items } => {
                    items.iter().for_each(|t| walk(&t.content, out));
                }
                Node::Disclosure { content, .. } => walk(content, out),
                Node::Heading { .. }
                | Node::Text { .. }
                | Node::Badge { .. }
                | Node::KeyValue { .. }
                | Node::Table { .. }
                | Node::Checklist { .. }
                | Node::Progress { .. }
                | Node::Button { .. }
                | Node::Notice { .. }
                | Node::Metrics { .. }
                | Node::Metric(_)
                | Node::BarChart { .. }
                | Node::BarList { .. }
                | Node::LineChart { .. }
                | Node::AreaChart { .. }
                | Node::ShareBar { .. }
                | Node::DonutChart { .. }
                | Node::Ring { .. }
                | Node::Sparkline { .. }
                | Node::Steps { .. }
                | Node::DataTable { .. }
                | Node::Choice { .. }
                | Node::Suggestions { .. }
                | Node::Submit { .. }
                | Node::Input { .. }
                | Node::TextArea { .. }
                | Node::Select { .. }
                | Node::Segmented { .. }
                | Node::Radio { .. }
                | Node::Toggle { .. }
                | Node::Checkbox { .. }
                | Node::Stepper { .. }
                | Node::Slider { .. } => {}
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// Deepest component nesting level (`root` is 1).
    pub fn max_depth(&self) -> usize {
        fn depth(n: &Node) -> usize {
            match n {
                Node::Card { children, .. }
                | Node::Stack { children, .. }
                | Node::Row { children, .. }
                | Node::Form { children, .. } => {
                    1 + children.iter().map(depth).max().unwrap_or(0)
                }
                Node::Tabs { items } => 1 + items.iter().map(|t| depth(&t.content)).max().unwrap_or(0),
                Node::Disclosure { content, .. } => 1 + depth(content),
                Node::Heading { .. }
                | Node::Text { .. }
                | Node::Badge { .. }
                | Node::KeyValue { .. }
                | Node::Table { .. }
                | Node::Checklist { .. }
                | Node::Progress { .. }
                | Node::Button { .. }
                | Node::Notice { .. }
                | Node::Metrics { .. }
                | Node::Metric(_)
                | Node::BarChart { .. }
                | Node::BarList { .. }
                | Node::LineChart { .. }
                | Node::AreaChart { .. }
                | Node::ShareBar { .. }
                | Node::DonutChart { .. }
                | Node::Ring { .. }
                | Node::Sparkline { .. }
                | Node::Steps { .. }
                | Node::DataTable { .. }
                | Node::Choice { .. }
                | Node::Suggestions { .. }
                | Node::Submit { .. }
                | Node::Input { .. }
                | Node::TextArea { .. }
                | Node::Select { .. }
                | Node::Segmented { .. }
                | Node::Radio { .. }
                | Node::Toggle { .. }
                | Node::Checkbox { .. }
                | Node::Stepper { .. }
                | Node::Slider { .. } => 1,
            }
        }
        depth(&self.root)
    }

    /// Total table cells across every `Table` and `DataTable` in the document.
    pub fn table_cells(&self) -> usize {
        self.nodes()
            .into_iter()
            .map(|n| match n {
                Node::Table { columns, rows, .. } | Node::DataTable { columns, rows, .. } => {
                    columns.len().saturating_mul(rows.len().max(1))
                }
                Node::Card { .. }
                | Node::Stack { .. }
                | Node::Row { .. }
                | Node::Heading { .. }
                | Node::Text { .. }
                | Node::Badge { .. }
                | Node::KeyValue { .. }
                | Node::Checklist { .. }
                | Node::Progress { .. }
                | Node::Button { .. }
                | Node::Notice { .. }
                | Node::Metrics { .. }
                | Node::Metric(_)
                | Node::BarChart { .. }
                | Node::BarList { .. }
                | Node::LineChart { .. }
                | Node::AreaChart { .. }
                | Node::ShareBar { .. }
                | Node::DonutChart { .. }
                | Node::Ring { .. }
                | Node::Sparkline { .. }
                | Node::Tabs { .. }
                | Node::Disclosure { .. }
                | Node::Steps { .. }
                | Node::Choice { .. }
                | Node::Suggestions { .. }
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
                | Node::Slider { .. } => 0,
            })
            .sum()
    }
}

impl Node {
    /// The catalog name this node was written as (`Card`, `BarChart`, `Choice`, …).
    pub fn name(&self) -> &'static str {
        match self {
            Node::Card { .. } => "Card",
            Node::Stack { .. } => "Stack",
            Node::Row { .. } => "Row",
            Node::Heading { .. } => "Heading",
            Node::Text { .. } => "Text",
            Node::Badge { .. } => "Badge",
            Node::KeyValue { .. } => "KeyValue",
            Node::Table { .. } => "Table",
            Node::Checklist { .. } => "Checklist",
            Node::Progress { .. } => "Progress",
            Node::Button { .. } => "Button",
            Node::Notice { .. } => "Notice",
            Node::Metrics { .. } => "Metrics",
            Node::Metric(_) => "Metric",
            Node::BarChart { .. } => "BarChart",
            Node::BarList { .. } => "BarList",
            Node::LineChart { .. } => "LineChart",
            Node::AreaChart { .. } => "AreaChart",
            Node::ShareBar { .. } => "ShareBar",
            Node::DonutChart { .. } => "DonutChart",
            Node::Ring { .. } => "Ring",
            Node::Sparkline { .. } => "Sparkline",
            Node::Tabs { .. } => "Tabs",
            Node::Disclosure { .. } => "Disclosure",
            Node::Steps { .. } => "Steps",
            Node::DataTable { .. } => "DataTable",
            Node::Choice { .. } => "Choice",
            Node::Suggestions { .. } => "Suggestions",
            Node::Form { .. } => "Form",
            Node::Submit { .. } => "Submit",
            Node::Input { .. } => "Input",
            Node::TextArea { .. } => "TextArea",
            Node::Select { .. } => "Select",
            Node::Segmented { .. } => "Segmented",
            Node::Radio { .. } => "Radio",
            Node::Toggle { .. } => "Toggle",
            Node::Checkbox { .. } => "Checkbox",
            Node::Stepper { .. } => "Stepper",
            Node::Slider { .. } => "Slider",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Base,
    Muted,
    Faint,
    Accent,
    Success,
    Warning,
    Danger,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    Neutral,
    Contrast,
    Outline,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CardStyle {
    #[default]
    Card,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableHighlight {
    Min,
    Max,
    RowMin,
    RowMax,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableStyle {
    #[default]
    Plain,
    Striped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableDensity {
    #[default]
    Regular,
    Compact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableTotal {
    #[default]
    None,
    LastRow,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableOpts {
    pub style: TableStyle,
    pub density: TableDensity,
    pub total: TableTotal,
    pub highlight: Option<TableHighlight>,
    pub caption: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StepStatus {
    Done,
    Active,
    #[default]
    Pending,
    Warning,
    Error,
}

/// What a button or choice action does when pressed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Send this text as the user's next message to the agent that wrote the block.
    ToAssistant(String),
    /// Open this `http://` or `https://` address.
    OpenUrl(String),
    /// Copy this text to the clipboard.
    Copy(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub label: String,
    pub align: Align,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MetricItem {
    pub label: String,
    pub value: String,
    pub delta: Option<String>,
    pub tone: Tone,
    pub sparkline: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartPoint {
    pub label: String,
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartSeries {
    pub name: String,
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PieSegment {
    pub label: String,
    pub value: f32,
    pub tone: Option<Tone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabPane {
    pub label: String,
    pub content: Node,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepItem {
    pub title: String,
    pub detail: Option<String>,
    pub status: StepStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceOption {
    pub label: String,
    pub description: Option<String>,
    pub message: String,
    pub badge: Option<String>,
    pub variant: Variant,
    pub confirm: Option<String>,
}

/// One option of a `Select`, `Segmented`, or `Radio`: `label` is shown, `value` is submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldOption {
    pub label: String,
    pub value: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestionItem {
    pub label: String,
    pub message: String,
}

/// One drawn component.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Card {
        title: Option<String>,
        subtitle: Option<String>,
        badge: Option<String>,
        badge_tone: Tone,
        style: CardStyle,
        expandable: bool,
        children: Vec<Node>,
    },
    Stack { gap: f32, children: Vec<Node> },
    Row { gap: f32, wrap: bool, children: Vec<Node> },
    Heading { text: String, level: u8 },
    Text { text: String, tone: Tone },
    Badge { label: String, tone: Tone },
    KeyValue { items: Vec<(String, String)> },
    Table { columns: Vec<Column>, rows: Vec<Vec<String>>, opts: TableOpts },
    Checklist { items: Vec<(String, bool)>, bind: Option<String> },
    /// `fraction` is in `0.0..=1.0`.
    Progress { fraction: f32, label: Option<String> },
    /// `confirm`: what the action does, for a dialog the user must accept before it runs.
    Button { label: String, action: Action, variant: Variant, confirm: Option<String> },
    Notice { title: Option<String>, text: String, tone: Tone },
    Metrics { items: Vec<MetricItem> },
    Metric(MetricItem),
    BarChart {
        title: Option<String>,
        data: Vec<ChartPoint>,
        horizontal: bool,
        height: f32,
        unit: Option<String>,
    },
    BarList { title: Option<String>, items: Vec<ChartPoint>, unit: Option<String> },
    LineChart {
        title: Option<String>,
        labels: Vec<String>,
        series: Vec<ChartSeries>,
        height: f32,
        unit: Option<String>,
    },
    AreaChart {
        title: Option<String>,
        labels: Vec<String>,
        series: Vec<ChartSeries>,
        height: f32,
        unit: Option<String>,
    },
    ShareBar { title: Option<String>, segments: Vec<PieSegment>, unit: Option<String> },
    DonutChart {
        title: Option<String>,
        segments: Vec<PieSegment>,
        center: Option<String>,
        unit: Option<String>,
    },
    Ring {
        fraction: f32,
        label: Option<String>,
        value_text: Option<String>,
        tone: Tone,
    },
    Sparkline { values: Vec<f32>, label: Option<String>, tone: Tone },
    Tabs { items: Vec<TabPane> },
    Disclosure { title: String, content: Box<Node>, open: bool },
    Steps { items: Vec<StepItem> },
    DataTable {
        columns: Vec<Column>,
        rows: Vec<Vec<String>>,
        searchable: bool,
        page_size: usize,
        opts: TableOpts,
    },
    Choice { prompt: Option<String>, options: Vec<ChoiceOption> },
    Suggestions { items: Vec<SuggestionItem> },
    Form {
        title: Option<String>,
        submit_label: Option<String>,
        message: Option<String>,
        confirm: Option<String>,
        children: Vec<Node>,
    },
    Submit {
        label: String,
        message: Option<String>,
        variant: Variant,
        confirm: Option<String>,
    },
    Input {
        label: String,
        bind: String,
        value: String,
        placeholder: Option<String>,
        kind: InputKind,
        rule: FieldRule,
    },
    TextArea {
        label: String,
        bind: String,
        value: String,
        placeholder: Option<String>,
        rows: u8,
        rule: FieldRule,
    },
    Select {
        label: String,
        bind: String,
        options: Vec<FieldOption>,
        value: String,
        required: bool,
    },
    Segmented { label: String, bind: String, options: Vec<FieldOption>, value: String },
    Radio {
        label: String,
        bind: String,
        options: Vec<FieldOption>,
        value: String,
        required: bool,
    },
    Toggle { label: String, bind: String, value: bool, description: Option<String> },
    Checkbox { label: String, bind: String, value: bool, description: Option<String> },
    Stepper {
        label: String,
        bind: String,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        unit: Option<String>,
    },
    Slider {
        label: String,
        bind: String,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        unit: Option<String>,
    },
}

/// Why a program was refused: the line (from 1; 0 when it is about the whole program) and what
/// is wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for ParseError {}

pub(crate) fn err<T>(line: usize, message: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError { line, message: message.into() })
}

/// Parse and evaluate `source`. With `streaming` (the block or the message is still arriving),
/// an unfinished last statement is left out and names not defined yet are left out of the lists
/// they appear in, so the UI fills in as it streams; settled, both are errors.
pub fn parse(source: &str, streaming: bool) -> Result<Document, ParseError> {
    if source.len() > MAX_SOURCE_BYTES {
        return err(0, format!("the program is over {} KB", MAX_SOURCE_BYTES / 1024));
    }
    let toks = lex::lex(source, streaming)?;
    let stmts = parse::statements(&toks, streaming)?;
    if stmts.len() > MAX_STATEMENTS {
        return err(0, format!("more than {MAX_STATEMENTS} statements"));
    }
    let mut defs: HashMap<&str, (&parse::Expr, usize)> = HashMap::new();
    let mut var_defs: HashMap<&str, usize> = HashMap::new();
    let mut var_stmts: Vec<(&str, &parse::Expr, usize)> = Vec::new();
    for s in &stmts {
        if s.is_var {
            if var_defs.insert(s.name.as_str(), s.line).is_some() {
                return err(s.line, format!("`${}` is assigned twice", s.name));
            }
            var_stmts.push((s.name.as_str(), &s.value, s.line));
        } else if defs.insert(s.name.as_str(), (&s.value, s.line)).is_some() {
            return err(s.line, format!("`{}` is assigned twice", s.name));
        }
    }
    let Some(&(root, line)) = defs.get("root") else {
        return err(0, "no `root = ...` statement");
    };
    eval::eval_root(&defs, &var_stmts, root, line, streaming)
}

/// The `openui` fenced blocks in a Markdown reply, in order, and the reply without them (other
/// fences stay in the prose). Fences follow CommonMark: three or more backticks or tildes, at most
/// three spaces of indent, the info string's first word is the language (any case), and the block
/// ends at a fence of the same character at least as long, or at the end of the text.
pub fn split_blocks(markdown: &str) -> (Vec<String>, String) {
    let mut blocks = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let mut lines = markdown.lines();
    let fence = |line: &str| -> Option<(char, usize, String)> {
        let t = line.trim_start_matches(' ');
        if line.len() - t.len() > 3 {
            return None;
        }
        let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let n = t.chars().take_while(|c| *c == ch).count();
        let info = t[n..].trim();
        (n >= 3 && !(ch == '`' && info.contains('`'))).then(|| (ch, n, info.to_owned()))
    };
    while let Some(line) = lines.next() {
        let Some((ch, n, info)) = fence(line) else {
            prose.push(line);
            continue;
        };
        let mut body = Vec::new();
        let mut close = None;
        for l in lines.by_ref() {
            if fence(l).is_some_and(|(c, m, rest)| c == ch && m >= n && rest.is_empty()) {
                close = Some(l);
                break;
            }
            body.push(l);
        }
        if info.split_whitespace().next().is_some_and(|l| l.eq_ignore_ascii_case("openui")) {
            blocks.push(body.join("\n"));
        } else {
            prose.push(line);
            prose.extend(body);
            prose.extend(close);
        }
    }
    (blocks, prose.join("\n"))
}

/// `url` trimmed, when it is an `http://` or `https://` address with a host and no spaces or
/// control characters. Anything else (`javascript:`, `file:`, `data:`, `mailto:`, a path) is
/// refused.
pub fn web_url(url: &str) -> Option<String> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let ok = !host.is_empty()
        && !host.starts_with('@')
        && u.len() <= MAX_URL
        && !u.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\' | '`'));
    ok.then(|| u.to_owned())
}

/// `3`, `2.5`, `-0.125`: whole numbers without a decimal point.
pub fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Node {
        parse(src, false).unwrap_or_else(|e| panic!("{e}\n{src}")).root
    }

    fn bad(src: &str) -> String {
        match parse(src, false) {
            Ok(d) => panic!("parsed: {d:?}\n{src}"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn openui_blocks_are_split_from_the_prose_around_them() {
        let md = "Here it is:\n\n```openui\nroot = Text(\"a\")\n```\n\n~~~~ OpenUI extra words\nroot = Text(\"b\")\n```\nstill b\n~~~~\n\n```rust\nlet x = 1;\n```\n    ```openui\nindented four: prose\nDone.";
        let (blocks, prose) = split_blocks(md);
        assert_eq!(blocks, vec!["root = Text(\"a\")".to_owned(), "root = Text(\"b\")\n```\nstill b".to_owned()]);
        assert!(prose.starts_with("Here it is:") && prose.contains("```rust\nlet x = 1;\n```") && prose.ends_with("Done."), "{prose}");
        assert!(!prose.contains("Text("), "{prose}");
        assert_eq!(split_blocks("```openui\nroot = Text(\"c\")").0, vec!["root = Text(\"c\")".to_owned()]);
        assert!(split_blocks("no fences").0.is_empty());
    }

    #[test]
    fn nodes_come_in_pre_order_including_tabs_and_disclosure() {
        let d = parse(
            r#"root = Card([Tabs([{label: "A", content: Badge("x")}, {label: "B", content: Disclosure("More", Button("Go", @ToAssistant("go")))}]), Table(["A"], [[1]])])"#,
            false,
        )
        .unwrap();
        let names: Vec<&str> = d.nodes().iter().map(|n| n.name()).collect();
        assert_eq!(names, ["Card", "Tabs", "Badge", "Disclosure", "Button", "Table"]);
    }

    #[test]
    fn backward_compatible_card_table_and_builtins() {
        let n = ok(r#"
root = Card([status, checks, cost, actions], title: "Release 2.4")
status = Row([Badge("On track", tone: "success"), Text("2 of 3 checks pass", tone: "muted")])
checks = Checklist([{label: "Unit tests", checked: true}, {label: "Sign-off", checked: false}])
lines = [{item: "CI", usd: 12.5}, {item: "Review", usd: 30}]
cost = Table(["Item", {label: "USD", align: "end"}], [["CI", 12.5], ["Review", 30], ["Total", @Round(@Sum(lines, "usd"), 2)]])
actions = Row([Button("Ship", @ToAssistant("Ship 2.4"), variant: "contrast", confirm: "Ships 2.4"), Button("Docs", @OpenUrl("https://example.com"))])
"#);
        assert_eq!(n.name(), "Card");
    }

    #[test]
    fn pure_expressions_precedence_and_short_circuit() {
        let n = ok(r#"
a = 10
b = 3
total = 0
ratio = total > 0 ? a / total : 0
label = (a + b * 2 == 16 && !false) ? "ok:" + (a - b) : "nope"
root = Text(label + " / " + ratio)
"#);
        assert_eq!(n, Node::Text { text: "ok:7 / 0".into(), tone: Tone::Base });
    }

    #[test]
    fn new_builtins_compute_exact_stats_and_formatting() {
        let n = ok(r#"
nums = [10, 20, 30]
objs = [{ms: 12}, {ms: 48}, {ms: 30}]
root = KeyValue([
  ["avg", @Avg(objs, "ms")],
  ["min", @Min(nums)],
  ["max", @Max(objs, "ms")],
  ["pct", @Pct(2, 3, 1)],
  ["pct0", @Pct(1, 0)],
  ["usd", @Money(1234.5)],
  ["compact", @Compact(12500)],
  ["joined", @Join(["a", "b", "c"], " · ")],
])
"#);
        assert_eq!(
            n,
            Node::KeyValue {
                items: vec![
                    ("avg".into(), "30".into()),
                    ("min".into(), "10".into()),
                    ("max".into(), "48".into()),
                    ("pct".into(), "66.7%".into()),
                    ("pct0".into(), "0%".into()),
                    ("usd".into(), "$1,234.50".into()),
                    ("compact".into(), "12.5k".into()),
                    ("joined".into(), "a · b · c".into()),
                ]
            }
        );
    }

    #[test]
    fn phase1_charts_choice_tabs_datatable_and_copy_parse() {
        let n = ok(r#"
root = Card([notice, metrics, bar, blist, line, area, share, donut, ring, spark, steps, tabs, dt, choice, sugg, cp], title: "Phase 1", subtitle: "Benchmark", badge: "v2", style: "flat")
notice = Notice("All crates green.", title: "Ready", tone: "success")
metrics = Metrics([{label: "p95", value: "14 ms", delta: "-22%", tone: "success", sparkline: [22, 19, 17, 14]}])
bar = BarChart([{label: "core", value: 12}, {label: "app", value: 18}], title: "Build (s)", unit: "s")
blist = BarList([["loom-app", 495], ["loom-core", 541]], title: "LOC (hundreds)")
line = LineChart(["v1", "v2", "v3"], [{name: "p50", values: [12, 9, 7]}, {name: "p95", values: [30, 22, 14]}], title: "Latency")
area = AreaChart(["Mon", "Tue", "Wed"], [4, 7, 5], title: "PRs")
share = ShareBar([{label: "Pass", value: 42, tone: "success"}, {label: "Skip", value: 3, tone: "warning"}], title: "Tests")
donut = DonutChart([{label: "Rust", value: 88}, {label: "Py", value: 12}], center: "88%", title: "Share")
ring = Ring(0.84, label: "Coverage", tone: "success")
spark = Sparkline([3, 5, 4, 8, 7], label: "Trend", tone: "accent")
steps = Steps([{title: "Parse", status: "done"}, {title: "Render", detail: "GPU", status: "active"}, {title: "Ship", status: "pending"}])
tabs = Tabs([{label: "One", content: Text("1")}, {label: "Two", content: Metric("Runs", 42)}])
dt = DataTable(["Crate", {label: "Ms", align: "end"}], [["core", 120], ["app", 240]], searchable: true, page_size: 5, striped: true)
choice = Choice([{label: "Merge now", description: "Fast-forward main", message: "Merge PR", badge: "Recommended", variant: "contrast", confirm: "Merges into main."}], prompt: "Next step")
sugg = Suggestions(["Run gate", {label: "Show diff", message: "Show me the full diff"}])
cp = Button("Copy SHA", @Copy("9e4d4e3b"), variant: "outline")
"#);
        assert_eq!(n.name(), "Card");
    }

    #[test]
    fn chart_name_stays_rejected_and_string_doubling_is_capped() {
        assert!(bad("root = Chart([1, 2, 3])").contains("not a component"));
        let bomb = "a = \"0123456789abcdef\"\nb = a + a\nc = b + b\nd = c + c\ne = d + d\nf = e + e\ng = f + f\nh = g + g\ni = h + h\nj = i + i\nk = j + j\nl = k + k\nroot = Text(l)";
        assert!(bad(bomb).contains("too long"));
        assert!(bad("root = Text(1 / 0)").contains("divide by zero"));
    }

    #[test]
    fn streaming_tolerates_incomplete_tail_and_forward_refs() {
        let d = parse("root = Stack([a, b])\na = Text(\"hi\")\nb = Text(\"unfinished", true).unwrap();
        assert_eq!(d.root, Node::Stack { gap: 8.0, children: vec![Node::Text { text: "hi".into(), tone: Tone::Base }] });
    }

    #[test]
    fn prompt_section_lists_every_catalog_entry_and_stays_compact() {
        let p = prompt_section();
        assert_eq!(p, prompt_section());
        for c in COMPONENTS {
            assert!(p.contains(&c.signature(false)), "missing component {}", c.name);
        }
        for b in BUILTINS {
            assert!(p.contains(&b.signature(true)), "missing builtin {}", b.name);
        }
        for a in ACTIONS {
            assert!(p.contains(&a.signature(true)), "missing action {}", a.name);
        }
        for dropped in ["@shared", "@Set", "@Run", "Query", "Mutation"] {
            assert!(p.contains(dropped), "missing dropped construct {dropped}");
        }
        let lower = p.to_ascii_lowercase();
        assert!(!lower.contains("idle") && !lower.contains("landing"), "forbidden token in prompt_section");
        assert!(!p.contains("```json") && !p.contains("loom-report"), "forbidden token in prompt_section");
        let (blocks, _) = split_blocks(&p);
        assert_eq!(blocks.len(), 2, "expected the rollup and form recipes in prompt_section");
        for block in &blocks {
            assert!(block.len() <= MAX_SOURCE_BYTES);
            parse(block, false).unwrap_or_else(|e| panic!("recipe failed to parse: {e}\n{block}"));
        }
        for guidance in ["| Reply shape |", "```mermaid", "flowchart LR", "sequenceDiagram", "stateDiagram-v2", "Keep prose", "at most 1–2 visual blocks"] {
            assert!(p.contains(guidance), "missing guidance {guidance}");
        }
        assert!(p.len() <= 8_800, "prompt_section too large: {} bytes", p.len());
    }

    #[test]
    fn form_recipe_submit_message_takes_the_field_values() {
        let (blocks, _) = split_blocks(&prompt_section());
        let root = parse(&blocks[1], false).unwrap().root;
        let fields: Vec<(String, String, String)> = collect_controls(&root)
            .into_iter()
            .map(|c| (c.bind.clone(), c.label.clone(), format!("<{}>", c.bind)))
            .collect();
        assert_eq!(fields.len(), 3);
        let out = format_submit_message(Some("Run release $tag on $channel, dry run: $dry_run"), None, &fields);
        assert_eq!(out, "Run release <tag> on <channel>, dry run: <dry_run>");
        assert!(blocks[1].contains("Run release $tag on $channel, dry run: $dry_run"));
    }

    #[test]
    fn named_args_errors_and_clamping() {
        assert_eq!(
            ok(r#"root = Text("hi", tone: "muted")"#),
            Node::Text { text: "hi".into(), tone: Tone::Muted }
        );
        assert_eq!(
            ok(r#"root = Text("hi", tone = "danger")"#),
            Node::Text { text: "hi".into(), tone: Tone::Danger }
        );
        assert!(bad(r#"root = Text("hi", bogus: 1)"#).contains("no parameter"));
        assert!(bad(r#"root = Text("hi", "muted", "extra")"#).contains("too many arguments"));
        assert!(bad(r#"root = Text("hi", tone: "muted", tone: "accent")"#).contains("given twice"));
        assert!(bad(r#"root = Text()"#).contains("needs"));
        assert!(bad(r#"root = Text("hi", tone: "rainbow")"#).contains("one of"));
        assert!(bad(r#"root = Badge("hi", tone: "rainbow")"#).contains("one of"));
        assert!(bad(r#"root = Notice("hi", tone: "rainbow")"#).contains("one of"));
        assert_eq!(
            ok(r#"root = Heading("H", level: 0)"#),
            Node::Heading { text: "H".into(), level: 1 }
        );
        assert_eq!(
            ok(r#"root = Heading("H", level: 9)"#),
            Node::Heading { text: "H".into(), level: 3 }
        );
        assert_eq!(
            ok(r#"root = Progress(150)"#),
            Node::Progress { fraction: 1.0, label: None }
        );
        assert_eq!(
            ok(r#"root = Progress(40)"#),
            Node::Progress { fraction: 0.4, label: None }
        );
        assert_eq!(
            ok(r#"root = Progress(-0.5)"#),
            Node::Progress { fraction: 0.0, label: None }
        );
    }

    #[test]
    fn button_confirm_validation() {
        assert_eq!(
            ok(r#"root = Button("Go", @ToAssistant("go"), "contrast", "Confirm?")"#),
            Node::Button {
                label: "Go".into(),
                action: Action::ToAssistant("go".into()),
                variant: Variant::Contrast,
                confirm: Some("Confirm?".into()),
            }
        );
        assert_eq!(
            ok(r#"root = Button("Go", @ToAssistant("go"), confirm: "  Confirm?  ")"#),
            Node::Button {
                label: "Go".into(),
                action: Action::ToAssistant("go".into()),
                variant: Variant::Neutral,
                confirm: Some("Confirm?".into()),
            }
        );
        assert_eq!(
            ok(r#"root = Button("Go", @ToAssistant("go"), confirm: null)"#),
            Node::Button {
                label: "Go".into(),
                action: Action::ToAssistant("go".into()),
                variant: Variant::Neutral,
                confirm: None,
            }
        );
        assert!(bad(r#"root = Button("Go", @ToAssistant("go"), confirm: "   ")"#).contains("not be empty"));
        let too_long = "x".repeat(MAX_CONFIRM + 1);
        assert!(bad(&format!(r#"root = Button("Go", @ToAssistant("go"), confirm: "{too_long}")"#)).contains("over"));
    }

    #[test]
    fn actions_url_allowlist_and_message_caps() {
        assert_eq!(
            ok(r#"root = Button("A", @OpenUrl("https://example.com/a?b=1#c"))"#),
            Node::Button {
                label: "A".into(),
                action: Action::OpenUrl("https://example.com/a?b=1#c".into()),
                variant: Variant::Neutral,
                confirm: None,
            }
        );
        assert_eq!(
            ok(r#"root = Button("A", @OpenUrl("http://example.com"))"#),
            Node::Button {
                label: "A".into(),
                action: Action::OpenUrl("http://example.com".into()),
                variant: Variant::Neutral,
                confirm: None,
            }
        );
        for bad_url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "mailto:a@b.com",
            "ftp://example.com",
            "https://",
            "https://exa mple.com",
            "https://example.com/\nx",
            "https://exa\u{7}mple.com",
        ] {
            assert!(
                bad(&format!(r#"root = Button("A", @OpenUrl("{bad_url}"))"#)).contains("http"),
                "expected rejection for {bad_url}"
            );
        }
        let long_url = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert!(bad(&format!(r#"root = Button("A", @OpenUrl("{long_url}"))"#)).contains("http"));
        let long_msg = "a".repeat(MAX_MESSAGE + 1);
        assert!(bad(&format!(r#"root = Button("A", @ToAssistant("{long_msg}"))"#)).contains("over"));
        assert!(bad(&format!(r#"root = Button("A", @Copy("{long_msg}"))"#)).contains("over"));
        assert!(bad(r#"root = Button("   ", @ToAssistant("hi"))"#).contains("needs a label"));
        assert!(bad(r#"root = Button("A", @ToAssistant("   "))"#).contains("not empty"));
        assert!(bad(r#"root = Text(@ToAssistant("hi"))"#).contains("must be text"));
    }

    #[test]
    fn dropped_constructs_and_comments_escapes() {
        for dropped in [
            r#"root = Text($state(0))"#,
            r#"root = Text(@shared("x"))"#,
            r#"root = Button("A", @Set("x", 1))"#,
            r#"root = Button("A", @Run("ls"))"#,
            r#"root = Query("x")"#,
            r#"root = Mutation("x")"#,
            r#"root = Text(@Fetch("x"))"#,
        ] {
            assert!(!bad(dropped).is_empty(), "expected error for {dropped}");
        }
        let n = ok("# hash comment\n// slash comment\nroot = Text(\"caf\\u00e9\")");
        assert_eq!(n, Node::Text { text: "café".into(), tone: Tone::Base });
        assert!(bad(r#"root = Text("bad\q")"#).contains("escape"));
        assert!(bad("root = Text(\"unclosed)").contains("never closed"));
    }

    #[test]
    fn caps_cycles_and_settled_failures() {
        let huge = format!("root = Text(\"{}\")", "a".repeat(MAX_SOURCE_BYTES + 1));
        assert!(bad(&huge).contains("KB"));

        let mut many = String::from("root = Text(\"ok\")\n");
        for i in 0..MAX_STATEMENTS {
            many.push_str(&format!("x{i} = {i}\n"));
        }
        assert!(bad(&many).contains("statements"));

        let mut deep_inline = String::from("Text(\"leaf\")");
        for _ in 0..MAX_DEPTH {
            deep_inline = format!("Stack([{deep_inline}])");
        }
        assert!(bad(&format!("root = {deep_inline}")).contains("deep"));

        let mut deep_refs = String::from("root = n0\n");
        for i in 0..MAX_DEPTH {
            deep_refs.push_str(&format!("n{i} = Stack([n{}])\n", i + 1));
        }
        deep_refs.push_str(&format!("n{MAX_DEPTH} = Text(\"leaf\")\n"));
        assert!(bad(&deep_refs).contains("deep"));

        assert!(bad("root = a\na = b\nb = a").contains("cycle"));
        assert!(bad("root = root").contains("cycle"));

        let exact_row = format!("[{}]", ["1"; 10].join(", "));
        let exact_rows = format!("[{}]", [exact_row.as_str(); MAX_TABLE_CELLS / 10].join(", "));
        let exact_cols = format!("[{}]", ["\"C\""; 10].join(", "));
        assert_eq!(ok(&format!("root = Table({exact_cols}, {exact_rows})")).name(), "Table");

        let over_rows = format!("[{}]", [exact_row.as_str(); MAX_TABLE_CELLS / 10 + 1].join(", "));
        assert!(bad(&format!("root = Table({exact_cols}, {over_rows})")).contains("cells"));

        let half_rows = format!("[{}]", [exact_row.as_str(); MAX_TABLE_CELLS / 20].join(", "));
        let extra_row = format!("[{}]", ["1"; 10].join(", "));
        let over_cum = format!("[{}]", [extra_row.as_str(); MAX_TABLE_CELLS / 20 + 1].join(", "));
        assert!(bad(&format!(
            "root = Stack([Table({exact_cols}, {half_rows}), Table({exact_cols}, {over_cum})])"
        )).contains("cells"));

        let mut dag = String::from("x0 = [1, 1]\n");
        for i in 1..15 {
            dag.push_str(&format!("x{i} = [x{}, x{}]\n", i - 1, i - 1));
        }
        dag.push_str("root = Text(x14)");
        assert!(!bad(&dag).is_empty());

        let deep_brackets = format!("root = Text({}1{})", "(".repeat(MAX_NEST + 1), ")".repeat(MAX_NEST + 1));
        assert!(bad(&deep_brackets).contains("nested"));

        assert!(bad("").contains("root"));
        assert!(bad("a = Text(\"hi\")").contains("root"));
        assert!(bad("root = missing").contains("missing"));
        assert!(bad("root = Text(\"a\")\nroot = Text(\"b\")").contains("twice"));
        assert!(bad("root = Text(\"a\") extra").contains("end of the line"));
        assert!(bad("root = \"not a component\"").contains("component"));
        assert!(bad("root = Stack([\"not a component\"])").contains("component"));
    }

    #[test]
    fn phase2_var_defaults_form_submit_and_all_controls() {
        let doc = parse(
            r#"
$name = "Alice"
$bio = ""
$role = "eng"
$view = "summary"
$env = "prod"
$notify = true
$agree = false
$retries = 2
$threshold = 0.75
$checks = ["Unit tests"]
root = Form([
  Input("Name", bind: $name, placeholder: "Your name", type: "text", required: true, min_len: 2, max_len: 40),
  TextArea("Bio", bind: $bio, rows: 3, max_len: 200),
  Select("Role", ["eng", "pm", "design"], bind: $role, required: true),
  Segmented("View", ["summary", "raw"], bind: $view),
  Radio("Environment", ["dev", "staging", "prod"], bind: $env, required: true),
  Toggle("Notify on finish", bind: $notify),
  Checkbox("I agree", bind: $agree),
  Stepper("Retries", bind: $retries, min: 0, max: 5, step: 1),
  Slider("Threshold", bind: $threshold, min: 0, max: 1, step: 0.05),
  Checklist([{label: "Unit tests", checked: true}, {label: "Sign-off", checked: false}], bind: "checks"),
  Submit("Save", message: "Save settings", variant: "contrast", confirm: "Apply?"),
], title: "Settings")
"#,
            false,
        )
        .unwrap();
        assert_eq!(doc.defaults.len(), 10);
        assert_eq!(doc.root.name(), "Form");
        let names: Vec<&str> = doc.nodes().iter().map(|n| n.name()).collect();
        assert_eq!(
            names,
            [
                "Form",
                "Input",
                "TextArea",
                "Select",
                "Segmented",
                "Radio",
                "Toggle",
                "Checkbox",
                "Stepper",
                "Slider",
                "Checklist",
                "Submit",
            ]
        );
    }

    #[test]
    fn pickers_take_strings_and_the_documented_label_value_options() {
        for name in ["Select", "Radio", "Segmented"] {
            let doc = parse(&format!(r#"root = {name}("Env", [{{label: "Production", value: "prod", description: "Live"}}, {{label: "Staging"}}, "dev"], value: "Production")"#), false).unwrap();
            let (Node::Select { options, value, .. } | Node::Radio { options, value, .. } | Node::Segmented { options, value, .. }) = &doc.root else { panic!("{:?}", doc.root) };
            let pairs: Vec<(&str, &str)> = options.iter().map(|o| (o.label.as_str(), o.value.as_str())).collect();
            assert_eq!(pairs, [("Production", "prod"), ("Staging", "Staging"), ("dev", "dev")], "{name}");
            assert_eq!(options[0].description.as_deref(), Some("Live"));
            assert_eq!(value, "prod", "{name}: a label also names the starting value");
            assert!(bad(&format!(r#"root = {name}("Env", [{{color: "red"}}, "b"])"#)).contains("label"), "{name}");
        }
    }

    #[test]
    fn phase2_rejections_password_shared_and_state_call() {
        assert!(bad(r#"root = Input("Password", type: "password")"#).contains("password"));
        assert!(bad(r#"root = Button("A", @shared("x"))"#).contains("action"));
        assert!(bad(r#"root = Text($state(0))"#).contains("state"));
        assert!(bad("$x = 1\n$x = 2\nroot = Text(\"ok\")").contains("twice"));
        assert!(bad(r#"root = Input("Phone", pattern: "^\\d{3}-\\d{4}$")"#).contains("unsupported construct"));
    }

    #[test]
    fn card_badge_tone_defaults_to_neutral_and_rejects_unknown_tones() {
        let tone = |src: &str| match parse(src, false).map(|d| d.root) {
            Ok(Node::Card { badge_tone, .. }) => Some(badge_tone),
            _ => None,
        };
        assert_eq!(tone(r#"root = Card([], badge: "x")"#), Some(Tone::Neutral));
        assert_eq!(tone(r#"root = Card([], badge: "x", badge_tone: "warning")"#), Some(Tone::Warning));
        assert_eq!(tone(r#"root = Card([], badge: "x", badge_tone: "purple")"#), None);
    }
}
