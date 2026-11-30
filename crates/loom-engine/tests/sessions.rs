//! Q3: the CLIs' session stores, listed and parsed from fixture stores written in the real
//! on-disk formats (claude 2.1.326, pi 1.7.0). Never the real `~/.claude` or `~/.pi`.

use loom_engine::sessions::{EntryKind, SessionStore, StoreKind};
use loom_fakeagent::native;
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

fn temp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("loom-sessions-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    std::fs::canonicalize(&p).unwrap()
}

fn touch(p: &Path, secs_ago: u64) {
    let f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago)).unwrap();
}

fn append(p: &Path, lines: &[&str]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

fn claude(root: &Path) -> SessionStore {
    SessionStore { kind: StoreKind::Claude, root: root.to_path_buf(), resumes: true }
}

fn pi(root: &Path) -> SessionStore {
    SessionStore { kind: StoreKind::Pi, root: root.to_path_buf(), resumes: true }
}

#[test]
fn claude_sessions_for_a_repository_newest_first() {
    let t = temp("claude-list");
    let root = t.join("claude-config");
    let repo = t.join("demo");
    let (sub, wt, other, sibling) = (repo.join("app/web"), t.join("demo-wt"), t.join("elsewhere"), t.join("demo-other"));
    let s = |s: &str| s.to_owned();
    let old = native::write_claude_session(&root, &s(&repo.to_string_lossy()), "11111111-1111-4111-8111-111111111111", &[("Fix the login redirect", "Done."), ("Now the tests", "Green.")], 1_800_000_000, 0.01);
    let newer = native::write_claude_session(&root, &s(&sub.to_string_lossy()), "22222222-2222-4222-8222-222222222222", &[("Make the  web\nbuild faster", "Ok.")], 1_800_000_100, 0.01);
    let newest = native::write_claude_session(&root, &s(&wt.to_string_lossy()), "33333333-3333-4333-8333-333333333333", &[("Spike the new cart", "Ok.")], 1_800_000_200, 0.01);
    native::write_claude_session(&root, &s(&other.to_string_lossy()), "44444444-4444-4444-8444-444444444444", &[("Unrelated", "Ok.")], 1_800_000_300, 0.01);
    // A sibling folder whose name merely starts like the repository's is not inside it.
    native::write_claude_session(&root, &s(&sibling.to_string_lossy()), "55555555-5555-4555-8555-555555555555", &[("Sibling", "Ok.")], 1_800_000_300, 0.01);
    touch(&old, 3000);
    touch(&newer, 2000);
    touch(&newest, 1000);

    // Edge cases in the repository's own folder: a record that is only bookkeeping (no prompt),
    // an empty file, a torn last line, a sidechain-only record, and slash-command noise before
    // the real first prompt.
    let folder = root.join("projects").join(native::claude_folder(&repo.to_string_lossy()));
    append(&folder.join("66666666-6666-4666-8666-666666666666.jsonl"), &[r#"{"type":"session-owner","sessionId":"66666666-6666-4666-8666-666666666666"}"#]);
    std::fs::write(folder.join("77777777-7777-4777-8777-777777777777.jsonl"), "").unwrap();
    let cwd = repo.to_string_lossy();
    let torn = folder.join("88888888-8888-4888-8888-888888888888.jsonl");
    append(&torn, &[&json!({"type":"user","isSidechain":false,"cwd":cwd,"sessionId":"8","timestamp":"2027-01-15T08:00:00.000Z","message":{"role":"user","content":"Torn but readable"}}).to_string(), r#"{"type":"assistant","message":{"content":[{"type":"te"#]);
    append(&folder.join("99999999-9999-4999-8999-999999999999.jsonl"), &[&json!({"type":"user","isSidechain":true,"cwd":cwd,"message":{"role":"user","content":"subagent prompt"}}).to_string()]);
    let noisy = folder.join("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa.jsonl");
    append(&noisy, &[
        &json!({"type":"user","isMeta":true,"cwd":cwd,"message":{"role":"user","content":"Caveat: local commands"}}).to_string(),
        &json!({"type":"user","cwd":cwd,"message":{"role":"user","content":"<command-name>/clear</command-name>"}}).to_string(),
        &json!({"type":"user","cwd":cwd,"gitBranch":"feature/x","message":{"role":"user","content":[{"type":"text","text":"The real first prompt"}]}}).to_string(),
    ]);
    for f in [&torn, &noisy] {
        touch(f, 5000);
    }

    let dirs = vec![repo.clone(), wt.clone()];
    let found = claude(&root).list(&dirs);
    let ids: Vec<&str> = found.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(&ids[..3], ["33333333-3333-4333-8333-333333333333", "22222222-2222-4222-8222-222222222222", "11111111-1111-4111-8111-111111111111"], "newest first: {ids:?}");
    assert!(!ids.iter().any(|i| i.starts_with('4') || i.starts_with('5')), "sessions of other directories are left out: {ids:?}");
    assert!(!ids.iter().any(|i| i.starts_with('6') || i.starts_with('7') || i.starts_with('9')), "no prompt, empty and sidechain-only records are not conversations: {ids:?}");
    assert_eq!(found.len(), 5, "{ids:?}");
    let by = |id: &str| found.iter().find(|s| s.id.starts_with(id)).unwrap();
    assert_eq!(by("1").first_prompt, "Fix the login redirect", "the first prompt, not the latest");
    assert_eq!(by("2").first_prompt, "Make the web build faster", "one line, whitespace collapsed");
    assert_eq!(by("2").cwd, sub, "a subdirectory of the repository is included, with its own cwd");
    assert_eq!(by("3").cwd, wt, "a linked worktree is included");
    assert_eq!(by("8").first_prompt, "Torn but readable", "a torn last line is skipped, not fatal");
    assert_eq!(by("a").first_prompt, "The real first prompt", "meta and slash-command records are not the first prompt");
    assert_eq!(by("a").branch.as_deref(), Some("feature/x"));
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64;
    assert!((by("3").last_active - (now - 1000)).abs() <= 2, "last active is when the record was last written");
    assert_eq!(by("1").file, old);
    // A store that does not exist lists nothing.
    assert!(claude(&t.join("nope")).list(&dirs).is_empty());
}

#[test]
fn claude_transcript_parses_into_loom_items_with_its_cost() {
    let t = temp("claude-read");
    let root = t.join("cfg");
    let cwd = t.join("demo").to_string_lossy().into_owned();
    let id = "12345678-1234-4123-8123-123456789012";
    let path = native::write_claude_session(&root, &cwd, id, &[("Fix the flaky test", "Looking.")], 1_800_000_000, 0.25);
    native::claude_tool(&path, id, &cwd, 1_800_000_050, "Bash", json!({"command": "cargo test -q"}), "1 failed", true);
    native::claude_tool(&path, id, &cwd, 1_800_000_051, "Read", json!({"file_path": "/x/src/lib.rs"}), "fn main() {}", false);
    append(&path, &[
        // Thinking is not shown; a sidechain's messages are not this conversation's.
        &json!({"type":"assistant","isSidechain":false,"message":{"content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Pinned the clock."}]},"timestamp":"2027-01-15T08:00:00.000Z"}).to_string(),
        &json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"subagent chatter"}]}}).to_string(),
        r#"{"type":"cost-state","sessionId":"x","totalCostUSD":0.6}"#,
        "not json at all",
    ]);
    let rec = claude(&root).read(&path).unwrap();
    assert_eq!(rec.id, id);
    assert_eq!(rec.cwd, PathBuf::from(&cwd));
    assert_eq!(rec.title.as_deref(), Some("Seeded session"));
    assert_eq!(rec.cost_total, Some(0.6), "the last cost-state: the cumulative cost a resume continues from");
    assert_eq!(rec.skipped_lines, 1);
    let kinds: Vec<(EntryKind, &str)> = rec.entries.iter().map(|e| (e.kind, if e.kind == EntryKind::Tool { e.tool.as_str() } else { e.text.as_str() })).collect();
    assert_eq!(kinds, vec![(EntryKind::User, "Fix the flaky test"), (EntryKind::Assistant, "Looking."), (EntryKind::Tool, "Bash"), (EntryKind::Tool, "Read"), (EntryKind::Assistant, "Pinned the clock.")]);
    let bash = &rec.entries[2];
    assert!(bash.finished && bash.is_error && bash.detail == "cargo test -q" && bash.text == "1 failed", "{bash:?}");
    assert!(rec.entries[3].finished && !rec.entries[3].is_error);
    assert_eq!(rec.entries[0].ts, 1_800_000_000);
}

#[test]
fn pi_sessions_list_and_parse() {
    let t = temp("pi");
    let root = t.join("agent");
    let repo = t.join("demo");
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let a = native::write_pi_session(&root, &s(&repo), "01a22a48-0000-7000-8000-000000000001", &[("The code word is LILAC-77", "OK")], 1_800_000_000, 0.0011);
    let b = native::write_pi_session(&root, &s(&repo.join("docs")), "01a22a48-0000-7000-8000-000000000002", &[("Write the changelog", "Done")], 1_800_000_100, 0.002);
    native::write_pi_session(&root, &s(&t.join("elsewhere")), "01a22a48-0000-7000-8000-000000000003", &[("Unrelated", "Ok")], 1_800_000_200, 0.001);
    // A header-only session (pi creates the file before the first prompt) is not listed; a
    // file without a header is not a pi session.
    let folder = native::pi_dir(&root, &s(&repo));
    append(&folder.join("2027-01-01T00-00-00-000Z_empty.jsonl"), &[r#"{"type":"session","version":3,"id":"empty","timestamp":"2027-01-01T00:00:00.000Z","cwd":"x"}"#]);
    append(&folder.join("junk.jsonl"), &["{\"type\":\"message\"}"]);
    touch(&a, 2000);
    touch(&b, 1000);
    let found = pi(&root).list(&[repo.clone()]);
    let ids: Vec<&str> = found.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["01a22a48-0000-7000-8000-000000000002", "01a22a48-0000-7000-8000-000000000001"]);
    assert_eq!(found[1].first_prompt, "The code word is LILAC-77");
    assert_eq!(found[0].cwd, repo.join("docs"));
    assert_eq!(found[1].file, a);

    // Tool calls and results in pi's shapes.
    append(&a, &[
        &json!({"type":"message","id":"m9","parentId":null,"timestamp":"2027-01-15T08:00:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Running it."},{"type":"toolCall","id":"tc1","name":"bash","arguments":{"command":"ls"}}],"usage":{"cost":{"total":0.0005}}}}).to_string(),
        &json!({"type":"message","id":"m10","parentId":null,"timestamp":"2027-01-15T08:00:01.000Z","message":{"role":"toolResult","toolCallId":"tc1","toolName":"bash","content":[{"type":"text","text":"README.md"}],"isError":false}}).to_string(),
        &json!({"type":"session_info","id":"i1","parentId":null,"timestamp":"2027-01-15T08:00:02.000Z","name":"Code word"}).to_string(),
    ]);
    let rec = pi(&root).read(&a).unwrap();
    assert_eq!(rec.id, "01a22a48-0000-7000-8000-000000000001");
    assert_eq!(rec.title.as_deref(), Some("Code word"));
    let kinds: Vec<EntryKind> = rec.entries.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [EntryKind::User, EntryKind::Assistant, EntryKind::Assistant, EntryKind::Tool]);
    assert_eq!((rec.entries[3].tool.as_str(), rec.entries[3].detail.as_str(), rec.entries[3].text.as_str(), rec.entries[3].finished), ("bash", "ls", "README.md", true));
    let cost = rec.cost_total.unwrap();
    assert!((cost - 0.0016).abs() < 1e-9, "the sum of the assistant messages' costs (what get_session_stats reports): {cost}");
}
