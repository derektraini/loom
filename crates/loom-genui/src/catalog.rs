//! Single-source-of-truth component, built-in, and action catalog driving both parser validation
//! and [`prompt_section`].

use crate::{MAX_DEPTH, MAX_SOURCE_BYTES, MAX_STATEMENTS, MAX_TABLE_CELLS};

/// One parameter of a component, built-in, or action. Positional arguments bind in order; any
/// parameter may also be passed by name (`title: "…"` or `title = "…"`).
#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub name: &'static str,
    pub required: bool,
}

/// One catalog entry: name, parameter list, and the one-line description agents read.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub name: &'static str,
    pub params: &'static [Param],
    pub doc: &'static str,
}

impl Spec {
    /// `Card(children, title?)`, with `@` before a built-in's or an action's name.
    pub fn signature(&self, at: bool) -> String {
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| if p.required { p.name.to_owned() } else { format!("{}?", p.name) })
            .collect();
        format!("{}{}({})", if at { "@" } else { "" }, self.name, params.join(", "))
    }
}

const fn req(name: &'static str) -> Param {
    Param { name, required: true }
}
const fn opt(name: &'static str) -> Param {
    Param { name, required: false }
}

pub const TEXT_TONES: &[&str] = &["base", "muted", "faint", "accent", "success", "warning", "danger"];
pub const BADGE_TONES: &[&str] = &["neutral", "accent", "success", "warning", "danger"];
pub const NOTICE_TONES: &[&str] = &["info", "neutral", "accent", "success", "warning", "danger"];
pub const VARIANTS: &[&str] = &["neutral", "contrast", "outline", "ghost", "danger"];
pub const CARD_STYLES: &[&str] = &["card", "flat"];
pub const TABLE_HIGHLIGHTS: &[&str] = &["min", "max", "rowmin", "rowmax"];
pub const STEP_STATUSES: &[&str] = &["done", "active", "pending", "warning", "error"];

/// Every component Loom renders. Anything else fails to parse (and stays plain code).
pub const COMPONENTS: &[Spec] = &[
    Spec {
        name: "Card",
        params: &[req("children"), opt("title"), opt("subtitle"), opt("badge"), opt("style"), opt("expandable"), opt("badge_tone")],
        doc: "container holding children. Optional title, subtitle, badge, style: card (default) | flat, expandable: true, badge_tone: neutral (default) | accent | success | warning | danger",
    },
    Spec { name: "Stack", params: &[req("children"), opt("gap")], doc: "vertical column. Gap in pt (default 8)" },
    Spec { name: "Row", params: &[req("children"), opt("gap"), opt("wrap")], doc: "horizontal row. Set wrap: true to wrap lines" },
    Spec { name: "Heading", params: &[req("text"), opt("level")], doc: "heading level 1..3 (default 2)" },
    Spec { name: "Text", params: &[req("text"), opt("tone")], doc: "body text. Tone: base | muted | faint | accent | success | warning | danger" },
    Spec { name: "Badge", params: &[req("label"), opt("tone")], doc: "small pill. Tone: neutral | accent | success | warning | danger" },
    Spec { name: "Notice", params: &[req("text"), opt("title"), opt("tone")], doc: "tinted callout banner. Tone: info | neutral | accent | success | warning | danger" },
    Spec { name: "KeyValue", params: &[req("items")], doc: "label/value rows: [[k, v]], [{key, value}], or {k: v}" },
    Spec { name: "Metrics", params: &[req("items")], doc: "wrapping strip of metric tiles: [{label, value, delta?, tone?, sparkline?}]" },
    Spec { name: "Metric", params: &[req("label"), req("value"), opt("delta"), opt("tone"), opt("sparkline")], doc: "single KPI tile with optional delta chip and sparkline array" },
    Spec {
        name: "Table",
        params: &[req("columns"), req("rows"), opt("striped"), opt("compact"), opt("total"), opt("highlight"), opt("caption")],
        doc: "table. Columns: strings or {label, align}. Set total: true to bold the last row. Highlight: min | max | rowmin | rowmax. A cell that is only a status word (Passed, Failed, Pending) or [[Word]] draws as a pill",
    },
    Spec {
        name: "DataTable",
        params: &[req("columns"), req("rows"), opt("searchable"), opt("page_size"), opt("striped"), opt("caption")],
        doc: "interactive table with local search, column sort, pagination, and Copy CSV",
    },
    Spec { name: "Checklist", params: &[req("items"), opt("bind")], doc: "checklist: [{label, checked}], [[label, checked]], or strings. Optional bind: $var" },
    Spec { name: "Progress", params: &[req("value"), opt("max"), opt("label")], doc: "progress bar. Max defaults to 1 (or 100 if value > 1)" },
    Spec { name: "BarChart", params: &[req("data"), opt("title"), opt("horizontal"), opt("height"), opt("unit")], doc: "bar chart with hover readout. Data: [{label, value}] or [[label, value]]" },
    Spec { name: "BarList", params: &[req("items"), opt("title"), opt("unit")], doc: "ranked horizontal bars. Items: [{label, value}] or [[label, value]]" },
    Spec { name: "LineChart", params: &[req("labels"), req("series"), opt("title"), opt("height"), opt("unit")], doc: "multi-series line chart. Series: [nums] or [{name, values}]" },
    Spec { name: "AreaChart", params: &[req("labels"), req("series"), opt("title"), opt("height"), opt("unit")], doc: "filled area chart. Series: [nums] or [{name, values}]" },
    Spec { name: "ShareBar", params: &[req("segments"), opt("title"), opt("unit")], doc: "stacked horizontal share bar with legend. Segments: [{label, value, tone?}]" },
    Spec { name: "DonutChart", params: &[req("segments"), opt("title"), opt("center"), opt("unit")], doc: "donut chart with legend. Segments: [{label, value, tone?}], optional center text" },
    Spec { name: "Ring", params: &[req("value"), opt("max"), opt("label"), opt("tone")], doc: "circular progress meter. Max defaults to 1 (or 100 if value > 1)" },
    Spec { name: "Sparkline", params: &[req("values"), opt("label"), opt("tone")], doc: "compact inline trend sparkline" },
    Spec { name: "Tabs", params: &[req("items")], doc: "local tab switcher. Items: [{label, content}] or [[label, content]]" },
    Spec { name: "Disclosure", params: &[req("title"), req("content"), opt("open")], doc: "collapsible section toggled locally" },
    Spec { name: "Steps", params: &[req("items")], doc: "ordered steps: [{title, detail?, status?}] (status: done | active | pending | warning | error)" },
    Spec {
        name: "Choice",
        params: &[req("options"), opt("prompt")],
        doc: "pick-one option cards. Options: [{label, description?, message?, badge?, variant?, confirm?}] or strings. Locks on reply with Change unlock",
    },
    Spec { name: "Suggestions", params: &[req("items")], doc: "quiet follow-up chips: strings or [{label, message}]" },
    Spec {
        name: "Button",
        params: &[req("label"), req("action"), opt("variant"), opt("confirm")],
        doc: "runs action on press. Variant: neutral | contrast | outline | ghost | danger. Add confirm: \"<one sentence>\" for any hard-to-undo action (merge, delete, release, external send)",
    },
    Spec { name: "Form", params: &[req("children"), opt("title"), opt("submit_label"), opt("message"), opt("confirm")], doc: "form container grouping bound inputs and Submit" },
    Spec { name: "Submit", params: &[req("label"), opt("message"), opt("variant"), opt("confirm")], doc: "submits form values to assistant (locks card with Change unlock)" },
    Spec { name: "Input", params: &[req("label"), opt("bind"), opt("value"), opt("placeholder"), opt("required"), opt("min"), opt("max"), opt("min_len"), opt("max_len"), opt("pattern"), opt("type")], doc: "single-line text input bound to $var (no password inputs)" },
    Spec { name: "TextArea", params: &[req("label"), opt("bind"), opt("value"), opt("placeholder"), opt("rows"), opt("required"), opt("min_len"), opt("max_len")], doc: "multi-line text input bound to $var" },
    Spec { name: "Select", params: &[req("label"), req("options"), opt("bind"), opt("value"), opt("required")], doc: "dropdown picker bound to $var. Options: strings or [{label, value}]" },
    Spec { name: "Segmented", params: &[req("label"), req("options"), opt("bind"), opt("value")], doc: "segmented control bound to $var. Options: strings or [{label, value}]" },
    Spec { name: "Radio", params: &[req("label"), req("options"), opt("bind"), opt("value"), opt("required")], doc: "radio group bound to $var. Options: strings or [{label, value, description?}]" },
    Spec { name: "Toggle", params: &[req("label"), opt("bind"), opt("value"), opt("description")], doc: "boolean switch bound to $var" },
    Spec { name: "Checkbox", params: &[req("label"), opt("bind"), opt("value"), opt("description")], doc: "boolean checkbox bound to $var" },
    Spec { name: "Stepper", params: &[req("label"), opt("bind"), opt("value"), opt("min"), opt("max"), opt("step"), opt("unit")], doc: "numeric +/- stepper bound to $var" },
    Spec { name: "Slider", params: &[req("label"), opt("bind"), opt("value"), opt("min"), opt("max"), opt("step"), opt("unit")], doc: "numeric slider bound to $var" },
];

/// Every pure built-in function (written `@Name(...)`).
pub const BUILTINS: &[Spec] = &[
    Spec { name: "Count", params: &[req("list")], doc: "number of items in a list" },
    Spec { name: "Sum", params: &[req("list"), opt("field")], doc: "sum of numbers or numeric `field` across objects" },
    Spec { name: "Avg", params: &[req("list"), opt("field")], doc: "mean of numbers or numeric `field` (0 if empty)" },
    Spec { name: "Min", params: &[req("list"), opt("field")], doc: "minimum number or numeric `field`" },
    Spec { name: "Max", params: &[req("list"), opt("field")], doc: "maximum number or numeric `field`" },
    Spec { name: "Round", params: &[req("number"), opt("decimals")], doc: "round to 0..6 decimals (default 0)" },
    Spec { name: "Pct", params: &[req("part"), req("total"), opt("decimals")], doc: "formatted percentage (e.g. \"66.7%\", or \"0%\" when total is 0)" },
    Spec { name: "Money", params: &[req("amount"), opt("currency")], doc: "formatted currency (e.g. \"$1,234.50\", default currency USD)" },
    Spec { name: "Compact", params: &[req("number")], doc: "compact number (\"1.2k\", \"3.4M\")" },
    Spec { name: "Join", params: &[req("list"), opt("sep")], doc: "join list items as text (default sep \", \")" },
];

/// Every action (allowed on `Button`).
pub const ACTIONS: &[Spec] = &[
    Spec { name: "ToAssistant", params: &[req("message")], doc: "sends `message` as the user's next message (locks card with Change unlock)" },
    Spec { name: "OpenUrl", params: &[req("url")], doc: "opens an http:// or https:// URL" },
    Spec { name: "Copy", params: &[req("text")], doc: "copies `text` to the clipboard" },
];

/// Unsupported OpenUI constructs with targeted diagnostics.
pub(crate) const DROPPED: &[(&str, &str)] = &[
    ("@shared", "@shared cross-card shared state is not supported: use card-scoped $var"),
    ("Set", "@Set is not supported yet: use Choice/Button/Form actions"),
    ("Run", "@Run is not supported: use @ToAssistant to ask for work"),
    ("Query", "Query is not supported: put the data in the program"),
    ("Mutation", "Mutation is not supported: use @ToAssistant to ask for a change"),
];

/// When a reply earns a visual block and when it stays prose.
const TRIGGERS: &str = r#"Loom draws two kinds of visual block in a Markdown reply: `openui` views and `mermaid` diagrams. Emit one when the reply has a shape below. Otherwise write plain Markdown.

| Reply shape | Use | Stay in prose when |
|---|---|---|
| Status rollup or catch-up of 3+ items | openui: Card + Metrics + compact Table | it repeats live thread states or asks that Loom already shows |
| Comparing 2+ options on 2+ criteria | openui: Notice + Table, detail in Disclosure | a decision card already asks (add no Choice) |
| Release, gate or check scorecard | openui: Card + Metrics + Steps | only 1–2 checks ran |
| Counts, sizes or timings to rank | openui: BarList or ShareBar (up to 8), DataTable (8+ rows) | there are fewer than 3 numbers |
| 2+ settings to confirm before an action | openui: Form + Submit(confirm:) | it is one yes/no question |
| 3+ parts with connections, or a state machine or handoff | mermaid | it is a linear sequence (write A → B → C) |

Keep prose for short answers (1–3 sentences), routine progress, root causes and code changes. Use at most 1–2 visual blocks per reply, openui and mermaid together. In a reply, use `Table` instead of a Markdown table and `mermaid` instead of ASCII box art. Any openui parse error falls back to plain code, so keep your prose answer complete.

Mermaid: Loom renders a ```mermaid fence natively. Use `flowchart LR` or `flowchart TD` for architecture and data flow, `sequenceDiagram` for turn handoffs, `stateDiagram-v2` for lifecycles. Keep it to 10 nodes or fewer with short labels. An unsupported diagram shows as plain code.

"#;

/// Two complete views agents can copy: a rollup and a `$var` form.
const RECIPES: &str = r#"Rollup recipe:

```openui
root = Card([kpis, tbl], title: "Release 2.4", badge: "Ready")
kpis = Metrics([{label: "Checks", value: "12/12", tone: "success"}, {label: "Review cost", value: @Money(@Sum(lines, "usd")), tone: "neutral"}])
lines = [{item: "CI", usd: 12.5}, {item: "Review", usd: 30}]
tbl = Table(["Change", "Where", "Default"], [["Auto fix toggle", "Settings", "Off"], ["Scoped rerun", "artifacts.rs", "On"]], compact: true)
```

Form recipe (`$name` in a Submit message is replaced by the field's value):

```openui
$tag = "v2.4.0"
$channel = "stable"
$dry_run = false
root = Card([form], title: "Configure release")
form = Form([Input("Release tag", bind: $tag, required: true), Segmented("Channel", ["stable", "beta"], bind: $channel), Toggle("Dry run only", bind: $dry_run), Submit("Run release", message: "Run release $tag on $channel, dry run: $dry_run", variant: "contrast", confirm: "Starts the release build.")])
```

"#;

/// Family headings, each placed before its first component in [`COMPONENTS`].
const FAMILIES: &[(&str, &str)] = &[("Card", "Layout and text"), ("Metrics", "Data and tables"), ("Checklist", "Checks and progress"), ("BarChart", "Charts"), ("Tabs", "Disclosure, steps and actions"), ("Form", "Forms")];

/// Static prompt reference: when to draw, recipes, then the parts generated directly from
/// [`COMPONENTS`], [`BUILTINS`], and [`ACTIONS`] so agent instructions and parser rules never drift.
pub fn prompt_section() -> String {
    let mut out = String::with_capacity(8_500);
    out.push_str(TRIGGERS);
    out.push_str(RECIPES);
    out.push_str(
        "Syntax: `name = expr` per line. Loom draws `root`, and you can reference names before defining them. Card-scoped state defaults use `$var = value` and bind to form controls via `bind: $var`. Expressions support literals, `[lists]`, `{key: val}`, `a.field`, `a[i]`, pure math/logic (`+ - * / == != < <= > >= && || ! cond ? a : b`), `Component(...)`, and `@Name(...)`. Pass positional or named args (`title: \"…\"`). Comments start with `#` or `//`.\n\n",
    );
    out.push_str("Components (unknown names fail the block):\n");
    for c in COMPONENTS {
        if let Some((_, family)) = FAMILIES.iter().find(|(first, _)| *first == c.name) {
            out.push_str(&format!("{family}:\n"));
        }
        out.push_str(&format!("- {}: {}\n", c.signature(false), c.doc));
    }
    out.push_str("\nBuilt-ins (exact Loom math/formatting):\n");
    for b in BUILTINS {
        out.push_str(&format!("- {}: {}\n", b.signature(true), b.doc));
    }
    out.push_str("\nActions (on Button, nothing runs until pressed):\n");
    for a in ACTIONS {
        out.push_str(&format!("- {}: {}\n", a.signature(true), a.doc));
    }
    out.push_str(&format!(
        "\nNot supported: @shared, @Set, @Run, Query, Mutation, password inputs. Limits: {} KB, {} statements, {} depth, {} table cells.\n",
        MAX_SOURCE_BYTES / 1024,
        MAX_STATEMENTS,
        MAX_DEPTH,
        MAX_TABLE_CELLS,
    ));
    out
}
