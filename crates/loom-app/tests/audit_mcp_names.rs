//! hill-climb loom-daily audit (score 3): tool runs from the user's MCP servers read well.
//! Spec: Claude Code names MCP tools `mcp__<server>__<tool>`. The thread's tool rows, the queue's
//! "<tool> wants permission" card, the thread's permission card and the live action line never
//! show the bare `mcp__server__tool` form, and they still say which server (two servers' tools
//! with one name stay apart). Typical server names: notion, linear, slack, code-search, xcode.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use rune::{App, Env, Runtime};

#[cfg(test)]
fn boot(scene: &str, edit: impl FnOnce(&mut UiState) + 'static) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            edit(&mut s);
            s
        })
        .headless_runtime((1280.0, 690.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn text_under(rt: &Runtime<UiState>, key: &str) -> String {
    let needle = format!("/{key}");
    rt.elements().iter().filter(|e| e.key.as_deref() == Some(key) || e.path.ends_with(&needle) || e.path.contains(&format!("{needle}/"))).filter_map(|e| e.text.clone().or(e.label.clone())).collect::<Vec<_>>().join("\n")
}

fn screen(rt: &Runtime<UiState>) -> String {
    rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
fn mcp_permission(s: &mut UiState) {
    let v = s.view_mut().expect("current project view");
    for items in v.transcripts.values_mut() {
        for i in items.iter_mut().filter_map(|i| {
            if let loom_core::model::Item::Permission(p) = &mut i.body && p.status == loom_core::model::ReqStatus::Open {
                Some(p)
            } else {
                None
            }
        }) {
            i.tool = "mcp__xcode__BuildProject".into();
            i.detail = "Build the Loom scheme for macOS".into();
        }
    }
}

fn readable(what: &str, shown: &str, server: &str, tool: &str) {
    assert!(!shown.contains("mcp__"), "{what} shows the raw MCP name:\n{shown}");
    assert!(shown.contains(server) && shown.contains(tool), "{what} must name the server {server:?} and the tool {tool:?}:\n{shown}");
}

#[test]
fn the_queue_permission_card_names_an_mcp_tool_readably() {
    let rt = boot("permission", |s| { mcp_permission(s); s.open_thread = None; });
    let card = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("needs-ask:")).expect("an ask card");
    readable("the queue's permission card", &text_under(&rt, &card), "xcode", "BuildProject");
}

#[test]
fn the_thread_permission_card_names_an_mcp_tool_readably() {
    let rt = boot("permission", mcp_permission);
    let n = rt.state.view().unwrap().transcripts["t-0002"].iter().find(|i| i.permission().is_some_and(|p| p.status == loom_core::model::ReqStatus::Open)).unwrap().n;
    readable("the thread's permission card", &text_under(&rt, &format!("item:{n}")), "xcode", "BuildProject");
}

#[cfg(test)]
fn mcp_run(tools: &'static [(&'static str, &'static str)]) -> impl FnOnce(&mut UiState) {
    move |s: &mut UiState| {
        let v = s.view_mut().expect("current project view");
        let items = v.transcripts.get_mut("t-0001").expect("t-0001 transcript");
        let mut calls = items.iter_mut().filter_map(|i| {
            if let loom_core::model::Item::Tool(c) = &mut i.body { Some(c) } else { None }
        });
        for (name, detail) in tools {
            let it = calls.next().expect("tool call slot in fixture");
            it.tool = (*name).into();
            it.detail = (*detail).into();
        }
        // Leave only the MCP calls in the first run.
        let first_mcp = items.iter().position(|i| matches!(i.body, loom_core::model::Item::Tool(_))).expect("first MCP tool call");
        let keep = tools.len();
        let mut seen = 0;
        items.retain(|i| {
            if !matches!(i.body, loom_core::model::Item::Tool(_)) {
                return true;
            }
            seen += 1;
            seen <= keep
        });
        let n = items[first_mcp].n;
        s.tool_runs_open.insert(format!("t-0001:{n}"));
    }
}

#[test]
fn the_thread_tool_rows_name_mcp_tools_readably() {
    let rt = boot("thread-tool-runs", mcp_run(&[("mcp__linear__search_issues", "crash in Foo"), ("mcp__code-search__search_code", "fn pin(")]));
    let shown = screen(&rt);
    assert!(!shown.contains("mcp__"), "the tool rows show raw MCP names:\n{shown}");
    for (server, tool) in [("linear", "search_issues"), ("code-search", "search_code")] {
        assert!(shown.contains(server) && shown.contains(tool), "the tool rows must name {server:?} and {tool:?}:\n{shown}");
    }
}

#[test]
fn two_servers_tools_with_one_name_stay_apart() {
    let rt = boot("thread-tool-runs", mcp_run(&[("mcp__slack__search", "release notes"), ("mcp__notion__search", "release notes")]));
    // The folded summary line alone must tell them apart.
    let first = rt.state.view().unwrap().transcripts["t-0001"].iter().find(|i| matches!(i.body, loom_core::model::Item::Tool(_))).unwrap().n;
    let line = text_under(&rt, &format!("run:{first}:text"));
    assert!(line.contains("slack") && line.contains("notion"), "the run summary merges slack and notion: {line:?}");
}

#[test]
fn an_mcp_tool_row_shows_its_input_as_words_not_json() {
    // Derek's real threads store MCP inputs as JSON (`{"command":"cargo test ..."}` for
    // mcp__rex-mcp__run): the row shows the one argument that says what the call does.
    let rt = boot("thread-tool-runs", mcp_run(&[("mcp__rex-mcp__run", r#"{"command":"cargo test -p loom-app --test ui_flows","timeout":600}"#), ("mcp__cua-driver__list_windows", r#"{"app":"Loom"}"#)]));
    let shown = screen(&rt);
    assert!(shown.contains("cargo test -p loom-app --test ui_flows"), "the command is not shown:\n{shown}");
    assert!(!shown.contains("{\"command\"") && !shown.contains("{\"app\""), "raw JSON input in the tool rows:\n{shown}");
}

#[test]
fn a_plugin_mcp_server_reads_as_its_name() {
    // Claude Code names a plugin's MCP server `plugin_<plugin>_<server>` (Derek's real threads use
    // mcp__plugin_atlas_atlas__take_screenshot): the card names the server, not the prefix.
    let rt = boot("permission", |s| {
        s.open_thread = None;
        let v = s.view_mut().unwrap();
        for items in v.transcripts.values_mut() {
            for i in items.iter_mut().filter_map(|i| {
                if let loom_core::model::Item::Permission(p) = &mut i.body && p.status == loom_core::model::ReqStatus::Open {
                    Some(p)
                } else {
                    None
                }
            }) {
                i.tool = "mcp__plugin_atlas_atlas__take_screenshot".into();
            }
        }
    });
    let card = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("needs-ask:")).expect("an ask card");
    let shown = text_under(&rt, &card);
    readable("the queue's permission card", &shown, "atlas", "take_screenshot");
    assert!(!shown.contains("plugin_") && !shown.contains("atlas_atlas"), "the plugin prefix shows: {shown}");
}

#[test]
fn the_live_action_line_has_no_raw_mcp_name() {
    let using = loom_core::activity::tool_phrase("mcp__cua-driver__click", &serde_json::json!({"x": 10, "y": 20}));
    assert!(!using.contains("mcp__") && using.contains("cua-driver") && using.contains("click"), "{using}");
    let asks = loom_core::activity::permission_phrase("mcp__xcode__BuildProject");
    assert!(!asks.contains("mcp__") && asks.contains("xcode") && asks.contains("BuildProject"), "{asks}");
}
