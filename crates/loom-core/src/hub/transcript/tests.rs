//! A transcript whose running turn appends replaced rows reads the same, at every moment and after
//! every fault, as one that is written whole on each change (the way Loom saved it before).
use super::*;
use crate::checkpoint::RevertWhat;
use crate::store::{FaultFs, FaultKind, FaultRule, FsOp, Line, fold_transcript, read_rows, read_rows_from_str, write_rows};
use loom_engine::EndReason;
use std::path::Path;

const S: &str = "demo";
const T: &str = "t-0001";

struct NoSession;
impl Session for NoSession {
    fn send(&mut self, _: &str, _: loom_engine::Delivery) -> anyhow::Result<loom_engine::Sent> {
        Ok(loom_engine::Sent::Started)
    }
    fn answer_permission(&mut self, _: &str, _: Decision) -> anyhow::Result<()> {
        Ok(())
    }
    fn interrupt(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    fn close(&mut self) {}
    fn pgid(&self) -> i32 {
        0
    }
    fn is_alive(&mut self) -> bool {
        true
    }
}

struct Workers;
impl Provider for Workers {
    fn id(&self) -> &'static str {
        "pi"
    }
    fn probe(&self) -> Probe {
        Probe::default()
    }
    fn oneshot(&self, _: &loom_engine::Oneshot, _: &mut dyn FnMut(AgentEvent), _: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        anyhow::bail!("no one-shots here")
    }
    fn open(&self, _: &loom_engine::SessionSpec, _: Box<dyn FnMut(AgentEvent) + Send>) -> anyhow::Result<Box<dyn Session>> {
        Ok(Box::new(NoSession))
    }
}

fn open_hub(home: &Path, fs: Arc<dyn StoreFs>) -> (Hub, Receiver<UiEvent>) {
    let (sink, rx) = channel_sink();
    let mut o = HubOptions::new(home, sink);
    o.providers = Some(vec![Arc::new(Workers)]);
    (o.fs, o.exclusive, o.tick) = (Some(fs), false, Duration::ZERO);
    let (tx, _) = mpsc::channel();
    let mut hub = Hub::new(o, tx);
    hub.startup();
    hub.probe_state.ready = true;
    (hub, rx)
}
pub(super) fn hub_with(tag: &str, fs: Arc<dyn StoreFs>) -> (Hub, Receiver<UiEvent>, PathBuf) {
    let home = store::temp_home(tag);
    let st = Store::new(&home);
    st.save_project(&Project { id: S.into(), slug: S.into(), name: "Demo".into(), next_thread: 2, ..Project::default() }).unwrap();
    set_thread(&st, ThreadState::Idle { why: "Paused".into() });
    let (hub, rx) = open_hub(&home, fs);
    (hub, rx, home)
}
fn set_thread(st: &Store, state: ThreadState) {
    let cwd = st.home.join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    st.save_thread(S, &ThreadMeta { id: T.into(), title: "Fix it".into(), state, provider: "pi".into(), native_session_id: "s1".into(), started: true, prepared: true, turns: 1, cwd: cwd.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
}
pub(super) fn live_turn(hub: &mut Hub) {
    let mut live = threads::new_live(1, hub.mono_now());
    live.session = Some(Box::new(NoSession));
    (live.in_turn, live.pending_turns) = (true, 1);
    let p = hub.projects.get_mut(S).unwrap();
    p.threads.get_mut(T).unwrap().state = ThreadState::Working;
    p.live.insert(T.into(), live);
    hub.save_thread(S, T);
}
pub(super) fn prose(seed: u64, bytes: usize) -> String {
    const WORDS: [&str; 8] = ["checkout ", "router ", "naïve ", "\"quoted\" ", "assert\n", "日本 ", "ledger ", "refund "];
    let (mut x, mut s) = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, String::new());
    while s.len() < bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(WORDS[(x % 8) as usize]);
    }
    s
}
/// `ev` from the worker the thread has now.
fn event(hub: &mut Hub, ev: AgentEvent) {
    let run = hub.projects[S].live[T].run;
    hub.on_agent(S, T, run, ev);
}
pub(super) fn start(hub: &mut Hub, id: &str) {
    event(hub, AgentEvent::ToolStarted { id: id.into(), name: "Bash".into(), input: serde_json::json!({"command": "ls"}) });
}
pub(super) fn finish(hub: &mut Hub, id: &str, out: &str) {
    event(hub, AgentEvent::ToolFinished { id: id.into(), is_error: false, excerpt: out.into(), duration_ms: Some(10), exit_code: Some(0) });
}
pub(super) fn assistant(hub: &mut Hub, text: &str) {
    event(hub, AgentEvent::Message { blocks: vec![loom_engine::Block::Text { text: text.into() }] });
}
pub(super) fn turn_end(hub: &mut Hub) {
    event(hub, AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: "Done.\n```loom-report\n{\"status\":\"done\",\"summary\":\"ok\"}\n```".into(), structured: None, usage: None });
}
fn memory(hub: &mut Hub) -> Vec<TranscriptItem> {
    hub.rt(S, T).unwrap().items.clone()
}
fn path(hub: &Hub) -> PathBuf {
    hub.store.transcript_path(S, T)
}
fn raw(hub: &Hub) -> Vec<u8> {
    std::fs::read(path(hub)).unwrap_or_default()
}
/// The file the old code left: every row once, one line each.
fn whole(items: &[TranscriptItem]) -> Vec<u8> {
    items.iter().flat_map(|i| (i.line().unwrap() + "\n").into_bytes()).collect()
}
/// A Loom from before replaced rows reads each line by itself.
fn old_loom(raw: &[u8]) -> Vec<TranscriptItem> {
    read_rows_from_str(std::str::from_utf8(raw).unwrap())
}
fn marked(raw: &[u8]) -> bool {
    fold_transcript(raw).1
}
fn user(hub: &mut Hub, n: u64) -> Option<Delivery> {
    memory(hub).iter().find(|i| i.n == n).and_then(TranscriptItem::delivery)
}
/// The process dies here: nothing more is written, not even what a drop would.
fn crash(hub: Hub) {
    let _never_dropped = std::mem::ManuallyDrop::new(hub);
}

fn step(hub: &mut Hub, r: u64, i: u64) {
    let any = r >> 8;
    let open: Vec<String> = memory(hub).iter().filter_map(|i| i.tool_call().filter(|c| c.status == ToolStatus::Running).map(|c| c.id.clone())).collect();
    match r % 16 {
        0..=3 => start(hub, &format!("c{i}")),
        // Tools finish in any order, some twice, some after their turn.
        4..=8 => if let Some(id) = open.get(any as usize % open.len().max(1)) { finish(hub, id, &prose(any, any as usize % 900)) },
        9 => finish(hub, &format!("c{}", any % i.max(1)), &prose(any, 40)),
        10 => assistant(hub, &prose(any, 120)),
        11 => hub.send_to_thread(S, T, "one more thing"),
        12 => { hub.tr_push(S, T, Item::Permission(PermissionAsk { text: String::new(), tool: "Bash".into(), id: format!("p{i}"), status: ReqStatus::Open, detail: String::new(), scope: None, review: None })); }
        13 => { let n = memory(hub).iter().rev().find(|i| i.delivery().is_some()).map(|i| i.n); if let Some(n) = n { hub.set_delivery(S, T, n, [Delivery::Queued, Delivery::Removed, Delivery::Sent][any as usize % 3]) } }
        14 => { hub.tr_note(S, T, "a note"); }
        _ => match any % 4 {
            0 => { hub.projects.get_mut(S).unwrap().live.get_mut(T).unwrap().in_turn = false; hub.settle_transcript(S, T); }
            1 => hub.expire_permissions(S, T),
            _ => hub.projects.get_mut(S).unwrap().live.get_mut(T).unwrap().in_turn = true,
        },
    }
}
fn next(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 5
}

#[test]
fn random_turns_read_back_as_the_whole_file_would() {
    let mut replaced = 0;
    for seed in 1..=24u64 {
        let (mut hub, _rx, home) = hub_with(&format!("tr-rand{seed}"), Arc::new(OsFs));
        // Rows the old code kept as they were: a newer Loom's, a torn one, two that share a number.
        let first = "{\"n\":1,\"ts\":1,\"kind\":\"hologram\",\"x\":1}\n{\"n\":2,\"ts\":1,\"kind\":\"assistant\",\"text\":\"a\"}\n{\"n\":2,\"ts\":1,\"kind\":\"assistant\",\"text\":\"b\"}\n{\"n\":3,\"ts\":1,\"kind\":\"assi\n";
        std::fs::write(path(&hub), first).unwrap();
        live_turn(&mut hub);
        let mut x = seed.wrapping_mul(0x9E37_79B9);
        for i in 0..160 {
            let r = next(&mut x);
            step(&mut hub, r, i);
            let (items, disk) = (memory(&mut hub), raw(&hub));
            assert_eq!(fold_transcript(&disk).0.as_bytes(), whole(&items), "seed {seed} step {i}");
            assert_eq!(hub.store.transcript(S, T), items, "seed {seed} step {i}");
            replaced += usize::from(marked(&disk));
            if !hub.projects[S].live[T].in_turn {
                assert_eq!(disk, whole(&items), "outside a turn every Loom reads the file: seed {seed} step {i}");
            }
        }
        assert!(raw(&hub).starts_with(first.as_bytes()));
        let _ = std::fs::remove_dir_all(home);
    }
    assert!(replaced > 200, "the runs hardly exercised replaced rows: {replaced}");
}

#[test]
fn random_faults_never_corrupt_and_the_next_save_heals() {
    for seed in 1..=40u64 {
        let fs = Arc::new(FaultFs::os());
        let (mut hub, _rx, home) = hub_with(&format!("tr-fault{seed}"), fs.clone());
        live_turn(&mut hub);
        let mut x = seed.wrapping_mul(0x5851_F42D);
        for i in 0..120 {
            fs.clear_rules();
            if next(&mut x).is_multiple_of(3) {
                let kind = if next(&mut x).is_multiple_of(2) { FaultKind::Eio } else { FaultKind::PartialWriteEio { prefix_bytes: next(&mut x) as usize % 400 } };
                let op = [FsOp::Append, FsOp::Append, FsOp::SyncAppend, FsOp::CreateTmp, FsOp::WriteTmp, FsOp::SyncTmp, FsOp::Rename][next(&mut x) as usize % 7];
                fs.add_rule(FaultRule { op: Some(op), path_contains: Some("transcript.jsonl".into()), after_hits: 0, fail_count: Some(1 + next(&mut x) as usize % 3), kind });
                if next(&mut x).is_multiple_of(2) {
                    // The rewrite that would heal it fails too.
                    fs.fail_next(FsOp::Rename, Some("transcript.jsonl"), FaultKind::Eio);
                }
            }
            let r = next(&mut x);
            step(&mut hub, r, i);
            fs.clear_rules();
            let (items, unsaved) = (memory(&mut hub), hub.rt(S, T).unwrap().file.unsaved);
            let got = hub.store.transcript(S, T);
            if unsaved {
                // Whatever did not reach the disk, what did is in order and is ours.
                let ns: Vec<u64> = got.iter().map(|i| i.n).filter(|n| *n > 0).collect();
                assert!(ns.is_sorted_by(|a, b| a < b) && ns.iter().all(|n| items.iter().any(|i| i.n == *n)), "seed {seed} step {i}: {ns:?}");
            } else {
                assert_eq!(got, items, "seed {seed} step {i}");
            }
        }
        hub.projects.get_mut(S).unwrap().live.get_mut(T).unwrap().in_turn = false;
        hub.settle_transcript(S, T);
        let items = memory(&mut hub);
        assert_eq!(raw(&hub), whole(&items), "seed {seed}");
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn a_replacement_cut_at_any_byte_leaves_the_row_before_or_after() {
    let (mut hub, _rx, home) = hub_with("tr-cut", Arc::new(OsFs));
    live_turn(&mut hub);
    start(&mut hub, "a");
    assistant(&mut hub, "between");
    let (before, len) = (memory(&mut hub), raw(&hub).len());
    finish(&mut hub, "a", "日本 \"x\"\nnaïve");
    let (after, full) = (memory(&mut hub), raw(&hub));
    assert!(marked(&full) && full.len() > len);
    for cut in len..=full.len() {
        let got: Vec<TranscriptItem> = read_rows_from_str(&fold_transcript(&full[..cut]).0);
        // A line cut inside its mark is a torn line like any other: kept, shown as nothing.
        let torn = got.iter().any(|i| matches!(i.body, Item::Unknown(_)));
        assert_eq!(torn, (len + 1..len + "{\"supersedes\":true,".len()).contains(&cut), "cut at {cut}");
        let known: Vec<TranscriptItem> = got.into_iter().filter(|i| !matches!(i.body, Item::Unknown(_))).collect();
        assert_eq!(known, if cut + 1 >= full.len() { after.clone() } else { before.clone() }, "cut at {cut}");
    }
    // The same cut, as a failed write in a running hub: the file is written whole at once.
    for cut in 0..full.len() - len {
        let fs = Arc::new(FaultFs::os());
        let (mut hub, _rx, home) = hub_with("tr-cut2", fs.clone());
        live_turn(&mut hub);
        start(&mut hub, "a");
        fs.fail_next(FsOp::Append, Some("transcript.jsonl"), FaultKind::PartialWriteEio { prefix_bytes: cut });
        finish(&mut hub, "a", "日本 \"x\"\nnaïve");
        assert_eq!(raw(&hub), whole(&memory(&mut hub)), "cut at {cut}");
        let _ = std::fs::remove_dir_all(home);
    }
    let _ = std::fs::remove_dir_all(home);
}

/// The transcript (without times), the file, the state and the held messages.
type Restarted = (Vec<Item>, Vec<u8>, String, VecDeque<(u64, String)>);
/// Restart on `file` with the thread in `state`.
fn restart(file: &[u8], state: ThreadState) -> Restarted {
    let (hub, _rx, home) = hub_with("tr-restart", Arc::new(OsFs));
    std::fs::write(path(&hub), file).unwrap();
    set_thread(&hub.store, state);
    crash(hub);
    let (mut hub, _rx) = open_hub(&home, Arc::new(OsFs));
    hub.open_project(S);
    let held = hub.projects[S].rt.get(T).map(|rt| rt.held.clone()).unwrap_or_default();
    let items = memory(&mut hub);
    let state = format!("{:?}", hub.projects[S].threads[T].state.kind());
    let out = (items.into_iter().map(|i| i.body).collect(), raw(&hub), state, held);
    let _ = std::fs::remove_dir_all(home);
    out
}

#[test]
fn a_crash_mid_turn_recovers_as_it_did_from_the_whole_file() {
    let states = || [ThreadState::Working, ThreadState::Queued { why: String::new() }, ThreadState::WaitingOnYou(Wait::Asked { text: String::new() }), ThreadState::Failed { why: String::new(), retry: None }, ThreadState::ReadyForReview { why: String::new() }, ThreadState::Idle { why: String::new() }, ThreadState::Resolved { at: None, why: String::new() }];
    for stage in 0..4 {
        let (mut hub, _rx, home) = hub_with("tr-crash", Arc::new(OsFs));
        live_turn(&mut hub);
        hub.send_to_thread(S, T, "please fix it");
        let n = memory(&mut hub).last().unwrap().n;
        assert_eq!(user(&mut hub, n), Some(Delivery::Sent));
        start(&mut hub, "a");
        start(&mut hub, "b");
        finish(&mut hub, "a", "done \"queued\" \"sending\" \"preparing\"");
        if stage >= 1 {
            hub.tr_user(S, T, "for later", Delivery::Queued);
        }
        if stage >= 2 {
            hub.tr_push(S, T, Item::Permission(PermissionAsk { text: String::new(), tool: "Bash".into(), id: "p".into(), status: ReqStatus::Open, detail: String::new(), scope: None, review: None }));
            finish(&mut hub, "b", "ok");
        }
        if stage == 3 {
            // Between the write of `Sending` and the send.
            let n = hub.tr_user(S, T, "cut off", Delivery::Pending);
            hub.set_delivery(S, T, n, Delivery::Sending);
            start(&mut hub, "c");
            finish(&mut hub, "c", "ok");
        }
        let (file, items) = (raw(&hub), memory(&mut hub));
        assert!(marked(&file));
        crash(hub);
        for state in states() {
            let (got, want) = (restart(&file, state.clone()), restart(&whole(&items), state.clone()));
            assert_eq!((&got.0, &got.2, &got.3), (&want.0, &want.2, &want.3), "stage {stage} {state:?}");
            assert!(!marked(&got.1), "the restart left replaced rows: stage {stage} {state:?}");
            assert!(got.0.iter().any(|b| matches!(b, Item::Tool(c) if c.id == "a" && c.status == ToolStatus::Ok)));
        }
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn a_message_that_was_sent_since_is_not_queued_again_at_launch() {
    let row = |s: &str| format!("{{\"n\":1,\"ts\":1,\"kind\":\"user\",\"text\":\"go\",\"status\":\"{s}\"}}\n");
    for state in [ThreadState::Idle { why: String::new() }, ThreadState::WaitingOnYou(Wait::Asked { text: String::new() })] {
        assert_eq!(restart(row("queued").as_bytes(), state.clone()).3.len(), 1);
        let file = row("queued") + &row("sent").replacen('{', "{\"supersedes\":true,", 1);
        let (items, file, _, held) = restart(file.as_bytes(), state);
        assert_eq!((items.len(), held.len(), marked(&file)), (1, 0, false));
    }
}

#[test]
fn a_tool_that_shares_its_number_with_another_row_is_saved_whole() {
    let (mut hub, _rx, home) = hub_with("tr-shared", Arc::new(OsFs));
    std::fs::write(path(&hub), "{\"n\":1,\"ts\":1,\"kind\":\"tool\",\"text\":\"\",\"tool\":\"Bash\",\"id\":\"a\",\"status\":\"running\"}\n{\"n\":1,\"ts\":1,\"kind\":\"assistant\",\"text\":\"b\"}\n").unwrap();
    live_turn(&mut hub);
    finish(&mut hub, "a", "ok");
    let items = memory(&mut hub);
    assert_eq!((items[0].text(), items[1].text()), ("ok", "b"));
    assert_eq!(raw(&hub), whole(&items));
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_crash_while_the_turn_end_writes_the_file_whole_loses_nothing() {
    for (op, kind) in [
        (FsOp::CreateTmp, FaultKind::Eio),
        (FsOp::WriteTmp, FaultKind::Eio),
        (FsOp::WriteTmp, FaultKind::PartialWriteEio { prefix_bytes: 1 }),
        (FsOp::WriteTmp, FaultKind::PartialWriteEio { prefix_bytes: 300 }),
        (FsOp::SyncTmp, FaultKind::Eio),
        (FsOp::Rename, FaultKind::Eio),
    ] {
        let fs = Arc::new(FaultFs::os());
        let (mut hub, _rx, home) = hub_with("tr-compact", fs.clone());
        live_turn(&mut hub);
        for i in 0..5 {
            start(&mut hub, &format!("c{i}"));
            finish(&mut hub, &format!("c{i}"), &prose(i, 200));
        }
        fs.add_rule(FaultRule { op: Some(op), path_contains: Some("transcript.jsonl".into()), after_hits: 0, fail_count: None, kind });
        turn_end(&mut hub);
        let items = memory(&mut hub);
        assert!(items.iter().any(|i| i.report().is_some()));
        assert!(marked(&raw(&hub)));
        assert_eq!(hub.store.transcript(S, T), items, "{op:?} {kind:?}: a file that could not be rewritten still reads right");
        fs.clear_rules();
        crash(hub);
        let (mut hub, _rx) = open_hub(&home, Arc::new(OsFs));
        hub.open_project(S);
        assert_eq!(memory(&mut hub)[..items.len()], items[..], "{op:?} {kind:?}");
        assert!(!marked(&raw(&hub)));
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn a_revert_after_a_turn_of_replaced_rows_restores_the_checkpoint() {
    let fs = Arc::new(FaultFs::os());
    let (mut hub, _rx, home) = hub_with("tr-revert", fs.clone());
    live_turn(&mut hub);
    start(&mut hub, "a");
    finish(&mut hub, "a", "one");
    turn_end(&mut hub);
    hub.flush_checkpoints_for(S, T);
    let at_first = memory(&mut hub);
    let cp = hub.checkpoints(S, T).last().unwrap().clone();
    live_turn(&mut hub);
    start(&mut hub, "b");
    finish(&mut hub, "b", "two");
    // Refused while the turn runs, and nothing changes.
    let mid = raw(&hub);
    hub.revert(S, T, cp.id, RevertWhat::Chat);
    assert_eq!(raw(&hub), mid);
    turn_end(&mut hub);
    // The save of the reverted transcript fails: later rows must not land on the old file.
    fs.add_rule(FaultRule { op: Some(FsOp::Rename), path_contains: Some("/transcript.jsonl".into()), after_hits: 0, fail_count: Some(1), kind: FaultKind::Eio });
    hub.revert(S, T, cp.id, RevertWhat::Chat);
    fs.clear_rules();
    let items = memory(&mut hub);
    assert_eq!(items[..cp.transcript_n as usize], at_first[..cp.transcript_n as usize]);
    assert!(!items.iter().any(|i| i.text() == "two"));
    live_turn(&mut hub);
    start(&mut hub, "c");
    finish(&mut hub, "c", "three");
    let items = memory(&mut hub);
    assert_eq!(hub.store.transcript(S, T), items);
    turn_end(&mut hub);
    assert_eq!(raw(&hub), whole(&memory(&mut hub)));
    for c in hub.checkpoints(S, T) {
        let copy = hub.store.thread_dir(S, T).join(format!("checkpoints/{:04}.transcript.jsonl", c.id));
        assert!(!marked(&std::fs::read(copy).unwrap_or_default()));
    }
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_message_is_synced_as_sending_before_the_send_and_as_sent_after() {
    let fs = Arc::new(FaultFs::os().with_tracing());
    let (mut hub, _rx, home) = hub_with("tr-sync", fs.clone());
    live_turn(&mut hub);
    start(&mut hub, "a");
    let ops = |fs: &FaultFs| fs.trace().iter().filter(|e| e.path.to_string_lossy().contains("/transcript.jsonl")).map(|e| e.op).collect::<Vec<_>>();
    fs.clear_trace();
    hub.send_to_thread(S, T, "please fix it");
    assert_eq!(ops(&fs), [FsOp::Append, FsOp::SyncAppend, FsOp::CreateTmp, FsOp::WriteTmp, FsOp::SyncTmp, FsOp::Rename, FsOp::Append, FsOp::SyncAppend]);
    // An older Loom that opens the file after a crash here sees `sending`: it does not send again.
    let n = memory(&mut hub).last().unwrap().n;
    let old = old_loom(&raw(&hub));
    assert_eq!(old.iter().filter_map(TranscriptItem::delivery).collect::<Vec<_>>(), [Delivery::Sending]);
    assert!(matches!(old.last().unwrap().body, Item::Unknown(_)));
    assert_eq!(user(&mut hub, n), Some(Delivery::Sent));
    // What it keeps and writes back still reads right here.
    let mut back = Vec::new();
    for i in &old {
        back.extend((i.line().unwrap() + "\n").into_bytes());
    }
    assert_eq!(back, raw(&hub));
    // A tool result is one append, synced with every row before it: a power loss takes no more than
    // it did when each result wrote the whole file. The turn's end writes and syncs it whole.
    fs.clear_trace();
    finish(&mut hub, "a", "ok");
    assert_eq!(ops(&fs), [FsOp::Append, FsOp::SyncAppend]);
    fs.clear_trace();
    turn_end(&mut hub);
    assert_eq!(ops(&fs)[..4], [FsOp::CreateTmp, FsOp::WriteTmp, FsOp::SyncTmp, FsOp::Rename]);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_tool_that_reports_again_and_again_cannot_grow_the_file_without_bound() {
    let (mut hub, _rx, home) = hub_with("tr-bound", Arc::new(OsFs));
    live_turn(&mut hub);
    start(&mut hub, "a");
    let out = prose(1, 300_000);
    finish(&mut hub, "a", &out);
    let row = whole(&memory(&mut hub)).len();
    let (mut max, bound) = (0, 4 * 1024 * 1024 + 3 * row);
    for _ in 0..2 * bound / row {
        finish(&mut hub, "a", &out);
        max = max.max(std::fs::metadata(path(&hub)).unwrap().len() as usize);
    }
    assert!((bound / 2..bound).contains(&max), "{max}");
    assert_eq!(hub.store.transcript(S, T), memory(&mut hub));
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn reading_replaced_rows_keeps_places_strangers_and_shared_numbers() {
    let read = |s: &str| fold_transcript(s.as_bytes()).0.into_owned();
    let row = |n: u64, t: &str| format!("{{\"n\":{n},\"ts\":1,\"kind\":\"assistant\",\"text\":\"{t}\"}}\n");
    let re = |n: u64, t: &str| row(n, t).replacen('{', "{\"supersedes\":true,", 1);
    // In place, the last one wins.
    assert_eq!(read(&[row(1, "a"), row(2, "b"), re(1, "c"), row(3, "d"), re(1, "e")].concat()), [row(1, "e"), row(2, "b"), row(3, "d")].concat());
    // Rows that share a number without the mark are all kept; the mark means the newest of them.
    assert_eq!(read(&[row(1, "a"), row(1, "b")].concat()), [row(1, "a"), row(1, "b")].concat());
    assert_eq!(read(&[row(1, "a"), row(1, "b"), re(1, "c")].concat()), [row(1, "a"), row(1, "c")].concat());
    // A row a newer Loom replaced, of a kind this one does not know.
    let odd = |s: &str| format!("{{\"n\":2,\"ts\":1,\"kind\":\"hologram\",\"state\":\"{s}\"}}\n");
    assert_eq!(read(&[row(1, "a"), odd("on"), row(3, "b"), odd("off").replacen('{', "{\"supersedes\":true,", 1)].concat()), [row(1, "a"), odd("off"), row(3, "b")].concat());
    // The row it replaces never reached the disk.
    assert_eq!(read(&[row(1, "a"), row(3, "c"), re(2, "b"), re(3, "d"), re(2, "e")].concat()), [row(1, "a"), row(2, "e"), row(3, "d")].concat());
    // A file without the mark is read as it is, blank lines and all, and so is the mark in a text.
    let plain = format!("\n{}{}", row(1, "{\\\"supersedes\\\":true,"), "torn");
    assert_eq!(read(&plain), plain);
    // A row cut inside a character spoils only its own line.
    let mut cut = [row(1, "a"), row(2, "日本")].concat().into_bytes();
    cut.truncate(cut.len() - 5);
    cut.extend(format!("\n{}", row(3, "c")).into_bytes());
    let (text, _) = fold_transcript(&cut);
    let rows: Vec<TranscriptItem> = read_rows_from_str(&text);
    assert_eq!((rows[0].text(), rows.len(), rows[2].text()), ("a", 3, "c"));
}

#[test]
fn every_reader_sees_replaced_rows_once() {
    let (mut hub, _rx, home) = hub_with("tr-readers", Arc::new(OsFs));
    live_turn(&mut hub);
    hub.send_to_thread(S, T, "needle in the message");
    start(&mut hub, "a");
    event(&mut hub, AgentEvent::ToolFinished { id: "a".into(), is_error: true, excerpt: "test it_adds ... FAILED\n\nfailures:\n    it_adds\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n".into(), duration_ms: None, exit_code: Some(101) });
    assert!(marked(&raw(&hub)));
    let dir = hub.store.thread_dir(S, T);
    let hits = |hub: &Hub| crate::search::search_project(&hub.store, S, &[(T.into(), "Fix it".into())], "needle", 9, || false).unwrap().hits.len();
    let (found, failures) = (hits(&hub), crate::artifacts::collect_failures(&dir));
    assert_eq!(found, 1);
    assert!(!failures.is_empty(), "the finished result, not the running row, is read");
    let items = memory(&mut hub);
    write_rows(&path(&hub), &items).unwrap();
    assert_eq!(read_rows::<TranscriptItem>(&path(&hub)), items);
    assert_eq!((hits(&hub), crate::artifacts::collect_failures(&dir)), (found, failures));
    let _ = std::fs::remove_dir_all(home);
}

/// What saving a thread's transcript costs through the hub: bytes, syncs and time per tool result,
/// for whole threads, and to read one back. Prints; asserts only that nothing was lost.
/// `cargo test -p loom-core --lib --profile bench-ui transcript_bench -- --ignored --nocapture --test-threads=1`
mod bench {
    use super::{assistant, finish, hub_with, live_turn, prose, start, turn_end};
    use super::super::*;
    use crate::store::{OsFs, StagedFile};
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    #[derive(Debug, Default)]
    struct Counts {
        bytes: AtomicU64,
        syncs: AtomicU64,
    }
    #[derive(Clone, Debug, Default)]
    struct CountFs(Arc<Counts>);
    struct CountStaged(Box<dyn StagedFile>, Arc<Counts>);

    impl CountFs {
        fn take(&self) -> (u64, u64) {
            (self.0.bytes.swap(0, Relaxed), self.0.syncs.swap(0, Relaxed))
        }
    }
    fn is_transcript(p: &Path) -> bool {
        p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("transcript.jsonl"))
    }
    impl StagedFile for CountStaged {
        fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
            self.1.bytes.fetch_add(b.len() as u64, Relaxed);
            self.0.write_all(b)
        }
        fn sync(&mut self) -> io::Result<()> {
            self.1.syncs.fetch_add(1, Relaxed);
            self.0.sync()
        }
    }
    /// Counts what is written to transcripts only.
    impl StoreFs for CountFs {
        fn create_dir_all(&self, p: &Path) -> io::Result<()> {
            OsFs.create_dir_all(p)
        }
        fn create_tmp(&self, p: &Path) -> io::Result<Box<dyn StagedFile>> {
            let f = OsFs.create_tmp(p)?;
            Ok(if is_transcript(p) { Box::new(CountStaged(f, self.0.clone())) } else { f })
        }
        fn rename(&self, a: &Path, b: &Path) -> io::Result<()> {
            OsFs.rename(a, b)
        }
        fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
            OsFs.read(p)
        }
        fn append_line(&self, p: &Path, l: &[u8]) -> io::Result<()> {
            if is_transcript(p) {
                self.0.bytes.fetch_add(l.len() as u64, Relaxed);
            }
            OsFs.append_line(p, l)
        }
        fn remove_file(&self, p: &Path) -> io::Result<()> {
            OsFs.remove_file(p)
        }
        fn sync_appended(&self, p: &Path) -> io::Result<()> {
            if is_transcript(p) {
                self.0.syncs.fetch_add(1, Relaxed);
            }
            OsFs.sync_appended(p)
        }
    }

    fn ms(t: Instant) -> f64 {
        t.elapsed().as_secs_f64() * 1e3
    }
    fn mid(mut v: Vec<f64>) -> String {
        v.sort_by(f64::total_cmp);
        format!("{:.3} ({:.3})", v[v.len() / 2], v[0])
    }
    /// Half commands with 0.2 to 6 KB of output, half short reads.
    fn output(i: u64) -> String {
        prose(i, if i.is_multiple_of(2) { 200 + (i as usize * 997) % 5800 } else { 380 })
    }

    #[test]
    #[ignore = "bench"]
    fn transcript_bench_tool() {
        for rows in [40u64, 400, 2000, 8000] {
            let fs = CountFs::default();
            let (mut hub, rx, home) = hub_with("bench-tool", Arc::new(fs.clone()));
            let items: Vec<TranscriptItem> = (1..=rows).map(|n| TranscriptItem { n, ts: 1, body: if n % 4 == 0 { Item::Assistant { text: prose(n, 350) } } else { Item::Tool(ToolCall { text: output(n), tool: "Bash".into(), id: format!("old{n}"), status: ToolStatus::Ok, detail: "ls".into(), step: String::new(), duration_ms: Some(4), exit_code: Some(0) }) } }).collect();
            store::write_rows(&hub.store.transcript_path("demo", "t-0001"), &items).unwrap();
            live_turn(&mut hub);
            let _ = hub.rt("demo", "t-0001");
            let (mut took, mut wrote) = (Vec::new(), (0, 0));
            for i in 0..31 {
                start(&mut hub, &format!("x{i}"));
                fs.take();
                let t = Instant::now();
                finish(&mut hub, &format!("x{i}"), &prose(i, 1500));
                took.push(ms(t));
                wrote = fs.take();
                while rx.try_recv().is_ok() {}
            }
            println!("TOOL rows={rows} finish_ms={} bytes={} fsync={}", mid(took), wrote.0, wrote.1);
            let _ = std::fs::remove_dir_all(home);
        }
    }

    #[test]
    #[ignore = "bench"]
    fn transcript_bench_life() {
        const ALL: u64 = u64::MAX;
        for (calls, per_turn) in [(400u64, 10u64), (400, 40), (400, ALL), (1000, 10), (1000, 40), (1000, ALL), (3000, 40)] {
            let fs = CountFs::default();
            let (mut hub, rx, home) = hub_with("bench-life", Arc::new(fs.clone()));
            live_turn(&mut hub);
            turn_end(&mut hub);
            let path = hub.store.transcript_path("demo", "t-0001");
            let reload = |hub: &Hub| mid((0..9).map(|_| { let t = Instant::now(); assert_eq!(hub.store.transcript("demo", "t-0001").len(), hub.projects["demo"].rt["t-0001"].items.len()); ms(t) }).collect());
            let (mut turn_ms, mut end_ms, mut mid_turn) = (0.0, Vec::new(), String::new());
            fs.take();
            for i in 0..calls {
                if i % per_turn == 0 {
                    // A message waits for the last turn's checkpoint, which is not what is measured.
                    hub.flush_checkpoints_for("demo", "t-0001");
                    let t = Instant::now();
                    hub.send_to_thread("demo", "t-0001", "please also check the docs");
                    turn_ms += ms(t);
                    assert!(hub.projects["demo"].live["t-0001"].in_turn, "the message starts a turn");
                }
                let t = Instant::now();
                start(&mut hub, &format!("a{i}"));
                finish(&mut hub, &format!("a{i}"), &output(i));
                if i % 3 == 0 {
                    assistant(&mut hub, &prose(i, 350));
                }
                turn_ms += ms(t);
                if i + 1 == calls {
                    mid_turn = reload(&hub);
                }
                if i % per_turn == per_turn - 1 || i + 1 == calls {
                    let t = Instant::now();
                    turn_end(&mut hub);
                    end_ms.push(ms(t));
                }
                while rx.try_recv().is_ok() {}
            }
            let (bytes, syncs) = fs.take();
            let size = std::fs::metadata(&path).unwrap().len();
            let mut buf = Vec::new();
            let scan = mid((0..9).map(|_| { let t = Instant::now(); std::hint::black_box(maint::scan_transcript_into(&path, StateKind::Idle, &mut buf)); ms(t) }).collect());
            let all_ends: f64 = end_ms.iter().sum();
            println!("LIFE calls={calls} per_turn={} file_kb={} written_mb={:.2} fsync={syncs} total_ms={:.0} turn_end_ms={} reload_ms={} reload_mid_turn_ms={mid_turn} launch_scan_ms={scan}", if per_turn == ALL { "all".into() } else { per_turn.to_string() }, size / 1024, bytes as f64 / 1048576.0, turn_ms + all_ends, mid(end_ms), reload(&hub));
            let _ = std::fs::remove_dir_all(home);
        }
    }
}
