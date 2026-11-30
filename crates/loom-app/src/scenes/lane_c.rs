//! Phase 3 lane C scenes (Q3 session import).

use super::*;

const WT: &str = "/Users/you/Developer/Worktrees/storefront/apple-pay-spike";
const REPO: &str = "/Users/you/Developer/storefront";

fn row(provider: &str, id: &str, prompt: &str, cwd: &str, place: &str, ago: i64, resumable: bool, why: &str) -> ImportRow {
    ImportRow {
        provider: provider.into(),
        session_id: id.into(),
        file: if provider == "claude" { format!("/Users/you/.claude/projects/-Users-you-Developer-storefront/{id}.jsonl") } else { format!("/Users/you/.pi/agent/sessions/--Users-you-Developer-storefront--/2026-11-20T09-12-00-000Z_{id}.jsonl") },
        cwd: cwd.into(),
        first_prompt: prompt.into(),
        last_active: NOW - ago,
        branch: None,
        repo: "storefront".into(),
        place: place.into(),
        differs: place != "main checkout",
        resumable,
        kind: if resumable { format!("resumes the {provider} session") } else { format!("read-only: {why}") },
    }
}

/// The import list with a mix of rows: claude and pi, the project folder and others, resumable
/// and read-only. The final windowed screenshot of Q3 is taken from this scene.
pub(super) fn import_list(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_ok(), probe_pi()];
    s.import_open = true;
    let v = s.view_mut().unwrap();
    v.imports = crate::view::import::ImportList {
        rows: vec![
            row("claude", "7f3c9a20-5b1e-4c62-9d0a-3e8f1b2c4d51", "The checkout total test fails about one run in five. Find out why before Friday's release.", REPO, "main checkout", 12 * 60, true, ""),
            row("pi", "019a7c33-2f10-7a4e-8b91-55c0d2e4f6a7", "Draft the release notes for checkout v2 from the merged PRs", &format!("{REPO}/docs"), "subfolder", 3 * 3600, true, ""),
            row("claude", "c41d0e77-8a2b-4f19-a6c3-0b9e2d7f1a38", "Spike an Apple Pay button in the cart behind a flag", WT, "linked worktree", 26 * 3600, true, ""),
            row("pi", "0199e4b2-77c1-7d05-a3f8-1c6b9e0d2a44", "Write a one-off migration for the old price table", &format!("{REPO}/tools/price-migrate"), "subfolder", 6 * 86_400, false, "its folder no longer exists"),
        ],
        loading: false,
        loaded: true,
    };
    settle_field(s);
}

fn imported(provider: &str, id: &str, title: &str, cwd: &str, read_only: bool, why: &str) -> ThreadMeta {
    let mut t = thread("t-0007", title, ThreadState::Idle, "", "", 300, 0);
    t.provider = provider.into();
    t.native_session_id = id.into();
    t.origin = "import".into();
    t.cwd = cwd.into();
    t.branch = None;
    t.base = None;
    t.base_oid = None;
    t.turns = 0;
    t.imported = Some(Imported {
        provider: provider.into(),
        session_id: id.into(),
        source: format!("/Users/you/.claude/projects/x/{id}.jsonl"),
        at: NOW - 300,
        items: 7,
        read_only,
        note: why.into(),
        session_file: (provider == "pi").then(|| format!("/Users/you/.pi/agent/sessions/x/{id}.jsonl")),
    });
    if read_only {
        t.reason = format!("Read-only import: {why}");
    }
    t
}

/// An imported claude session in a linked worktree, opened: its transcript from the CLI's
/// record, then Loom's own first turn.
pub(super) fn import_thread(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_ok(), probe_pi()];
    let id = "c41d0e77-8a2b-4f19-a6c3-0b9e2d7f1a38";
    let mut t = imported("claude", id, "Apple Pay button spike", WT, false, "");
    t.branch = Some("apple-pay-spike".into());
    t.base = Some("main".into());
    t.base_oid = Some("9e1f2a7".into());
    t.turns = 1;
    t.state = ThreadState::ReadyForReview;
    t.git = GitFacts { ahead: 2, dirty: false, landed: false };
    let items = vec![
        TranscriptItem { status: "sent".into(), ..item(1, "user", "Spike an Apple Pay button in the cart behind a flag. Don't wire up payments yet.") },
        tool(2, "Read", "/src/cart/CartFooter.tsx", "ok"),
        item(3, "assistant", "The footer already takes a list of payment buttons. I'll add `ApplePayButton` behind `flags.applePay` and render it only when `window.ApplePaySession` exists."),
        tool(4, "Write", "/src/cart/ApplePayButton.tsx", "ok"),
        tool(5, "Bash", "pnpm vitest run cart", "ok"),
        item(6, "assistant", "Added the button behind the flag with a test for both states. It renders nothing on browsers without Apple Pay."),
        TranscriptItem { id: id.into(), tool: "claude".into(), status: "resumable".into(), ..item(7, "import", &format!("Imported from the claude CLI's session {id}, which worked in {WT}. Everything above comes from the CLI's own record. Your next message continues that same claude session.")) },
        TranscriptItem { status: "sent".into(), ..item(8, "user", "Match the button height to the checkout button.") },
        tool(9, "Edit", "/src/cart/ApplePayButton.tsx", "ok"),
        TranscriptItem { status: "done".into(), ..item(10, "report", "The Apple Pay button is 44 px like the checkout button. Two commits on apple-pay-spike.") },
    ];
    let v = s.view_mut().unwrap();
    v.threads.push(t);
    v.transcripts.insert("t-0007".into(), items);
    v.checkpoints.insert(
        "t-0007".into(),
        CheckpointList { items: Vec::new(), files_note: Some(format!("This thread was imported and works in {WT}, which Loom did not create. Loom checkpoints its chat only: no file snapshots and no file revert, and Loom never creates, removes or cleans anything in that folder.")) },
    );
    s.open_thread = Some("t-0007".into());
    s.inspector.set_open(true);
    settle_field(s);
}

/// A read-only import (its folder is gone): the transcript, why it is read-only, the disabled
/// composer and "Continue as new thread".
pub(super) fn import_readonly(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_ok(), probe_pi()];
    let id = "0199e4b2-77c1-7d05-a3f8-1c6b9e0d2a44";
    let why = "its folder no longer exists";
    let t = imported("pi", id, "Price table migration", &format!("{REPO}/tools/price-migrate"), true, why);
    let items = vec![
        TranscriptItem { status: "sent".into(), ..item(1, "user", "Write a one-off migration for the old price table. Prices move from a float column to integer cents.") },
        tool(2, "bash", "psql -c '\\d prices'", "ok"),
        item(3, "assistant", "The table has 41,210 rows and two float columns. I'll write the migration as a script that copies into a new column, checks every row, then swaps."),
        tool(4, "write", "tools/price-migrate/migrate.ts", "ok"),
        item(5, "assistant", "The script is written and dry-runs cleanly against a copy. It has not been run against the real table."),
        TranscriptItem { id: id.into(), tool: "pi".into(), status: "read_only".into(), ..item(6, "import", &format!("Imported from the pi CLI's session {id}, which worked in {REPO}/tools/price-migrate. Everything above comes from the CLI's own record. It is read-only here ({why}); continue it as a new thread.")) },
    ];
    let v = s.view_mut().unwrap();
    v.threads.push(t);
    v.transcripts.insert("t-0007".into(), items);
    s.open_thread = Some("t-0007".into());
    s.inspector.set_open(true);
    settle_field(s);
}
