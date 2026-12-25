//! `tear-pbt` property-based tests for `loom-genui`: panic-freedom, DoS caps (`MAX_DEPTH`,
//! `MAX_TABLE_CELLS`, `MAX_WORK`, `MAX_STRING_BYTES`), expression evaluation, and URL allowlist.

use loom_genui::{
    Action, MAX_DEPTH, MAX_STRING_BYTES, MAX_TABLE_CELLS, MAX_WORK, Node, parse,
    split_blocks,
};
use tear_pbt::prelude::*;
use tear_pbt::r#gen as g;

const FRAGMENTS: &[&str] = &[
    "root = ",
    "a = ",
    "b = ",
    "Card([",
    "Stack([",
    "Row([",
    "Text(\"",
    "Heading(\"",
    "Badge(\"",
    "Notice(\"",
    "Metrics([",
    "BarChart([",
    "LineChart([\"a\",\"b\"], [1,2])",
    "Tabs([{label: \"T\", content: Text(\"x\")}])",
    "Disclosure(\"D\", Text(\"x\"))",
    "Choice([\"Yes\", \"No\"])",
    "Suggestions([\"Next\"])",
    "Table([\"A\",\"B\"], [",
    "DataTable([\"A\",\"B\"], [",
    "Button(\"go\", @ToAssistant(\"hi\"))",
    "Button(\"cp\", @Copy(\"abc\"))",
    "Button(\"url\", @OpenUrl(\"https://example.com\"))",
    "Button(\"bad\", @OpenUrl(\"javascript:alert(1)\"))",
    "@Count([1,2])",
    "@Sum([1,2])",
    "@Avg([1,2])",
    "@Min([1,2])",
    "@Max([1,2])",
    "@Pct(1, 2, 1)",
    "@Money(12.5)",
    "@Compact(12000)",
    "@Join([\"a\",\"b\"], \",\")",
    "@Round(1.5, 1)",
    " + ",
    " - ",
    " * ",
    " / ",
    " ? ",
    " : ",
    " && ",
    " || ",
    " == ",
    "a",
    "b",
    "root",
    "\"x\"",
    "123",
    "0",
    "true",
    "null",
    "])",
    "], title: \"t\")",
    "\")",
    ", ",
    "\n",
    "# comment\n",
    "```openui\n",
    "```\n",
    "{label: \"k\", checked: true}",
];

fn arb_openui_fragment() -> Gen<String> {
    let token = g::constant_from(FRAGMENTS.to_vec());
    g::one_of(vec![
        g::string().max_len(256),
        g::vec(token, 0..=40).map(|parts| parts.concat()),
    ])
}

#[derive(Clone, Debug, Arbitrary)]
struct FuzzCase {
    #[arbitrary(with = arb_openui_fragment())]
    source: String,
    streaming: bool,
}

#[tear_pbt::test(runs = 300)]
fn arbitrary_input_never_panics_and_obeys_all_caps(case: FuzzCase) {
    let (blocks, _prose) = split_blocks(&case.source);
    for b in &blocks {
        let _ = parse(b, case.streaming);
    }

    let res = parse(&case.source, case.streaming);
    if let Ok(doc) = res {
        let depth = doc.max_depth();
        prop_assert!(depth <= MAX_DEPTH, "depth {depth} exceeded MAX_DEPTH ({MAX_DEPTH})");

        let cells = doc.table_cells();
        prop_assert!(cells <= MAX_TABLE_CELLS, "table cells {cells} exceeded MAX_TABLE_CELLS ({MAX_TABLE_CELLS})");

        let nodes = doc.nodes();
        prop_assert!(nodes.len() <= MAX_WORK, "node count {} exceeded MAX_WORK ({MAX_WORK})", nodes.len());

        for n in nodes {
            if let Node::Button { action: Action::OpenUrl(url), .. } = n {
                let lower = url.to_ascii_lowercase();
                prop_assert!(lower.starts_with("http://") || lower.starts_with("https://"), "non-http URL accepted: {url:?}");
                prop_assert!(!url.chars().any(|c| c.is_whitespace() || c.is_control()), "unsafe chars in URL: {url:?}");
            }
            if let Node::Text { text, .. } = n {
                prop_assert!(text.len() <= MAX_STRING_BYTES, "text exceeded MAX_STRING_BYTES: {}", text.len());
            }
        }
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct CapCase {
    #[arbitrary(with = g::usize_range(1..=(MAX_DEPTH + 4)))]
    depth: usize,
    via_refs: bool,
    #[arbitrary(with = g::usize_range(1..=25))]
    cols: usize,
    #[arbitrary(with = g::usize_range(0..=30))]
    rows: usize,
}

#[tear_pbt::test(runs = 150)]
fn nesting_depth_and_table_cell_caps_are_exact(case: CapCase) {
    let mut src = String::new();
    if case.via_refs {
        for d in 0..case.depth {
            let name = if d == 0 { "root".to_owned() } else { format!("n{d}") };
            if d + 1 == case.depth {
                src.push_str(&format!("{name} = Text(\"leaf\")\n"));
            } else {
                src.push_str(&format!("{name} = Stack([n{}])\n", d + 1));
            }
        }
    } else {
        src.push_str("root = ");
        for _ in 1..case.depth {
            src.push_str("Stack([");
        }
        src.push_str("Text(\"leaf\")");
        for _ in 1..case.depth {
            src.push_str("])");
        }
    }
    let res = parse(&src, false);
    if case.depth <= MAX_DEPTH {
        let doc = res.unwrap_or_else(|e| panic!("depth {} should parse: {e}", case.depth));
        prop_assert_eq!(doc.max_depth(), case.depth);
    } else {
        prop_assert!(res.is_err(), "depth {} > MAX_DEPTH must fail", case.depth);
    }

    let cols = (0..case.cols).map(|i| format!("\"c{i}\"")).collect::<Vec<_>>().join(", ");
    let one_row = format!("[{}]", (0..case.cols).map(|_| "1").collect::<Vec<_>>().join(", "));
    let rows = (0..case.rows).map(|_| one_row.as_str()).collect::<Vec<_>>().join(", ");
    let table_src = format!("root = Table([{cols}], [{rows}])");
    let tres = parse(&table_src, false);
    let cells = case.cols * case.rows.max(1);
    if cells <= MAX_TABLE_CELLS {
        let doc = tres.unwrap_or_else(|e| panic!("cells {cells} should parse: {e}"));
        prop_assert_eq!(doc.table_cells(), cells);
    } else {
        prop_assert!(tres.is_err(), "cells {cells} > MAX_TABLE_CELLS must fail");
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct DagCase {
    #[arbitrary(with = g::usize_range(1..=14))]
    levels: usize,
    #[arbitrary(with = g::usize_range(2..=4))]
    fanout: usize,
}

#[tear_pbt::test(runs = 200)]
fn exponential_reference_dag_hits_max_work(case: DagCase) {
    let mut src = String::new();
    for i in 0..case.levels {
        let kids = vec![format!("d{}", i + 1); case.fanout].join(", ");
        src.push_str(&format!("d{i} = Stack([{kids}])\n"));
    }
    src.push_str(&format!("d{} = Text(\"x\")\nroot = d0\n", case.levels));
    let res = parse(&src, false);
    if case.fanout.saturating_pow(case.levels as u32) > MAX_WORK {
        prop_assert!(res.is_err(), "exponential DAG ({}^{} leaves) must hit MAX_WORK", case.fanout, case.levels);
    } else if let Ok(doc) = res {
        prop_assert!(doc.nodes().len() <= MAX_WORK);
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct StringBombCase {
    #[arbitrary(with = g::usize_range(1..=20))]
    doublings: usize,
}

#[tear_pbt::test(runs = 40)]
fn string_doubling_via_refs_never_exceeds_max_string_bytes(case: StringBombCase) {
    let mut src = String::from("s0 = \"0123456789abcdef\"\n");
    for i in 1..=case.doublings {
        src.push_str(&format!("s{i} = s{} + s{}\n", i - 1, i - 1));
    }
    src.push_str(&format!("root = Text(s{})\n", case.doublings));
    let expected_len = 16usize.saturating_mul(1usize.checked_shl(case.doublings as u32).unwrap_or(usize::MAX));
    let res = parse(&src, false);
    if expected_len <= MAX_STRING_BYTES && case.doublings <= 10 {
        prop_assert!(res.is_ok(), "doublings {} (len {expected_len}) failed unexpectedly: {:?}", case.doublings, res.err());
    } else if expected_len > MAX_STRING_BYTES {
        prop_assert!(res.is_err(), "doublings {} (len {expected_len}) exceeded MAX_STRING_BYTES and must fail", case.doublings);
    }
}
