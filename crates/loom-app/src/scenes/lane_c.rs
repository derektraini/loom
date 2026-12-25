//! Phase 3 lane C scenes: threads imported by an earlier Loom (Q3).

use super::*;

const WT: &str = "/Users/you/Developer/Worktrees/storefront/apple-pay-spike";
const REPO: &str = "/Users/you/Developer/storefront";

fn imported(id: &str, title: &str, cwd: &str, read_only: bool, why: &str) -> ThreadMeta {
    let mut t = thread("t-0007", title, StateKind::Idle, "", "", 300, 0);
    t.native_session_id = id.into();
    t.origin = ThreadOrigin::Import;
    t.cwd = cwd.into();
    t.workspace = Workspace::InRepo { repo: "storefront".into(), base: String::new() };
    t.turns = 0;
    t.imported = Some(Imported {
        provider: "pi".into(),
        session_id: id.into(),
        source: format!("/Users/you/.pi/agent/sessions/x/{id}.jsonl"),
        at: NOW - 300,
        items: 7,
        read_only,
        note: why.into(),
        session_file: Some(format!("/Users/you/.pi/agent/sessions/x/{id}.jsonl")),
    });
    if read_only {
        t.state = ThreadState::from_old(t.state.kind(), &format!("Read-only import: {why}"));
    }
    t
}

/// An imported pi session in a linked worktree, opened: its transcript from the CLI's
/// record, then Loom's own first turn.
pub(super) fn import_thread(s: &mut UiState) {
    base(s);
    let id = "019a5d20-8a2b-7f19-a6c3-0b9e2d7f1a38";
    let mut t = imported(id, "Apple Pay button spike", WT, false, "");
    t.workspace = Workspace::Worktree { repo: "storefront".into(), branch: "apple-pay-spike".into(), base: "main".into(), base_oid: Some("9e1f2a7".into()) };
    t.turns = 1;
    t.state = StateKind::ReadyForReview.into();
    t.git = GitFacts { ahead: 2, dirty: false, landed: false, head: None };
    let items = vec![
        user(1, "Spike an Apple Pay button in the cart behind a flag. Don't wire up payments yet.", Delivery::Sent),
        tool(2, "Read", "/src/cart/CartFooter.tsx", ToolStatus::Ok),
        said(3, "The footer already takes a list of payment buttons. I'll add `ApplePayButton` behind `flags.applePay` and render it only when `window.ApplePaySession` exists."),
        tool(4, "Write", "/src/cart/ApplePayButton.tsx", ToolStatus::Ok),
        tool(5, "Bash", "pnpm vitest run cart", ToolStatus::Ok),
        said(6, "Added the button behind the flag with a test for both states. It renders nothing on browsers without Apple Pay."),
        item(7, Item::System { text: String::from(&format!("Imported from the pi CLI's session {id}, which worked in {WT}. Everything above comes from the CLI's own record. Your next message continues that same pi session.")), mark: None }),
        user(8, "Match the button height to the checkout button.", Delivery::Sent),
        tool(9, "Edit", "/src/cart/ApplePayButton.tsx", ToolStatus::Ok),
        report(10, loom_core::report::ReportStatus::Done, "The Apple Pay button is 44 px like the checkout button. Two commits on apple-pay-spike."),
    ];
    let v = scene_view(s);
    v.threads.push(t);
    v.transcripts.insert("t-0007".into(), items);
    v.checkpoints.insert(
        "t-0007".into(),
        CheckpointList { items: Vec::new(), files_note: Some(format!("This thread was imported and works in {WT}, which Loom did not create. Loom checkpoints its chat only: no file snapshots and no file revert, and Loom never creates, removes or cleans anything in that folder.")), turn_changes: Vec::new() },
    );
    s.open_thread = Some("t-0007".into());
    s.inspector.set_open(true);
    settle_field(s);
}

/// A read-only import (its folder is gone): the transcript, why it is read-only, the disabled
/// composer and "Continue as new thread".
pub(super) fn import_readonly(s: &mut UiState) {
    base(s);
    let id = "0199e4b2-77c1-7d05-a3f8-1c6b9e0d2a44";
    let why = "its folder no longer exists";
    let t = imported(id, "Price table migration", &format!("{REPO}/tools/price-migrate"), true, why);
    let items = vec![
        user(1, "Write a one-off migration for the old price table. Prices move from a float column to integer cents.", Delivery::Sent),
        tool(2, "bash", "psql -c '\\d prices'", ToolStatus::Ok),
        said(3, "The table has 41,210 rows and two float columns. I'll write the migration as a script that copies into a new column, checks every row, then swaps."),
        tool(4, "write", "tools/price-migrate/migrate.ts", ToolStatus::Ok),
        said(5, "The script is written and dry-runs cleanly against a copy. It has not been run against the real table."),
        item(6, Item::System { text: String::from(&format!("Imported from the pi CLI's session {id}, which worked in {REPO}/tools/price-migrate. Everything above comes from the CLI's own record. It is read-only here ({why}); continue it as a new thread.")), mark: None }),
    ];
    let v = scene_view(s);
    v.threads.push(t);
    v.transcripts.insert("t-0007".into(), items);
    s.open_thread = Some("t-0007".into());
    s.inspector.set_open(true);
    settle_field(s);
}
