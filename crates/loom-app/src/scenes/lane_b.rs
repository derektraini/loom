//! Fixture scenes for phase 3 lane B (Q4 prompt library + merge-blocking todos; Q5 project icons
//! and the test-notification button).

use super::{NOW, base, conv, project, review, settings, settle_field, thread};
use crate::state::*;
use crate::view::prompts::{FormHost, Picker, PromptForm, Target};
use loom_core::model::*;
use loom_core::prompts::Prompt;
use loom_core::todos::{Todo, TodoSource};
use rune::TextEdit;

fn p(id: &str, name: &str, description: &str, body: &str) -> Prompt {
    Prompt { id: id.into(), name: name.into(), description: description.into(), body: body.into() }
}

fn todo(id: u64, text: &str, done: bool, blocks: bool) -> Todo {
    Todo { id, text: text.into(), done, blocks_merge: blocks, created: NOW - 3_000 + id as i64 * 60, source: None }
}

/// The demo project's prompt library and todo list.
fn library(s: &mut UiState) {
    s.prompts_global = vec![
        p("g-001", "Write tests first", "Red, green, then refactor", "Before changing any code, write a failing test that shows the problem. Then make it pass with the smallest change, and refactor only with the tests green."),
        p("g-002", "Summarize for the changelog", "One line a user would understand", "Summarize what changed in one line for CHANGELOG.md, in the past tense, from the user's point of view."),
        p("g-003", "Explain the failing test", "", "Run the failing test, read the output, and explain the cause in two sentences before proposing a fix."),
    ];
    let v = s.view_mut().unwrap();
    v.prompts = vec![
        p("pr-001", "Checkout test run", "The cart suite with the right timezone", "Run the cart tests with TZ=UTC: pnpm vitest run cart --repeat 20. Report any flaky test by name."),
        p("pr-002", "Review against the spec", "Compare with library/files/cart-spec.md", "Read library/files/cart-spec.md and list every place this change differs from it, with file:line references."),
    ];
    v.todos = vec![
        Todo {
            source: Some(TodoSource { thread: "t-0001".into(), path: "src/cart/total.ts".into(), side: "new".into(), line: 15, end_line: 16, line_text: "  const cents = Math.round((tax + Number.EPSILON) * 100);".into(), comment: 1 }),
            ..todo(1, "Do the whole sum in integer cents and divide once at the end.", false, true)
        },
        todo(2, "Add the 10.005 case from the bug report as a regression test", false, true),
        todo(3, "Update CHANGELOG.md", false, false),
        todo(4, "Ask design about the empty cart state", true, false),
    ];
}

/// The picker open over the coordinator composer, a search typed, the best match highlighted.
pub fn prompt_picker(s: &mut UiState) {
    base(s);
    library(s);
    s.inspector.set_open(false);
    s.draft = TextEdit::new("For the flaky total test: ");
    s.picker = Some(Picker { target: Target::Coordinator, sel: 0, instant: true });
    s.picker_query = TextEdit::new("test");
}

/// The picker over the open thread's composer, nothing typed yet: every prompt, project first.
pub fn prompt_picker_thread(s: &mut UiState) {
    base(s);
    library(s);
    s.open_thread = Some("t-0001".into());
    s.picker = Some(Picker { target: Target::Thread, sel: 1, instant: true });
}

/// The Review page with the merge refused: two blocking todos unchecked, named, with checkboxes.
pub fn review_blocked(s: &mut UiState) {
    review(s);
    library(s);
}

/// The Context tab: the todo list above the library.
pub fn context_todos(s: &mut UiState) {
    base(s);
    library(s);
    s.tab = OverviewTab::Context;
    s.todo_edit = TextEdit::new("Bump the stripe-js pin in the lockfile");
    s.todo_blocks = true;
}

/// Settings > Prompts: both libraries, one prompt being edited.
pub fn settings_prompts(s: &mut UiState) {
    settings(s, SettingsTab::Prompts);
    library(s);
    let pr = s.view().unwrap().prompts[1].clone();
    s.prompt_form = PromptForm { open: Some(FormHost::Settings), id: pr.id.clone(), global: false, was_global: false, name: TextEdit::new(pr.name), description: TextEdit::new(pr.description), body: TextEdit::new(pr.body) };
}

/// The coordinator's suggested todos: one accepted, two waiting.
pub fn todo_suggestions(s: &mut UiState) {
    base(s);
    library(s);
    s.inspector.set_open(false);
    let v = s.view_mut().unwrap();
    v.conv.push(conv(8, "user", "What should be done before we merge the rounding fix?"));
    v.conv.push(conv(9, "coordinator", "Three things I would check before merging. The first two should block the merge."));
    let mut card = conv(10, "todo_suggestions", "");
    card.status = "open".into();
    card.items = vec![
        Suggestion { title: "Add the 10.005 case from the bug report as a regression test".into(), blocks_merge: true, kind: Some("todo".into()), started: Some("todo-2".into()), ..Suggestion::default() },
        Suggestion { title: "Run the cart suite 50 times with TZ=UTC".into(), blocks_merge: true, kind: Some("todo".into()), ..Suggestion::default() },
        Suggestion { title: "Update CHANGELOG.md".into(), kind: Some("todo".into()), ..Suggestion::default() },
    ];
    v.conv.push(card);
}

// ---- Q5 ----------------------------------------------------------------------------------------

/// Settings > General with the icon picker: every built-in icon, the teal letter-mark chosen.
pub fn settings_icon(s: &mut UiState) {
    settings(s, SettingsTab::General);
    s.projects[0].icon = "letter-teal".into();
}

/// The sidebar with projects carrying different icons, beside every row state: the open project
/// (selected, teal letter-mark), one never given an icon (the default), one working (the dither
/// field), one waiting on you (the attention dot), one with something unread, and a name with no
/// letter to draw (Loom's woven mark).
pub fn sidebar_icons(s: &mut UiState) {
    base(s);
    s.projects[0].icon = "letter-teal".into();
    let mut extra = |slug: &str, name: &str, icon: &str, goal: &str| {
        let mut p = project();
        p.slug = slug.into();
        p.name = name.into();
        p.icon = icon.into();
        p.goal = goal.into();
        p.repos.clear();
        s.projects.push(p);
    };
    extra("design-system", "Design system", "tile-weave", "Tokens, type scale and the button family.");
    extra("onboarding-emails", "Onboarding emails", "letter-amber", "");
    extra("roadmap-2026", "2026 roadmap", "tile-halo", "");
    extra("search-ranking", "Search ranking", "letter-rose", "");
    extra("docs-site", "Docs site", "tile-dusk", "");
    extra("kanji-notes", "\u{6f22}\u{5b57} notes", "", "Study notes for the JLPT N3.");
    let busy = |id: &str, title: &str, state: ThreadState, reason: &str| {
        let mut v = ProjectView::default();
        v.threads = vec![thread(id, title, state, reason, "", 120, 0)];
        v
    };
    s.views.insert("design-system".into(), busy("t-0001", "Button family", ThreadState::Working, ""));
    s.views.insert("onboarding-emails".into(), busy("t-0001", "Day-three email", ThreadState::WaitingOnYou, "Which discount code?"));
    let mut unread = busy("t-0001", "Synonym table", ThreadState::ReadyForReview, "");
    unread.attention = true;
    s.views.insert("search-ranking".into(), unread);
    settle_field(s);
}

/// Settings > General at the notifications: the test button, and what it said in a build that
/// cannot post (the fixture is not the bundled app).
pub fn settings_notify(s: &mut UiState) {
    settings(s, SettingsTab::General);
    s.notify_test = Some(crate::notify::TestResult::Unavailable);
    s.reveal = Some("settings-notify-result");
}
