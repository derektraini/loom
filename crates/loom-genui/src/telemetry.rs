//! Pure, zero-dependency per-turn GenUI telemetry extraction.
//!
//! Scans a Markdown reply for ```` ```openui ```` and ```` ```mermaid ```` fences, counts parse
//! fallbacks and component family mix, and never retains prompt or reply text.

use std::collections::BTreeMap;

/// Structured per-turn GenUI render-health metrics derived from a Markdown reply.
/// Contains only counts, booleans, and static family names — never prompt or reply text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplyTelemetry {
    pub visual_emitted: bool,
    pub prose_only: bool,
    pub openui_blocks: u32,
    pub openui_errors: u32,
    pub mermaid_blocks: u32,
    pub mermaid_errors: u32,
    pub fallback_count: u32,
    pub markdown_tables: u32,
    pub families: BTreeMap<&'static str, u32>,
}

/// Map an OpenUI component name from [`crate::COMPONENTS`] to its high-level family.
pub fn component_family(name: &str) -> &'static str {
    match name {
        "Card" | "Stack" | "Row" | "Heading" | "Text" | "Badge" | "Notice" => "layout",
        "Metrics" | "Metric" | "KeyValue" | "Progress" | "Ring" | "Sparkline" => "metrics",
        "BarChart" | "BarList" | "LineChart" | "AreaChart" | "ShareBar" | "DonutChart" => "charts",
        "Table" | "DataTable" => "tables",
        "Checklist" | "Steps" => "status",
        "Tabs" | "Disclosure" | "Choice" | "Suggestions" | "Button" => "interactive",
        "Form" | "Submit" | "Input" | "TextArea" | "Select" | "Segmented" | "Radio" | "Toggle"
        | "Checkbox" | "Stepper" | "Slider" => "forms",
        _ => "other",
    }
}

/// Supported Mermaid diagram header keywords matching the 17 diagram families rendered natively
/// by `rune-mermaid` (unsupported types like `kanban`, `packet-beta`, `architecture-beta`,
/// `radar-beta`, and `zenuml` fall back to plain code in `rune-mermaid`).
const MERMAID_HEADERS: &[&str] = &[
    "flowchart",
    "graph",
    "sequenceDiagram",
    "stateDiagram",
    "stateDiagram-v2",
    "classDiagram",
    "erDiagram",
    "gantt",
    "pie",
    "gitGraph",
    "mindmap",
    "timeline",
    "journey",
    "quadrantChart",
    "requirementDiagram",
    "C4Context",
    "C4Container",
    "C4Component",
    "C4Dynamic",
    "C4Deployment",
    "sankey-beta",
    "xychart-beta",
    "block-beta",
];

/// Lightweight structural heuristic for whether a ```` ```mermaid ```` fence matches one of
/// `rune-mermaid`'s 17 supported diagram headers and has at least one non-comment body line
/// (skipping blank lines, `%%` comments, and optional `---` frontmatter).
///
/// Limitation: `loom-genui` is zero-dependency and does not invoke `rune-mermaid`, so a valid
/// header whose body contains only unrecognized statements (which `rune-mermaid` rejects with
/// `NoItems` and falls back to plain code) is not detected here.
pub fn is_valid_mermaid_block(src: &str) -> bool {
    let mut in_frontmatter = false;
    let mut saw_header = false;
    for raw in src.lines() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t == "---" {
            in_frontmatter = !in_frontmatter;
            continue;
        }
        if in_frontmatter || t.starts_with("%%") {
            continue;
        }
        if !saw_header {
            let first = t.split_whitespace().next().unwrap_or("");
            if !MERMAID_HEADERS.contains(&first) {
                return false;
            }
            saw_header = true;
        } else {
            return true;
        }
    }
    false
}

/// The fence character, its length and the info string of a CommonMark code-fence line.
pub(crate) fn parse_fence(line: &str) -> Option<(char, usize, String)> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = t.chars().take_while(|c| *c == ch).count();
    let info = t[n..].trim();
    (n >= 3 && !(ch == '`' && info.contains('`'))).then(|| (ch, n, info.to_owned()))
}

fn is_markdown_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|')
        && t.contains("---")
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// Inspect a finalized Markdown reply and compute structured GenUI health metrics.
pub fn inspect_reply(markdown: &str) -> ReplyTelemetry {
    let mut out = ReplyTelemetry::default();
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        let Some((ch, n, info)) = parse_fence(line) else {
            if is_markdown_table_sep(line) {
                out.markdown_tables = out.markdown_tables.saturating_add(1);
            }
            continue;
        };
        let mut body = Vec::new();
        for l in lines.by_ref() {
            if parse_fence(l).is_some_and(|(c, m, rest)| c == ch && m >= n && rest.is_empty()) {
                break;
            }
            body.push(l);
        }
        let lang = info.split_whitespace().next().unwrap_or("");
        if lang.eq_ignore_ascii_case("openui") {
            out.openui_blocks = out.openui_blocks.saturating_add(1);
            match crate::parse(&body.join("\n"), false) {
                Ok(doc) => {
                    for node in doc.nodes() {
                        *out.families.entry(component_family(node.name())).or_insert(0) += 1;
                    }
                }
                Err(_) => out.openui_errors = out.openui_errors.saturating_add(1),
            }
        } else if lang.eq_ignore_ascii_case("mermaid") {
            out.mermaid_blocks = out.mermaid_blocks.saturating_add(1);
            if !is_valid_mermaid_block(&body.join("\n")) {
                out.mermaid_errors = out.mermaid_errors.saturating_add(1);
            }
        }
    }
    out.fallback_count = out.openui_errors.saturating_add(out.mermaid_errors);
    out.visual_emitted = out.openui_blocks > 0 || out.mermaid_blocks > 0;
    out.prose_only = !out.visual_emitted;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_component_maps_to_a_known_family() {
        for spec in crate::COMPONENTS {
            assert_ne!(
                component_family(spec.name),
                "other",
                "component {} missing from component_family",
                spec.name
            );
        }
    }

    #[test]
    fn prose_only_reply_marks_restraint() {
        let m = inspect_reply("All 12 unit tests passed. Nothing else to do.");
        assert!(!m.visual_emitted);
        assert!(m.prose_only);
        assert_eq!((m.openui_blocks, m.mermaid_blocks, m.fallback_count, m.markdown_tables), (0, 0, 0, 0));
        assert!(m.families.is_empty());
    }

    #[test]
    fn openui_and_mermaid_mix_counts_families_and_fallbacks() {
        let md = "\
Summary below.

```openui
root = Card([tbl, act], title: \"Plans\")
tbl = Table([\"Plan\", \"USD\"], [[\"Basic\", 5], [\"Pro\", 20]])
act = Row([Button(\"Pick\", @ToAssistant(\"Pick Basic\"))])
```

```openui
root = UnknownWidget(\"bad\")
```

```mermaid
%% comment
flowchart LR
    Hub --> Worker
```

```mermaid
not_a_real_diagram ???
```

| A | B |
|---|---|
| 1 | 2 |
";
        let m = inspect_reply(md);
        assert!(m.visual_emitted);
        assert!(!m.prose_only);
        assert_eq!(m.openui_blocks, 2);
        assert_eq!(m.openui_errors, 1);
        assert_eq!(m.mermaid_blocks, 2);
        assert_eq!(m.mermaid_errors, 1);
        assert_eq!(m.fallback_count, 2);
        assert_eq!(m.markdown_tables, 1);
        assert_eq!(m.families.get("layout").copied(), Some(2)); // Card + Row
        assert_eq!(m.families.get("tables").copied(), Some(1)); // Table
        assert_eq!(m.families.get("interactive").copied(), Some(1)); // Button
    }

    #[test]
    fn mermaid_rejects_unsupported_types_and_empty_bodies() {
        assert!(!is_valid_mermaid_block("flowchart LR\n  %% comment only\n"));
        assert!(!is_valid_mermaid_block("kanban\n  Todo\n"));
        assert!(!is_valid_mermaid_block("zenuml\n  A->B: hi\n"));
        assert!(!is_valid_mermaid_block("packet-beta\n  0-7: Header\n"));
        assert!(is_valid_mermaid_block("---\ntitle: Flow\n---\nflowchart LR\n  A --> B\n"));
    }
}
