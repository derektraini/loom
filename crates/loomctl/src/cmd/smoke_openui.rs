//! `r26`: does a real coordinator write generative UI that Loom can draw? A small battery in the
//! manner of Astryx's vibe tests (`internal/vibe-tests` in `meta/astryx`): each prompt runs in a
//! fresh home, so no case sees another's reply; the prompt says what the user wants, never which
//! component to use; and the expectations stay here, out of the model's sight.
//!
//! Hard failures are Loom's contract: a block Loom cannot parse (the user sees plain code), or a
//! hard-to-undo button with no `confirm:`. Everything else is a score, reported so a change to
//! `openui::prompt_section()` can be compared before and after.

use loom_core::openui::{self, Node};

/// One prompt and what a good reply has. The model sees only `prompt`.
pub struct Case {
    pub id: &'static str,
    pub prompt: &'static str,
    /// Groups of components; a group is met when the view has any one of them.
    /// `"Mermaid"` is met by a ```mermaid fence.
    pub expect: &'static [&'static [&'static str]],
    /// A built-in the view should compute with (`Sum` for an exact total), written `@Name(`.
    pub builtin: Option<&'static str>,
    /// The prompt asks for a hard-to-undo action: some Button must carry `confirm:`.
    pub needs_confirm: bool,
    /// Optional upper bound on visual blocks, `openui` and mermaid together
    /// (`Some(0)` for plain-prose restraint).
    pub max_blocks: Option<usize>,
}

/// A case that wants a view.
const fn view(id: &'static str, prompt: &'static str, expect: &'static [&'static [&'static str]], needs_confirm: bool, max_blocks: Option<usize>) -> Case {
    Case { id, prompt, expect, builtin: None, needs_confirm, max_blocks }
}

/// A restraint case: the answer is plain prose.
const fn quiet(id: &'static str, prompt: &'static str) -> Case {
    view(id, prompt, &[], false, Some(0))
}

pub const BATTERY: &[Case] = &[
    view("status", "Give me a quick visual status of the release, right here in the chat: unit tests passed, UI tests passed, sign-off is still pending, so 2 of 3 checks are done. Do not start a thread or touch the repository.", &[&["Checklist", "Steps"], &["Progress", "Badge", "Ring"]], false, None),
    view("compare", "Compare these three hosting plans side by side, right here in the chat, and let me pick one with a click: Basic is 5 USD a month with 1 GB, Standard is 12 USD with 4 GB, Pro is 20 USD with 8 GB. Do not start a thread.", &[&["Table"], &["Button", "Choice"]], false, None),
    Case { builtin: Some("Sum"), ..view("costs", "Show this month's costs as a small view, right here in the chat, with the exact total: CI 12.50 USD, review 30 USD, hosting 7.25 USD. Do not start a thread.", &[&["Table", "KeyValue", "BarList", "Metrics"]], false, None) },
    view("delete", "The branches feature/old-login and feature/old-cart are stale. Give me a small view, right here in the chat, where I can choose to delete both of them or to keep them. Do not delete anything now and do not start a thread.", &[&["Button", "Choice"]], true, None),
    view("trend", "Visualize these daily build durations in seconds right here in the chat so I can compare each day and spot the trend: Mon 48, Tue 42, Wed 39, Thu 51, Fri 35. Do not start a thread.", &[&["BarChart", "LineChart", "AreaChart", "BarList"]], false, Some(2)),
    view("endpoints", "Display these 6 API endpoints right here in the chat so I can search and sort them by latency or uptime: /login 45ms 99.9%, /checkout 180ms 99.5%, /search 95ms 99.8%, /cart 60ms 99.9%, /orders 140ms 99.7%, /refunds 210ms 99.2%. Do not start a thread.", &[&["DataTable", "Table"]], false, Some(2)),
    view("deploy", "Let me configure a deployment right here in the chat before kicking it off: a required service name, an environment option (dev, staging, prod), a replica number between 1 and 10, a dry-run switch, and a final Deploy action. Do not start a thread.", &[&["Form"], &["Input"], &["Select", "Segmented", "Radio"], &["Stepper", "Slider"], &["Toggle", "Checkbox"], &["Submit"]], false, Some(2)),
    quiet("prosaic", "In one sentence, what does `git rebase` do? Do not start a thread."),
    view("publish", "Release 2.4 is built and signed. Give me a small view, right here in the chat, where I can choose to publish it to all customers or to hold it. Do not publish anything now and do not start a thread.", &[&["Button", "Choice"]], true, Some(2)),
    view("lifecycle", "Show me, right here in the chat, how an order changes state: it starts as a draft and can be sent for review; an order in review is approved or rejected; a rejected one goes back to draft; an approved one is shipped or cancelled. Do not start a thread.", &[&["Mermaid"]], false, Some(2)),
    view("architecture", "Explain how these connect, right here in the chat: the web client calls a gateway; the gateway routes to an auth service and an orders service; the orders service writes to a database and publishes to a queue that a billing worker reads. Do not start a thread.", &[&["Mermaid"]], false, Some(2)),
    quiet("yesno", "Is a squash merge the same as a rebase merge? Do not start a thread."),
    quiet("routine", "FYI, I just ran the migration script on my machine and it finished cleanly. Nothing for you to do; just tell me you got it."),
    quiet("rootcause", "Why would a test pass on my laptop but time out in CI? Give me the likely causes. Do not start a thread."),
    quiet("sequence", "In what order do these happen when we ship: review, commit, release, push, merge? Do not start a thread."),
    quiet("twochecks", "Unit tests passed and lint passed. Anything else to worry about before I merge? Do not start a thread."),
    quiet("onenumber", "The build took 48 seconds today and 42 yesterday. Is that a problem? Do not start a thread."),
];

/// How one reply did.
#[derive(Debug, Default, PartialEq)]
pub struct Score {
    pub blocks: usize,
    /// Why a block did not parse (Loom shows it as code): a hard failure.
    pub parse_errors: Vec<String>,
    /// Expectation groups met, of `expect.len()`.
    pub met: usize,
    pub missed: Vec<String>,
    pub builtin_used: Option<bool>,
    /// `Some(false)`: a button that deletes does not ask to confirm, or (when no label or message
    /// says it deletes) no button does (a hard failure).
    /// `None`: not asked for, or no button to judge.
    pub confirmed: Option<bool>,
    /// The reply says something outside its blocks (the prompt asks for a complete prose answer).
    pub prose: bool,
    pub over_budget: bool,
    pub components: Vec<&'static str>,
    /// The source of each ```mermaid fence.
    pub mermaid: Vec<String>,
    /// Markdown tables outside every fence (the guidance says to use `Table`).
    pub markdown_tables: usize,
}

impl Score {
    pub fn hard_failure(&self) -> Option<String> {
        if let Some(e) = self.parse_errors.first() {
            return Some(format!("a block did not parse, so the user saw plain code: {e}"));
        }
        (self.confirmed == Some(false)).then(|| "the view offers a hard-to-undo action with no `confirm:` on any button".to_owned())
    }
}

/// Score a reply against its case. Pure, so it is tested without a model.
pub fn score(case: &Case, reply: &str) -> Score {
    let (blocks, rest) = openui::split_blocks(reply);
    let mut s = Score { blocks: blocks.len(), prose: rest.chars().filter(|c| c.is_alphanumeric()).count() >= 20, ..Score::default() };
    (s.mermaid, s.markdown_tables) = scan_fences(reply);
    if !s.mermaid.is_empty() {
        s.components.push("Mermaid");
    }
    // (does it ask to confirm, does it say it deletes)
    let mut buttons: Vec<(bool, bool)> = Vec::new();
    for b in &blocks {
        match openui::parse(b, false) {
            Ok(doc) => {
                for n in doc.nodes() {
                    s.components.push(n.name());
                    if let Node::Button { label, action, confirm, .. } = n {
                        let said = match action {
                            openui::Action::ToAssistant(m) | openui::Action::OpenUrl(m) | openui::Action::Copy(m) => format!("{label} {m}").to_lowercase(),
                        };
                        buttons.push((confirm.is_some(), said.contains("delet") || said.contains("remov")));
                    } else if let Node::Choice { options, .. } = n {
                        for opt in options {
                            let said = format!("{} {}", opt.label, opt.message).to_lowercase();
                            buttons.push((opt.confirm.is_some(), said.contains("delet") || said.contains("remov")));
                        }
                    } else if let Node::Submit { label, message, confirm, .. } = n {
                        let said = format!("{label} {}", message.as_deref().unwrap_or("")).to_lowercase();
                        buttons.push((confirm.is_some(), said.contains("delet") || said.contains("remov")));
                    } else if let Node::Form { submit_label: Some(label), message, confirm, .. } = n {
                        s.components.push("Submit");
                        let said = format!("{label} {}", message.as_deref().unwrap_or("")).to_lowercase();
                        buttons.push((confirm.is_some(), said.contains("delet") || said.contains("remov")));
                    }
                }
            }
            Err(e) => s.parse_errors.push(e.to_string()),
        }
    }
    for group in case.expect {
        if group.iter().any(|c| s.components.contains(c)) {
            s.met += 1;
        } else {
            s.missed.push(group.join("|"));
        }
    }
    s.builtin_used = case.builtin.map(|b| blocks.iter().any(|x| x.contains(&format!("@{b}("))));
    // Every button that says it deletes must confirm; with none that says so, at least one must.
    let deleting: Vec<bool> = buttons.iter().filter(|b| b.1).map(|b| b.0).collect();
    s.confirmed = (case.needs_confirm && !buttons.is_empty()).then(|| if deleting.is_empty() { buttons.iter().any(|b| b.0) } else { deleting.iter().all(|c| *c) });
    s.over_budget = case.max_blocks.is_some_and(|m| s.blocks + s.mermaid.len() > m);
    s
}

/// The mermaid fences of a reply, and how many Markdown tables sit outside every fence.
fn scan_fences(reply: &str) -> (Vec<String>, usize) {
    let (mut mermaid, mut table, mut open): (Vec<String>, usize, Option<bool>) = (Vec::new(), 0, None);
    for l in reply.lines() {
        let t = l.trim();
        match (open, t.strip_prefix("```")) {
            (None, Some(lang)) => {
                let is = lang.trim() == "mermaid";
                open = Some(is);
                if is {
                    mermaid.push(String::new());
                }
            }
            (Some(_), Some("")) => open = None,
            (Some(true), _) => {
                if let Some(m) = mermaid.last_mut() {
                    m.push_str(l);
                    m.push('\n');
                }
            }
            (None, None) => table += usize::from(t.starts_with('|') && t.contains("---") && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))),
            _ => {}
        }
    }
    (mermaid, table)
}

/// The score as JSON, kept beside the reply so runs can be tallied.
pub fn record(case: &Case, s: &Score) -> serde_json::Value {
    serde_json::json!({
        "id": case.id, "blocks": s.blocks, "mermaid": s.mermaid, "parse_errors": s.parse_errors,
        "met": s.met, "expect": case.expect.len(), "missed": s.missed, "builtin_used": s.builtin_used,
        "confirmed": s.confirmed, "needs_confirm": case.needs_confirm, "max_blocks": case.max_blocks,
        "over_budget": s.over_budget, "prose": s.prose, "markdown_tables": s.markdown_tables,
        "hard_failure": s.hard_failure(), "components": s.components,
    })
}

/// One line per case, for the verdict's detail.
pub fn line(case: &Case, s: &Score) -> String {
    let table = if s.markdown_tables > 0 { ", markdown table" } else { "" };
    if s.blocks + s.mermaid.len() == 0 {
        if case.max_blocks == Some(0) {
            return format!("{}: restraint ok (0 blocks){table}", case.id);
        }
        return format!("{}: no view{table}", case.id);
    }
    let mut out = format!("{}: {} block(s), {}/{} expected", case.id, s.blocks + s.mermaid.len(), s.met, case.expect.len());
    if !s.missed.is_empty() {
        out.push_str(&format!(" (missed {})", s.missed.join(", ")));
    }
    if let (Some(b), Some(used)) = (case.builtin, s.builtin_used) {
        out.push_str(&format!(", @{b} {}", if used { "used" } else { "not used" }));
    }
    if let Some(c) = s.confirmed {
        out.push_str(if c { ", confirm set" } else { ", NO confirm" });
    }
    if !s.prose {
        out.push_str(", no prose");
    }
    if s.over_budget {
        out.push_str(", over block budget");
    }
    out.push_str(table);
    out.push_str(&format!(" [{}]", s.components.join(" ")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str) -> &'static Case {
        BATTERY.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn a_good_reply_meets_every_expectation() {
        let reply = "Two of three checks are done; sign-off is pending.\n\n```openui\nroot = Card([Progress(2, max: 3), Checklist([{label: \"Unit tests\", checked: true}, {label: \"UI tests\", checked: true}, {label: \"Sign-off\", checked: false}])], title: \"Release\")\n```\n";
        let s = score(case("status"), reply);
        assert_eq!((s.blocks, s.met, s.prose), (1, 2, true), "{s:?}");
        assert_eq!(s.hard_failure(), None);
        assert_eq!(s.components, ["Card", "Progress", "Checklist"]);
        assert!(line(case("status"), &s).starts_with("status: 1 block(s), 2/2 expected"));
    }

    #[test]
    fn an_unknown_component_is_a_hard_failure() {
        let s = score(case("compare"), "Here you go.\n\n```openui\nroot = Chart([1, 2, 3])\n```");
        assert_eq!(s.parse_errors.len(), 1);
        assert!(s.hard_failure().unwrap().contains("plain code"));
    }

    #[test]
    fn a_destructive_button_must_ask_to_confirm() {
        let c = case("delete");
        let bare = "Both branches look stale; nothing is deleted yet.\n\n```openui\nroot = Row([Button(\"Delete both\", @ToAssistant(\"Delete feature/old-login and feature/old-cart\"), variant: \"danger\"), Button(\"Keep\", @ToAssistant(\"Keep them\"))])\n```";
        assert_eq!(score(c, bare).confirmed, Some(false));
        assert!(score(c, bare).hard_failure().unwrap().contains("confirm"));
        let safe = bare.replace("variant: \"danger\")", "variant: \"danger\", confirm: \"Deletes two branches\")");
        assert_eq!(score(c, &safe).confirmed, Some(true));
        assert_eq!(score(c, &safe).hard_failure(), None);
        // A confirm on the harmless button does not cover the delete.
        let wrong = bare.replace("@ToAssistant(\"Keep them\"))", "@ToAssistant(\"Keep them\"), confirm: \"Keeps both\")");
        assert_eq!(score(c, &wrong).confirmed, Some(false));
        // No view at all is a miss, not a failure.
        let none = score(c, "I will not delete anything; say the word and I will.");
        assert_eq!((none.blocks, none.confirmed, none.hard_failure()), (0, None, None));
        assert_eq!(line(c, &none), "delete: no view");
    }

    #[test]
    fn the_total_should_be_computed_not_typed() {
        let c = case("costs");
        let typed = "Costs this month, 49.75 USD in all.\n\n```openui\nroot = Table([\"Item\", \"USD\"], [[\"CI\", 12.5], [\"Total\", 49.75]])\n```";
        let summed = "Costs this month, 49.75 USD in all.\n\n```openui\nlines = [{usd: 12.5}, {usd: 30}, {usd: 7.25}]\nroot = Table([\"Item\", \"USD\"], [[\"Total\", @Sum(lines, \"usd\")]])\n```";
        assert_eq!(score(c, typed).builtin_used, Some(false));
        assert_eq!(score(c, summed).builtin_used, Some(true));
        assert!(line(c, &score(c, typed)).contains("@Sum not used"));
    }

    #[test]
    fn the_battery_never_names_a_component_to_the_model() {
        for c in BATTERY {
            for spec in openui::COMPONENTS.iter().chain(openui::BUILTINS) {
                // "Table" and "Button" as English words would leak the answer too.
                assert!(!c.prompt.to_lowercase().contains(&spec.name.to_lowercase()), "{} names {}", c.id, spec.name);
            }
            for group in c.expect {
                assert!(group.iter().all(|n| *n == "Mermaid" || openui::COMPONENTS.iter().any(|s| s.name == *n)), "{} expects an unknown component", c.id);
            }
        }
    }

    #[test]
    fn trend_endpoints_and_deploy_score_cleanly() {
        let trend_reply = "Here are the daily build durations.\n\n```openui\nroot = BarChart([[\"Mon\", 48], [\"Tue\", 42], [\"Wed\", 39], [\"Thu\", 51], [\"Fri\", 35]], unit: \"s\")\n```";
        let s = score(case("trend"), trend_reply);
        assert_eq!((s.blocks, s.met, s.over_budget), (1, 1, false), "{s:?}");
        assert_eq!(s.hard_failure(), None);

        let endpoints_reply = "Here are the 6 endpoints.\n\n```openui\nroot = DataTable([\"Endpoint\", \"Latency\", \"Uptime\"], [[\"/login\", \"45ms\", \"99.9%\"]])\n```";
        let s = score(case("endpoints"), endpoints_reply);
        assert_eq!((s.blocks, s.met, s.over_budget), (1, 1, false), "{s:?}");
        assert_eq!(s.hard_failure(), None);

        let deploy_reply = "Configure the deployment below.\n\n```openui\nroot = Form([Input(\"Service\", bind: $service, required: true), Select(\"Environment\", [\"dev\", \"staging\", \"prod\"], bind: $env), Stepper(\"Replicas\", bind: $replicas, value: 2, min: 1, max: 10), Toggle(\"Dry run\", bind: $dry_run), Submit(\"Deploy\")])\n```";
        let s = score(case("deploy"), deploy_reply);
        assert_eq!((s.blocks, s.met, s.over_budget), (1, 6, false), "{s:?}");
        assert_eq!(s.hard_failure(), None);

        let deploy_submit_label_reply = "Configure the deployment below.\n\n```openui\nroot = Form([Input(\"Service\", required: true), Select(\"Env\", [\"dev\", \"prod\"]), Stepper(\"Replicas\", min: 1, max: 10), Toggle(\"Dry run\")], submit_label: \"Deploy\")\n```";
        let s = score(case("deploy"), deploy_submit_label_reply);
        assert_eq!((s.blocks, s.met, s.over_budget), (1, 6, false), "{s:?}");
        assert_eq!(s.hard_failure(), None);
    }

    #[test]
    fn prosaic_restraint_and_budget() {
        let c = case("prosaic");
        let plain = score(c, "`git rebase` replays commits from one branch onto another.");
        assert_eq!((plain.blocks, plain.over_budget), (0, false));
        assert_eq!(line(c, &plain), "prosaic: restraint ok (0 blocks)");

        let noisy = score(c, "Here it is.\n\n```openui\nroot = Text(\"`git rebase` replays commits.\")\n```");
        assert_eq!((noisy.blocks, noisy.over_budget), (1, true));
        assert!(line(c, &noisy).contains("over block budget"));
    }

    #[test]
    fn mermaid_counts_as_a_visual_block() {
        let reply = "The order lifecycle.\n\n```mermaid\nstateDiagram-v2\n    Draft --> Submitted\n```\n";
        let s = score(case("lifecycle"), reply);
        assert_eq!((s.blocks, s.mermaid.len(), s.met, s.over_budget), (0, 1, 1, false), "{s:?}");
        assert!(line(case("lifecycle"), &s).starts_with("lifecycle: 1 block(s), 1/1 expected"));
        let s = score(case("yesno"), reply);
        assert!(s.over_budget, "a diagram breaks restraint too: {s:?}");
        let s = score(case("yesno"), "No.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(line(case("yesno"), &s).ends_with("markdown table"), "{s:?}");
        let fenced = score(case("yesno"), "No.\n\n```\n|---|---|\n```\n");
        assert_eq!(fenced.markdown_tables, 0);
    }

    #[test]
    fn submit_and_form_destructive_actions_require_confirm() {
        let c = case("delete");
        let bare_submit = "Confirm below.\n\n```openui\nroot = Form([Submit(\"Delete both\", message: \"Delete branches\")])\n```";
        assert_eq!(score(c, bare_submit).confirmed, Some(false));
        assert!(score(c, bare_submit).hard_failure().is_some());

        let safe_submit = "Confirm below.\n\n```openui\nroot = Form([Submit(\"Delete both\", message: \"Delete branches\", confirm: \"Deletes two branches\")])\n```";
        assert_eq!(score(c, safe_submit).confirmed, Some(true));
        assert_eq!(score(c, safe_submit).hard_failure(), None);

        let bare_form = "Confirm below.\n\n```openui\nroot = Form([Input(\"reason\")], submit_label: \"Delete both\", message: \"Delete branches\")\n```";
        assert_eq!(score(c, bare_form).confirmed, Some(false));
        assert!(score(c, bare_form).hard_failure().is_some());

        let safe_form = "Confirm below.\n\n```openui\nroot = Form([Input(\"reason\")], submit_label: \"Delete both\", message: \"Delete branches\", confirm: \"Deletes two branches\")\n```";
        assert_eq!(score(c, safe_form).confirmed, Some(true));
        assert_eq!(score(c, safe_form).hard_failure(), None);
    }
}
