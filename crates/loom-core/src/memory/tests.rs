use super::curation::*;
use super::format::*;
use super::paths::*;
use super::types::*;
use std::collections::HashSet;
use super::*;
use crate::store::temp_home;

fn mem(tag: &str) -> Memory {
    let m = Memory::new(temp_home(tag).join("memory"));
    m.ensure().unwrap();
    m
}

#[test]
fn remember_writes_a_section_an_index_line_and_history() {
    let m = mem("mem1");
    m.remember_with_meta("decisions.md", "Release moved to Friday", "The release moved from Wed to Fri.", MemoryKind::Decision, SectionMeta { hook: Some("release day"), ..Default::default() }, 10).unwrap();
    assert!(m.read("decisions.md").contains("## Release moved to Friday"));
    assert!(m.index().contains("- [Release moved to Friday](decisions.md#release-moved-to-friday) — release day"));
    assert_eq!(m.history_len(), 0, "a first write has nothing to snapshot");
    m.remember_with_meta("decisions.md", "release  moved to friday", "Now Saturday.", MemoryKind::Decision, SectionMeta::default(), 11).unwrap();
    assert_eq!(m.sections("decisions.md").len(), 1, "same normalized title replaces");
    assert!(m.read("decisions.md").contains("Now Saturday."));
    assert_eq!(m.history_len(), 1);
}

#[test]
fn undo_restores_the_previous_file_and_index() {
    let m = mem("mem2");
    m.remember_with_meta("pitfalls.md", "TZ", "Tests need TZ=UTC", MemoryKind::Pitfall, SectionMeta::default(), 1).unwrap();
    m.remember_with_meta("pitfalls.md", "TZ", "WRONG", MemoryKind::Pitfall, SectionMeta::default(), 2).unwrap();
    assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
    assert!(m.read("pitfalls.md").contains("Tests need TZ=UTC"));
    assert!(m.index().contains("Tests need TZ=UTC"));
}

#[test]
fn forget_removes_the_entry_and_tombstones_it() {
    let m = mem("mem3");
    m.remember_with_meta("decisions.md", "Friday", "x", MemoryKind::Decision, SectionMeta::default(), 1).unwrap();
    assert_eq!(m.forget(None, "friday", 2).unwrap(), 1);
    assert!(!m.index().contains("Friday"));
    assert!(m.is_tombstoned("Friday"));
    // A thread re-proposing the forgotten fact is dropped at the door...
    m.push_candidate(&Candidate { thread: "t-0001".into(), title: "Friday".into(), kind: MemoryKind::Decision, content: "x".into(), ts: 3, ..Default::default() }).unwrap();
    assert!(m.peek_inbox(9).is_empty());
    // ...but an explicit remember clears the tombstone.
    m.remember_with_meta("decisions.md", "Friday", "back", MemoryKind::Decision, SectionMeta::default(), 4).unwrap();
    assert!(!m.is_tombstoned("Friday"));
}

#[test]
fn non_ascii_file_names_do_not_panic_and_inbox_peek_leaves_candidates_in_place() {
    let m = mem("mem6");
    std::fs::write(m.dir.join("ñotes.md"), "## Uno\n\ncontenido\n").unwrap();
    assert_eq!(m.forget(Some("ñotes.md"), "Dos", 1).unwrap(), 0);
    assert_eq!(m.forget(Some("ñotes.md"), "Uno", 2).unwrap(), 1);
    for t in ["A", "B", "C"] {
        m.push_candidate(&Candidate { thread: "t-0001".into(), title: t.into(), kind: MemoryKind::Pitfall, content: "x".into(), ts: 1, ..Default::default() }).unwrap();
    }
    assert_eq!(m.peek_inbox(2).len(), 2);
    assert_eq!(m.peek_inbox(9).len(), 3, "peeking removes nothing");
    m.drop_inbox(2);
    assert_eq!(m.peek_inbox(9).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["C"]);
    m.drop_inbox(5);
    assert!(m.peek_inbox(9).is_empty());
}

#[test]
fn urgent_inbox_peek_and_drop_preserve_routine_candidates() {
    let m = mem("mem-urgent");
    let push = |title: &str, kind: MemoryKind| {
        m.push_candidate(&Candidate {
            thread: "t-0001".into(),
            title: title.into(),
            kind,
            content: "body".into(),
            paths: Vec::new(),
            rejected_alternatives: Vec::new(),
            source: None,
            verified: None,
            ts: 1,
            ..Default::default()
        })
        .unwrap();
    };
    push("Routine decision", MemoryKind::Decision);
    push("Urgent pitfall 1", MemoryKind::Pitfall);
    push("Routine ref", MemoryKind::Reference);
    push("Urgent pitfall 2", MemoryKind::Pitfall);

    let urgent = m.peek_urgent_inbox_after(0, 1);
    assert_eq!(urgent.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Urgent pitfall 1"]);
    m.drop_urgent_inbox_after(0, 1);
    assert_eq!(
        m.peek_inbox(9).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["Routine decision", "Routine ref", "Urgent pitfall 2"]
    );
    m.drop_urgent_inbox_after(0, 5);
    assert_eq!(
        m.peek_inbox(9).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["Routine decision", "Routine ref"]
    );

    // Snapshot-scoped peek/drop leaves the curator's leading prefix intact while draining
    // newly appended urgent pitfalls after the snapshot boundary.
    push("Urgent after snapshot", MemoryKind::Pitfall);
    assert_eq!(
        m.peek_urgent_inbox_after(2, 5).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["Urgent after snapshot"]
    );
    m.drop_urgent_inbox_after(2, 1);
    assert_eq!(
        m.peek_inbox(9).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["Routine decision", "Routine ref"]
    );
}

#[test]
fn dedupe_candidates_merges_parallel_thread_overlap() {
    let cands = vec![
        Candidate {
            thread: "t-0001".into(),
            title: "Use WAL mode".into(),
            kind: MemoryKind::Decision,
            content: "Enable WAL".into(),
            paths: vec!["crates/db/**".into()],
            rejected_alternatives: vec!["Rollback journal".into()],
            ts: 100,
            ..Default::default()
        },
        Candidate {
            thread: "t-0002".into(),
            title: "use  wal mode".into(),
            kind: MemoryKind::Decision,
            content: "Enable WAL for concurrent readers".into(),
            paths: vec!["crates/store/**".into(), "crates/db/**".into()],
            rejected_alternatives: vec!["Memory journal".into()],
            ts: 110,
            ..Default::default()
        },
        Candidate {
            thread: "t-0003".into(),
            title: "Prefer pnpm".into(),
            kind: MemoryKind::Preference,
            content: "Use pnpm".into(),
            ts: 105,
            ..Default::default()
        },
    ];
    let deduped = dedupe_candidates(&cands);
    assert_eq!(deduped.len(), 2);
    assert_eq!(deduped[0].thread, "t-0001, t-0002");
    assert_eq!(deduped[0].content, "Enable WAL for concurrent readers");
    assert_eq!(deduped[0].paths, vec!["crates/db/**", "crates/store/**"]);
    assert_eq!(deduped[0].rejected_alternatives, vec!["Rollback journal", "Memory journal"]);
    assert_eq!(deduped[1].title, "Prefer pnpm");
}

#[test]
fn file_names_from_the_model_cannot_escape_the_memory_folder() {
    assert_eq!(safe_file(Some("../../etc/passwd"), None), "passwd.md");
    assert_eq!(safe_file(Some("MEMORY.md"), Some(&MemoryKind::Pitfall)), "pitfalls.md");
    assert_eq!(safe_file(None, Some(&MemoryKind::Decision)), "decisions.md");
    assert_eq!(safe_file(Some("Team Notes.md"), None), "team-notes.md");
    assert_eq!(safe_file(Some(""), None), "reference.md");
}

#[test]
fn update_block_lists_added_and_removed_lines() {
    let old = "# Project memory\n\n- [A](a.md#a) — one\n- [B](a.md#b) — two\n";
    let new = "# Project memory\n\n- [A](a.md#a) — one\n- [C](a.md#c) — three\n";
    let b = update_block(old, new).unwrap();
    assert!(b.contains("added: [C](a.md#c) — three"));
    assert!(b.contains("removed: [B](a.md#b) — two"));
    assert!(update_block(old, old).is_none());
}

#[test]
fn user_edits_reindex_and_are_undoable() {
    let m = mem("mem5");
    m.write_file("reference.md", "# Reference\n\n## Staging URL\n\nhttps://staging.example\n", 1).unwrap();
    assert!(m.index().contains("[Staging URL](reference.md#staging-url) — https://staging.example"));
    m.delete_file("reference.md", 2).unwrap();
    assert!(!m.index().contains("Staging"));
    m.undo().unwrap();
    assert!(m.index().contains("Staging"));
}

#[test]
fn memory_kinds_round_trip_and_an_unknown_word_is_kept() {
    for k in [MemoryKind::Decision, MemoryKind::Requirement, MemoryKind::Pitfall, MemoryKind::Preference, MemoryKind::Reference, MemoryKind::Unset, MemoryKind::Other("lesson".into())] {
        assert_eq!(serde_json::from_value::<MemoryKind>(serde_json::to_value(&k).unwrap()).unwrap(), k);
    }
    assert_eq!(MemoryKind::parse("lesson").as_str(), "lesson");
    assert_eq!(MemoryKind::parse(""), MemoryKind::Unset);
    // A candidate an older build queued with a word of its own still loads.
    let c: Candidate = serde_json::from_str(r#"{"thread":"t-0001","title":"T","kind":"lesson","content":"x","ts":1}"#).unwrap();
    assert_eq!(c.kind, MemoryKind::Other("lesson".into()));
    assert_eq!(safe_file(None, Some(&c.kind)), "reference.md");
}

#[test]
fn glob_matching_handles_wildcards_braces_dirs_and_abs_paths() {
    assert!(glob_match("crates/loom-core/src/memory.rs", "crates/loom-core/src/memory.rs"));
    assert!(glob_match("crates/loom-core/src/*.rs", "crates/loom-core/src/memory.rs"));
    assert!(!glob_match("crates/loom-core/src/*.rs", "crates/loom-core/src/hub/threads.rs"));
    assert!(glob_match("crates/loom-core/**", "crates/loom-core/Cargo.toml"));
    assert!(glob_match("crates/loom-core/**", "crates/loom-core/src/hub/threads.rs"));
    assert!(glob_match("**/memory.rs", "memory.rs"));
    assert!(glob_match("**/memory.rs", "crates/loom-core/src/memory.rs"));
    assert!(glob_match("crates/**/hub/*.rs", "crates/loom-core/src/hub/threads.rs"));
    assert!(glob_match("crates/loom-core/src/?.rs", "crates/loom-core/src/a.rs"));
    assert!(glob_match("crates/loom-core/src/hub/{threads,maint,mod}.rs", "crates/loom-core/src/hub/maint.rs"));
    assert!(!glob_match("crates/loom-core/src/hub/{threads,maint,mod}.rs", "crates/loom-core/src/hub/coord.rs"));
    assert!(glob_match("crates/loom-core/src/hub/", "crates/loom-core/src/hub/threads.rs"));
    assert!(glob_match("crates/loom-core/src/memory.rs", "/Users/dev/loom/crates/loom-core/src/memory.rs"));
    assert!(glob_match("./crates/loom-core/src/memory.rs", "crates\\loom-core\\src\\memory.rs"));
    assert!(!glob_match("", "crates/loom-core/src/memory.rs"));
}

#[test]
fn extract_paths_finds_repo_paths_and_skips_urls_numbers_and_skills() {
    let prompt = "Loom's MEMORY.md is 41.7 KB (5.2x in `crates/loom-core/src/memory.rs`) and (crates/loom-core/src/hub/threads.rs:2811). See https://example.com/a/b.rs, /audit-session, @t-0170, v0.6.0, and /Users/dev/loom/scripts/verify.py.";
    let paths = extract_paths(prompt);
    assert!(paths.contains(&"MEMORY.md".to_owned()), "{paths:?}");
    assert!(paths.contains(&"crates/loom-core/src/memory.rs".to_owned()), "{paths:?}");
    assert!(paths.contains(&"crates/loom-core/src/hub/threads.rs".to_owned()), "{paths:?}");
    assert!(paths.contains(&"/Users/dev/loom/scripts/verify.py".to_owned()), "{paths:?}");
    assert!(!paths.iter().any(|p| p.contains("example.com") || p == "41.7" || p == "0.6.0" || p == "/audit-session"), "{paths:?}");
}

#[test]
fn scoped_paths_and_rejected_alternatives_round_trip_and_sanitize() {
    let m = mem("mem_scoped_rt");
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Path-scoped memory",
        "Entries carry optional paths and rejected_alternatives.",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("scope memory by path globs"),
            paths: &["crates/loom-core/src/memory.rs".into(), "crates/loom-core/src/hub/{threads,coord}.rs".into()],
            rejected_alternatives: &["SQLite index, which breaks plain-Markdown undo".into(), "Drop old entries | loses history".into()],
            ..Default::default()
        },
        None,
        10,
    )
    .unwrap();

    let secs = m.sections("decisions.md");
    assert_eq!(secs.len(), 1);
    assert_eq!(secs[0].paths, vec!["crates/loom-core/src/memory.rs", "crates/loom-core/src/hub/{threads,coord}.rs"]);
    assert_eq!(secs[0].rejected_alternatives, vec!["SQLite index, which breaks plain-Markdown undo", "Drop old entries / loses history"]);

    let idx = m.index();
    assert!(idx.contains("(rejected: SQLite index, which breaks plain-Markdown undo; Drop old entries / loses history)"), "{idx}");
    assert!(idx.contains("[paths: crates/loom-core/src/memory.rs, crates/loom-core/src/hub/{threads,coord}.rs]"), "{idx}");

    // Legacy unscoped entry keeps exact original comment and index format.
    m.remember_with_meta("decisions.md", "Global rule", "Keep it simple.", MemoryKind::Decision, SectionMeta { hook: Some("applies everywhere"), ..Default::default() }, 11).unwrap();
    let raw = m.read("decisions.md");
    assert!(raw.contains("<!-- loom: kind=decision; hook=applies everywhere -->"), "{raw}");
}

#[test]
fn brief_index_prioritizes_matching_scoped_entries_and_enforces_8kb_budget() {
    let m = mem("mem_brief_budget");
    // Seed >40 KB of unscoped global entries (simulating a 41.7 KB MEMORY.md).
    let mut big = String::from("# Decisions\n");
    for i in 0..260 {
        big.push_str(&format!(
            "\n## Global decision {i:03} with a descriptive title for budget testing\n<!-- loom: kind=decision; hook=Detailed summary of global decision {i:03} that takes up realistic index budget space in MEMORY.md -->\n\nBody {i}.\n"
        ));
    }
    m.write_file("decisions.md", &big, 1).unwrap();
    assert!(m.index().chars().count() > 40_000, "index should exceed 40 KB: {}", m.index().chars().count());
    assert!(m.over_budget());

    // Add a matching path-scoped pitfall and an unrelated path-scoped pitfall.
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Memory index must stay bounded",
        "Use brief_index with INDEX_MAX_CHARS.",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("never inject unbounded MEMORY.md into worker briefs"),
            paths: &["crates/loom-core/src/memory.rs".into(), "crates/loom-core/src/hub/**".into()],
            rejected_alternatives: &["Raise INDEX_MAX_CHARS to 50 KB".into()],
            ..Default::default()
        },
        None,
        2,
    )
    .unwrap();
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Theme dark mode override",
        "Unrelated UI pitfall.",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("theme.rs dark bg_deep quirk"),
            paths: &["crates/loom-app/src/theme.rs".into()],
            ..Default::default()
        },
        None,
        3,
    )
    .unwrap();

    let brief = m.brief_index(&["crates/loom-core/src/memory.rs".into()], INDEX_MAX_CHARS);
    assert!(brief.chars().count() <= INDEX_MAX_CHARS, "brief exceeded 8 KB budget: {}", brief.chars().count());
    assert!(brief.contains("Memory index must stay bounded"), "matching scoped pitfall must surface ahead of 40 KB global entries:\n{brief}");
    assert!(brief.contains("(rejected: Raise INDEX_MAX_CHARS to 50 KB)"), "rejected_alternatives must surface:\n{brief}");
    assert!(!brief.contains("Theme dark mode override"), "non-matching scoped pitfall must be omitted:\n{brief}");
    assert!(brief.contains("1 path-scoped") && brief.contains("over budget") && brief.contains("MEMORY.md"), "{brief}");

    // A thread working on theme.rs sees the theme pitfall, not the memory.rs pitfall.
    let ui_brief = m.brief_index(&["crates/loom-app/src/theme.rs".into()], INDEX_MAX_CHARS);
    assert!(ui_brief.chars().count() <= INDEX_MAX_CHARS);
    assert!(ui_brief.contains("Theme dark surface") || ui_brief.contains("Theme dark mode override"));
    assert!(!ui_brief.contains("Memory index must stay bounded"));
}

#[test]
fn update_block_scoped_never_reports_removed_for_scope_or_budget_dropouts() {
    let m = mem("mem_update_scoped");
    for i in 0..20 {
        m.remember_with_meta("decisions.md", &format!("Global {i:02}"), "body", MemoryKind::Decision, SectionMeta { hook: Some(&format!("global hook {i:02} padding text")), ..Default::default() }, i + 1).unwrap();
    }
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Scoped Hub Rule",
        "detail",
        MemoryKind::Pitfall,
        SectionMeta { hook: Some("hub threads pitfall"), paths: &["crates/loom-core/src/hub/**".into()], ..Default::default() },
        None,
        100,
    )
    .unwrap();

    // Turn 1: small budget with no path match sees the first few global entries.
    let seen1 = m.brief_index(&[], 600);
    // Turn 2: path matches Scoped Hub Rule, pushing the last global entry past the 600-char budget.
    let cur2 = m.brief_index(&["crates/loom-core/src/hub/threads.rs".into()], 600);
    let (block2, seen2) = m.update_block_scoped(&seen1, &cur2);
    let b2 = block2.expect("scoped entry should be added");
    assert!(b2.contains("added:") && b2.contains("Scoped Hub Rule"), "{b2}");
    assert!(!b2.contains("removed:"), "budget eviction must never report removed: {b2}");

    // Turn 3: even if current drops the scoped entry (empty target_paths), it is still in MEMORY.md so never removed.
    let cur3 = m.brief_index(&[], 600);
    let (block3, seen3) = m.update_block_scoped(&seen2, &cur3);
    assert!(block3.is_none(), "scope/budget dropout must emit no update: {block3:?}");

    // Turn 4: genuinely forgetting Scoped Hub Rule DOES report removed:.
    m.forget(Some("pitfalls.md"), "Scoped Hub Rule", 200).unwrap();
    let cur4 = m.brief_index(&["crates/loom-core/src/hub/threads.rs".into()], 600);
    let (block4, seen4) = m.update_block_scoped(&seen3, &cur4);
    let b4 = block4.expect("forgotten entry must be reported removed");
    assert!(b4.contains("removed:") && b4.contains("Scoped Hub Rule"), "{b4}");
    assert!(!seen4.contains("Scoped Hub Rule"));
}

#[test]
fn update_block_scoped_never_reports_removed_when_out_of_scope_or_over_budget_entry_is_edited() {
    let m = mem("mem_update_edited_id");
    // Seed global entries plus one scoped entry.
    for i in 0..10 {
        m.remember_with_meta("decisions.md", &format!("Global {i:02}"), "body", MemoryKind::Decision, SectionMeta { hook: Some(&format!("global hook {i:02} padding text")), ..Default::default() }, i + 1).unwrap();
    }
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Scoped Hub Rule",
        "detail",
        MemoryKind::Pitfall,
        SectionMeta { hook: Some("initial hub hook"), paths: &["crates/loom-core/src/hub/**".into()], ..Default::default() },
        None,
        50,
    )
    .unwrap();

    // Thread sees Scoped Hub Rule + newest global entries under a tight 500-char budget.
    let seen1 = m.brief_index(&["crates/loom-core/src/hub/threads.rs".into()], 500);
    assert!(seen1.contains("Scoped Hub Rule") && seen1.contains("Global 09"), "{seen1}");

    // Edit Scoped Hub Rule's hook and rejected_alternatives AND narrow its paths out of scope.
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Scoped Hub Rule",
        "detail",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("tightened hub hook"),
            paths: &["crates/loom-app/src/theme.rs".into()],
            rejected_alternatives: &["Old approach".into()],
            ..Default::default()
        },
        None,
        60,
    )
    .unwrap();
    // Also edit a global entry that was previously seen, then push it over budget with a small cap.
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Global 09",
        "body",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("rewritten global 09 hook"),
            rejected_alternatives: &["Rejected global alt".into()],
            ..Default::default()
        },
        None,
        61,
    )
    .unwrap();

    // Out-of-scope edited entry ("Scoped Hub Rule") must NOT emit `removed:`.
    let cur_out_of_scope = m.brief_index(&["crates/loom-core/src/hub/threads.rs".into()], 500);
    let (block_oos, seen_oos) = m.update_block_scoped(&seen1, &cur_out_of_scope);
    let b = block_oos.expect("Global 09 is in scope and updated");
    assert!(b.contains("added:") && b.contains("rewritten global 09 hook"), "{b}");
    assert!(!b.contains("Scoped Hub Rule"), "out-of-scope edited entry must never emit removed: {b}");

    // Over-budget edited entry ("Global 09" under a 250-char budget after adding a matching scoped entry)
    // must NOT emit `removed:` when rewritten again while over budget.
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Global 09",
        "body",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("third global 09 hook"),
            rejected_alternatives: &["Another rejected alt".into()],
            ..Default::default()
        },
        None,
        62,
    )
    .unwrap();
    let cur_over_budget = m.brief_index(&["crates/loom-app/src/theme.rs".into()], 250);
    assert!(!cur_over_budget.contains("Global 09"), "Global 09 should be pushed past 250-char budget: {cur_over_budget}");
    let (block_ob, _seen_ob) = m.update_block_scoped(&seen_oos, &cur_over_budget);
    let b_ob = block_ob.expect("Scoped Hub Rule now matches theme.rs");
    assert!(b_ob.contains("added:") && b_ob.contains("tightened hub hook"), "{b_ob}");
    assert!(!b_ob.contains("Global 09"), "over-budget edited entry must never emit removed: {b_ob}");
}

fn assert_all_heavy_buckets_keep_reserved_quota() {
    let m2 = mem("mem_quota_all_heavy");
    for (file, kind, prefix) in [
        ("preferences.md", MemoryKind::Preference, "Pref"),
        ("requirements.md", MemoryKind::Requirement, "Req"),
        ("pitfalls.md", MemoryKind::Pitfall, "Pit"),
        ("decisions.md", MemoryKind::Decision, "Dec"),
    ] {
        let mut body = format!("# {prefix}\n");
        for i in 0..80 {
            body.push_str(&format!(
                "\n## {prefix} {i:03} oversized bucket entry\n<!-- loom: kind={}; hook={prefix} entry {i:03} padding text to exceed single bucket quota -->\n\nBody.\n",
                kind.as_str()
            ));
        }
        m2.write_file(file, &body, 1).unwrap();
    }
    for i in 0..40 {
        m2.remember_with_meta_and_tier(
            "reference.md",
            &format!("Scoped {i:02}"),
            "detail",
            MemoryKind::Reference,
            SectionMeta { hook: Some(&format!("scoped entry {i:02} padding text for quota fairness")), paths: &["crates/loom-core/**".into()], ..Default::default() },
            None,
            100 + i,
        )
        .unwrap();
    }
    let heavy_brief = m2.brief_index(&["crates/loom-core/src/memory.rs".into()], INDEX_MAX_CHARS);
    assert!(heavy_brief.chars().count() <= INDEX_MAX_CHARS);
    assert!(heavy_brief.contains("Pref 000"), "preferences must get reserved quota:\n{heavy_brief}");
    assert!(heavy_brief.contains("Req 000"), "requirements must get reserved quota:\n{heavy_brief}");
    assert!(heavy_brief.contains("Scoped 39"), "matching scoped entries must get reserved quota:\n{heavy_brief}");
    assert!(heavy_brief.contains("Pit 079"), "newest pitfalls must get reserved quota:\n{heavy_brief}");
    assert!(heavy_brief.contains("Dec 079"), "newest decisions must get reserved quota:\n{heavy_brief}");
}

#[test]
fn brief_index_reserves_quotas_and_orders_global_pitfalls_and_decisions_newest_first() {
    let m = mem("mem_quota_fairness");
    let mut big_decisions = String::from("# Decisions\n");
    for i in 0..260 {
        big_decisions.push_str(&format!(
            "\n## Decision {i:03} with descriptive title\n<!-- loom: kind=decision; hook=Summary of decision {i:03} taking up realistic space in the memory index -->\n\nBody {i}.\n"
        ));
    }
    m.write_file("decisions.md", &big_decisions, 1).unwrap();
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Decision 000 with descriptive title",
        "Body 0.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("Summary of decision 000 taking up realistic space in the memory index"), ..Default::default() },
        Some(MemoryTier::Core),
        2,
    )
    .unwrap();
    m.remember_with_meta("preferences.md", "Terse replies", "User prefers terse replies.", MemoryKind::Preference, SectionMeta { hook: Some("keep replies short and direct"), ..Default::default() }, 3).unwrap();
    m.remember_with_meta("requirements.md", "Offline tests only", "Use fakeagent.", MemoryKind::Requirement, SectionMeta { hook: Some("never hit real CLIs in tests"), ..Default::default() }, 4).unwrap();
    for i in 0..10 {
        m.remember_with_meta("pitfalls.md", &format!("Pitfall {i:02}"), "detail", MemoryKind::Pitfall, SectionMeta { hook: Some(&format!("pitfall summary {i:02} with context")), ..Default::default() }, 10 + i).unwrap();
    }
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Scoped Memory Rule",
        "detail",
        MemoryKind::Pitfall,
        SectionMeta { hook: Some("specific to memory.rs"), paths: &["crates/loom-core/src/memory.rs".into()], ..Default::default() },
        None,
        30,
    )
    .unwrap();

    let brief = m.brief_index(&["crates/loom-core/src/memory.rs".into()], INDEX_MAX_CHARS);
    assert!(brief.chars().count() <= INDEX_MAX_CHARS, "exceeded budget: {}", brief.chars().count());
    let p_pref = brief.find("Terse replies").expect("preference must not be starved");
    let p_req = brief.find("Offline tests only").expect("requirement must not be starved");
    let p_core = brief.find("Decision 000 with descriptive title").expect("core entry must stay pinned");
    let p_match = brief.find("Scoped Memory Rule").expect("matching path-scoped entry must appear");
    let p_pit_new = brief.find("Pitfall 09").expect("newest pitfall must appear");
    let p_pit_old = brief.find("Pitfall 00").expect("older pitfall fits in quota");
    let p_dec_new = brief.find("Decision 259 with descriptive title").expect("newest decision must appear");
    assert!(p_pref < p_req && p_req < p_core && p_core < p_match && p_match < p_pit_new && p_pit_new < p_pit_old && p_pit_old < p_dec_new, "{brief}");
    assert!(!brief.contains("Decision 001 with descriptive title"), "stale old decisions must not crowd out newer ones:\n{brief}");
    assert_all_heavy_buckets_keep_reserved_quota();
}

#[test]
fn archive_tier_stays_on_disk_but_is_excluded_from_index_and_brief() {
    let m = mem("mem_archive_tier");
    m.remember_with_meta("decisions.md", "Old Historical Choice", "Historical context still searchable on disk.", MemoryKind::Decision, SectionMeta { hook: Some("superseded choice"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("decisions.md", "Current Choice", "Current rule.", MemoryKind::Decision, SectionMeta { hook: Some("active choice"), ..Default::default() }, 2).unwrap();

    // Active entries omit `tier=` for byte-compatibility with legacy files.
    let raw_before = m.read("decisions.md");
    assert!(!raw_before.contains("tier="), "active entries should omit tier=: {raw_before}");

    // Archive the old decision.
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Old Historical Choice",
        "Historical context still searchable on disk.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("superseded choice"), ..Default::default() },
        Some(MemoryTier::Archive),
        3,
    )
    .unwrap();
    let raw_after = m.read("decisions.md");
    assert!(raw_after.contains("<!-- loom: kind=decision; hook=superseded choice; tier=archive -->"), "{raw_after}");
    assert!(raw_after.contains("Historical context still searchable on disk."), "content stays on disk");

    // Sections on disk still parse the archived entry with MemoryTier::Archive.
    let secs = m.sections("decisions.md");
    assert_eq!(secs.len(), 2);
    assert_eq!(secs[0].tier, MemoryTier::Archive);
    assert_eq!(secs[1].tier, MemoryTier::Active);

    // Both MEMORY.md and brief_index exclude archived entries without triggering an omission notice.
    let idx = m.index();
    assert!(!idx.contains("Old Historical Choice"), "MEMORY.md must exclude archive: {idx}");
    assert!(idx.contains("Current Choice"), "{idx}");

    let brief = m.brief_index(&[], INDEX_MAX_CHARS);
    assert!(!brief.contains("Old Historical Choice"), "brief_index must exclude archive: {brief}");
    assert!(brief.contains("Current Choice"), "{brief}");
    assert!(!brief.contains("omitted"), "archived entries should not emit an omission notice: {brief}");

    // Undo restores the previous active state.
    assert_eq!(m.undo().unwrap().as_deref(), Some("decisions.md"));
    assert!(m.index().contains("Old Historical Choice"));
}

#[test]
fn remember_with_meta_and_tier_preserves_existing_archive_and_core_tiers() {
    let m = mem("mem_preserve_tier");
    m.remember_with_meta_and_tier("decisions.md", "Archived Rule", "Original archived body.", MemoryKind::Decision, SectionMeta { hook: Some("old hook"), ..Default::default() }, Some(MemoryTier::Archive), 1).unwrap();
    m.remember_with_meta_and_tier("decisions.md", "Core Rule", "Original core body.", MemoryKind::Decision, SectionMeta { hook: Some("core hook"), ..Default::default() }, Some(MemoryTier::Core), 3).unwrap();

    // Re-remembering an archived entry updates its hook/content without reviving it to Active.
    m.remember_with_meta_and_tier("decisions.md", "Archived Rule", "Updated archived body.", MemoryKind::Decision, SectionMeta { hook: Some("updated archived hook"), ..Default::default() }, None, 5).unwrap();
    // Re-remembering a core entry updates its hook/content without dropping its Core tier.
    m.remember_with_meta_and_tier("decisions.md", "Core Rule", "Updated core body.", MemoryKind::Decision, SectionMeta { hook: Some("updated core hook"), ..Default::default() }, None, 6).unwrap();

    let secs = m.sections("decisions.md");
    let archived = secs.iter().find(|s| s.title == "Archived Rule").unwrap();
    let core = secs.iter().find(|s| s.title == "Core Rule").unwrap();
    assert_eq!(archived.tier, MemoryTier::Archive, "re-remembering must preserve Archive tier");
    assert_eq!(archived.hook, "updated archived hook");
    assert_eq!(archived.content, "Updated archived body.");
    assert_eq!(core.tier, MemoryTier::Core, "re-remembering must preserve Core tier");
    assert_eq!(core.hook, "updated core hook");
    assert_eq!(core.content, "Updated core body.");

    assert!(!m.index().contains("Archived Rule"), "archived entry must stay excluded from MEMORY.md");
    assert!(!m.brief_index(&[], INDEX_MAX_CHARS).contains("Archived Rule"), "archived entry must stay excluded from brief_index");
    assert!(m.index().contains("<!-- loom:core -->\n- [Core Rule](decisions.md#core-rule) — updated core hook\n<!-- /loom:core -->"), "{}", m.index());
}

#[test]
fn remember_with_meta_and_tier_is_a_single_snapshot() {
    let m = mem("mem_single_snap_tier");
    m.remember_with_meta("decisions.md", "Existing", "Initial body.", MemoryKind::Decision, SectionMeta { hook: Some("initial"), ..Default::default() }, 1).unwrap();
    let before_hist = m.history_len();
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Existing",
        "Archived body.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("archived hook"), ..Default::default() },
        Some(MemoryTier::Archive),
        2,
    )
    .unwrap();
    assert_eq!(m.history_len(), before_hist + 1, "setting tier during remember must create only one snapshot");
    assert_eq!(m.sections("decisions.md")[0].tier, MemoryTier::Archive);
    // One undo restores both the prior content and Active tier.
    assert_eq!(m.undo().unwrap().as_deref(), Some("decisions.md"));
    let restored = &m.sections("decisions.md")[0];
    assert_eq!(restored.tier, MemoryTier::Active);
    assert_eq!(restored.content, "Initial body.");
}

#[test]
fn brief_index_pinned_prefix_stays_invariant_when_preferences_overflow_quota() {
    let m = mem("mem_pinned_overflow_stable");
    // Seed 30 preferences (>3.5 KB, far exceeding 10% of 8 KB), 5 requirements, and 2 core entries.
    let mut prefs = String::from("# Preferences\n");
    for i in 0..30 {
        prefs.push_str(&format!(
            "\n## Preference {i:02}\n<!-- loom: kind=preference; hook=User preference {i:02} with enough text to overflow a 10 percent quota -->\n\nBody.\n"
        ));
    }
    m.write_file("preferences.md", &prefs, 1).unwrap();
    for i in 0..5 {
        m.remember_with_meta("requirements.md", &format!("Requirement {i:02}"), "body", MemoryKind::Requirement, SectionMeta { hook: Some(&format!("requirement {i:02} rule")), ..Default::default() }, 10 + i).unwrap();
    }
    m.remember_with_meta_and_tier("decisions.md", "Core Anchor", "body", MemoryKind::Decision, SectionMeta { hook: Some("always pinned at end of prefix"), ..Default::default() }, Some(MemoryTier::Core), 20).unwrap();
    // Start with 100 decisions so brief_index is over budget before and after.
    let mut decs = m.read("decisions.md");
    for i in 0..100 {
        decs.push_str(&format!(
            "\n## Decision {i:03}\n<!-- loom: kind=decision; hook=Decision {i:03} padding text to keep index over budget -->\n\nBody.\n"
        ));
    }
    m.write_file("decisions.md", &decs, 22).unwrap();

    let brief_before = m.brief_index(&[], INDEX_MAX_CHARS);

    // Add many new pitfalls and decisions (changing how much the rest buckets consume).
    for i in 0..25 {
        m.remember_with_meta("pitfalls.md", &format!("New Pitfall {i:02}"), "body", MemoryKind::Pitfall, SectionMeta { hook: Some(&format!("pitfall {i:02} padding text")), ..Default::default() }, 30 + i).unwrap();
    }
    for i in 100..130 {
        m.remember_with_meta("decisions.md", &format!("Decision {i:03}"), "body", MemoryKind::Decision, SectionMeta { hook: Some(&format!("decision {i:03} padding text")), ..Default::default() }, 100 + i).unwrap();
    }

    let brief_after = m.brief_index(&[], INDEX_MAX_CHARS);
    let core_line = "- [Core Anchor](decisions.md#core-anchor) — always pinned at end of prefix\n";
    let end_before = brief_before.find(core_line).expect("core anchor in before") + core_line.len();
    let end_after = brief_after.find(core_line).expect("core anchor in after") + core_line.len();
    assert_eq!(&brief_before[..end_before], &brief_after[..end_after], "pinned prefix must stay byte-identical even when preferences overflow quota");
}

#[test]
fn brief_index_reclaims_leftover_budget_for_large_pinned_buckets_when_other_files_are_sparse() {
    let m = mem("mem_reclaim_leftover_pinned");
    // Seed large preferences (~6.5 KB) + large requirements (~2.2 KB) and only 2 decisions (~200 chars).
    let mut prefs = String::from("# Preferences\n");
    for i in 0..60 {
        prefs.push_str(&format!(
            "\n## Pref {i:02}\n<!-- loom: kind=preference; hook=Detailed user preference {i:02} taking up realistic index space -->\n\nBody.\n"
        ));
    }
    m.write_file("preferences.md", &prefs, 1).unwrap();
    let mut reqs = String::from("# Requirements\n");
    for i in 0..20 {
        reqs.push_str(&format!(
            "\n## Req {i:02}\n<!-- loom: kind=requirement; hook=Mandatory project requirement {i:02} that must not be dropped -->\n\nBody.\n"
        ));
    }
    m.write_file("requirements.md", &reqs, 2).unwrap();
    m.remember_with_meta("decisions.md", "Only Decision 1", "body", MemoryKind::Decision, SectionMeta { hook: Some("first decision"), ..Default::default() }, 3).unwrap();
    m.remember_with_meta("decisions.md", "Only Decision 2", "body", MemoryKind::Decision, SectionMeta { hook: Some("second decision"), ..Default::default() }, 4).unwrap();

    let brief = m.brief_index(&[], INDEX_MAX_CHARS);
    assert!(brief.chars().count() <= INDEX_MAX_CHARS, "exceeded 8 KB budget: {}", brief.chars().count());
    assert!(brief.chars().count() > 6_500, "leftover budget must be reclaimed instead of sitting idle: {}", brief.chars().count());
    assert!(brief.contains("Only Decision 1") && brief.contains("Only Decision 2"), "both decisions must appear:\n{brief}");
    for i in 0..20 {
        assert!(brief.contains(&format!("Req {i:02}")), "requirement {i:02} must not be dropped while budget is unused:\n{brief}");
    }
}

#[test]
fn brief_index_and_memory_index_preserve_cache_stable_prefix_when_new_entries_arrive() {
    let m = mem("mem_cache_prefix");
    m.remember_with_meta("preferences.md", "Use STE100", "Prefer STE100.", MemoryKind::Preference, SectionMeta { hook: Some("short active sentences"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("requirements.md", "No network in tests", "Keep tests offline.", MemoryKind::Requirement, SectionMeta { hook: Some("tests run offline"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta_and_tier("decisions.md", "Core Architecture", "Hub owns all state.", MemoryKind::Decision, SectionMeta { hook: Some("hub is single writer"), ..Default::default() }, Some(MemoryTier::Core), 3).unwrap();
    m.remember_with_meta("decisions.md", "Decision 1", "body", MemoryKind::Decision, SectionMeta { hook: Some("first active decision"), ..Default::default() }, 5).unwrap();

    let brief_before = m.brief_index(&[], INDEX_MAX_CHARS);
    let index_before = m.index();

    // Append new pitfalls and decisions.
    m.remember_with_meta("pitfalls.md", "New Pitfall", "body", MemoryKind::Pitfall, SectionMeta { hook: Some("newly discovered pitfall"), ..Default::default() }, 6).unwrap();
    m.remember_with_meta("decisions.md", "Decision 2", "body", MemoryKind::Decision, SectionMeta { hook: Some("second active decision"), ..Default::default() }, 7).unwrap();

    let brief_after = m.brief_index(&[], INDEX_MAX_CHARS);
    let index_after = m.index();

    let core_line = "- [Core Architecture](decisions.md#core-architecture) — hub is single writer\n";
    let end_brief = brief_before.find(core_line).unwrap() + core_line.len();
    assert_eq!(&brief_before[..end_brief], &brief_after[..end_brief], "brief_index prefix through preferences+requirements+core must stay byte-identical");

    let end_index = index_before.find(core_line).unwrap() + core_line.len();
    assert_eq!(&index_before[..end_index], &index_after[..end_index], "MEMORY.md prefix through preferences+requirements+core must stay byte-identical");
}

#[test]
fn update_block_scoped_is_monotonic_under_recency_eviction_and_archiving() {
    let m = mem("mem_monotonic_updates");
    for i in 0..10 {
        m.remember_with_meta("decisions.md", &format!("Dec {i:02}"), "body", MemoryKind::Decision, SectionMeta { hook: Some(&format!("decision hook {i:02} padding text")), ..Default::default() }, i + 1).unwrap();
    }

    // Turn 1: tight budget shows the newest ~4 decisions (Dec 09, 08, 07, 06).
    let seen1 = m.brief_index(&[], 420);
    assert!(seen1.contains("Dec 09") && seen1.contains("Dec 07"), "{seen1}");

    // Turn 2: adding Dec 10 pushes the oldest visible decision out of the 420-char brief_index.
    m.remember_with_meta("decisions.md", "Dec 10", "body", MemoryKind::Decision, SectionMeta { hook: Some("decision hook 10 padding text"), ..Default::default() }, 20).unwrap();
    let cur2 = m.brief_index(&[], 420);
    let (block2, seen2) = m.update_block_scoped(&seen1, &cur2);
    let b2 = block2.expect("new Dec 10 must be reported added");
    assert!(b2.contains("added:") && b2.contains("Dec 10"), "{b2}");
    assert!(!b2.contains("removed:"), "recency eviction must never report removed: {b2}");

    // Turn 3: archiving Dec 09 excludes it from brief_index but keeps it on disk -> no removed:.
    m.remember_with_meta_and_tier("decisions.md", "Dec 09", "body", MemoryKind::Decision, SectionMeta { hook: Some("decision hook 09 padding text"), ..Default::default() }, Some(MemoryTier::Archive), 21).unwrap();
    let cur3 = m.brief_index(&[], 420);
    assert!(!cur3.contains("Dec 09"), "archived entry leaves brief_index");
    let (block3, seen3) = m.update_block_scoped(&seen2, &cur3);
    if let Some(ref b3) = block3 {
        assert!(!b3.contains("removed:"), "archiving must never report removed: {b3}");
    }

    // Re-running with unchanged state is a no-op (no oscillation).
    let (block_noop, _) = m.update_block_scoped(&seen3, &cur3);
    assert!(block_noop.is_none(), "repeated check must not oscillate: {block_noop:?}");

    // Turn 4: genuinely forgetting Dec 09 DOES emit removed:.
    m.forget(Some("decisions.md"), "Dec 09", 22).unwrap();
    let cur4 = m.brief_index(&[], 420);
    let (block4, seen4) = m.update_block_scoped(&seen3, &cur4);
    let b4 = block4.expect("forgetting must report removed");
    assert!(b4.contains("removed:") && b4.contains("Dec 09"), "{b4}");
    assert!(!seen4.contains("Dec 09"));
}

#[test]
fn brief_index_under_budget_includes_every_entry_without_omission_footer() {
    let m = mem("mem_brief_under_budget");
    m.remember_with_meta("decisions.md", "Alpha decision", "Body A.", MemoryKind::Decision, SectionMeta { hook: Some("first rule"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("pitfalls.md", "Beta pitfall", "Body B.", MemoryKind::Pitfall, SectionMeta { hook: Some("second rule"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta("reference.md", "Gamma ref", "Body C.", MemoryKind::Reference, SectionMeta { hook: Some("third rule"), ..Default::default() }, 3).unwrap();

    let brief = m.brief_index(&[], INDEX_MAX_CHARS);
    assert!(brief.len() <= INDEX_MAX_CHARS);
    assert!(brief.contains("Alpha decision") && brief.contains("Beta pitfall") && brief.contains("Gamma ref"), "{brief}");
    assert!(!brief.contains("omitted"), "under-budget index must not emit an omission footer: {brief}");

    // Priority order places pitfalls ahead of decisions and reference.
    let pos_a = brief.find("Alpha decision").unwrap();
    let pos_b = brief.find("Beta pitfall").unwrap();
    let pos_c = brief.find("Gamma ref").unwrap();
    assert!(pos_b < pos_a && pos_a < pos_c, "expected pitfalls -> decisions -> reference order:\n{brief}");
}

#[test]
fn brief_index_exact_budget_boundary_includes_all_and_one_byte_less_truncates_cleanly() {
    let m = mem("mem_brief_exact_boundary");
    for i in 0..5 {
        m.remember_with_meta(
            "decisions.md",
            &format!("Boundary entry {i:02}"),
            "Body.",
            MemoryKind::Decision,
            SectionMeta { hook: Some(&format!("hook number {i:02} with steady length for exact boundary check")), ..Default::default() },
            i + 1,
        )
        .unwrap();
    }

    let full = m.brief_index(&[], INDEX_MAX_CHARS);
    assert!(!full.contains("omitted"));
    let exact_bytes = full.len();

    // Exact boundary: every entry fits with zero omission footer.
    let at_exact = m.brief_index(&[], exact_bytes);
    assert_eq!(at_exact, full, "exact budget must include every entry without premature truncation");
    assert_eq!(at_exact.len(), exact_bytes);

    // One byte under the full length: must truncate on a line boundary, stay <= budget,
    // and report the exact omitted count.
    let limit = exact_bytes - 1;
    let under_by_one = m.brief_index(&[], limit);
    assert!(under_by_one.len() <= limit, "len={} > {limit}", under_by_one.len());
    let included_count = under_by_one.lines().filter(|l| l.starts_with("- ")).count();
    assert!(included_count > 0 && included_count < 5, "included={included_count}:\n{under_by_one}");
    let omitted_count = 5 - included_count;
    assert!(
        under_by_one.contains(&format!("+{omitted_count} more"))
            && under_by_one.contains(&format!("{omitted_count} over budget"))
            && under_by_one.contains(INDEX),
        "{under_by_one}"
    );

    // Exact boundary when a non-matching path-scoped entry forces a path-scoped footer.
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Unrelated scoped rule",
        "Body.",
        MemoryKind::Pitfall,
        SectionMeta { hook: Some("only for theme.rs"), paths: &["crates/loom-app/src/theme.rs".into()], ..Default::default() },
        None,
        10,
    )
    .unwrap();
    let with_scoped_footer = m.brief_index(&["crates/loom-core/src/memory.rs".into()], INDEX_MAX_CHARS);
    assert!(with_scoped_footer.contains("1 path-scoped") && !with_scoped_footer.contains("over budget"), "{with_scoped_footer}");
    let exact_scoped_bytes = with_scoped_footer.len();
    assert_eq!(
        m.brief_index(&["crates/loom-core/src/memory.rs".into()], exact_scoped_bytes),
        with_scoped_footer,
        "exact budget with path-scoped footer must include all matching/global entries"
    );
}

#[test]
fn brief_index_over_budget_is_deterministic_with_accurate_omitted_count_and_tiny_budget_clamp() {
    let m = mem("mem_brief_over_deterministic");
    let mut big = String::from("# Decisions\n");
    for i in 0..120 {
        big.push_str(&format!(
            "\n## Deterministic decision {i:03} — 日本語\n<!-- loom: kind=decision; hook=Consistent summary text for entry {i:03} with multibyte UTF-8 — 東京 🧵 so bytes exceed 8 KB -->\n\nBody {i}.\n"
        ));
    }
    m.write_file("decisions.md", &big, 1).unwrap();
    assert!(m.index().len() > INDEX_MAX_CHARS);

    let first = m.brief_index(&[], INDEX_MAX_CHARS);
    let second = m.brief_index(&[], INDEX_MAX_CHARS);
    assert_eq!(first, second, "brief_index must be deterministic across calls");
    assert!(first.len() <= INDEX_MAX_CHARS, "byte len={} > {INDEX_MAX_CHARS}", first.len());
    assert!(first.chars().count() <= INDEX_MAX_CHARS);

    let included = first.lines().filter(|l| l.starts_with("- ")).count();
    let omitted = 120 - included;
    assert!(included > 0 && omitted > 0, "included={included} omitted={omitted}");
    assert!(
        first.contains(&format!("(+{omitted} more entries omitted: {omitted} over budget; open {INDEX} for the full index)")),
        "omitted count must match 120 - included ({omitted}):\n{first}"
    );

    // Tiny budgets (including 0, sub-ellipsis, and smaller than the header) never exceed max_bytes.
    assert_eq!(m.brief_index(&[], 0), "");
    for budget in [1, 2, 3, 10] {
        let tiny = m.brief_index(&[], budget);
        assert!(tiny.len() <= budget, "tiny len={} > {budget}: {tiny:?}", tiny.len());
    }
}

#[test]
fn suggest_path_globs_derives_directory_globs_collapses_and_rolls_up() {
    // Multiple files in one directory collapse to one directory glob.
    assert_eq!(
        suggest_path_globs(&[
            "crates/loom-core/src/hub/threads.rs".into(),
            "crates/loom-core/src/hub/maint.rs".into(),
        ]),
        vec!["crates/loom-core/src/hub/**"]
    );

    // Parent directory glob subsumes child directory glob; lockfiles are ignored.
    assert_eq!(
        suggest_path_globs(&[
            "crates/loom-core/src/memory.rs".into(),
            "crates/loom-core/src/hub/threads.rs".into(),
            "Cargo.lock".into(),
        ]),
        vec!["crates/loom-core/src/**"]
    );

    // Distinct crates stay separate and sorted.
    assert_eq!(
        suggest_path_globs(&[
            "crates/loom-core/src/hub/threads.rs".into(),
            "crates/loom-app/src/view/settings.rs".into(),
            "scripts/verify.py".into(),
        ]),
        vec!["crates/loom-app/src/view/**", "crates/loom-core/src/hub/**", "scripts/**"]
    );

    // Many sibling subdirectories under one crate roll up cleanly.
    assert_eq!(
        suggest_path_globs(&[
            "crates/loom-core/src/hub/threads.rs".into(),
            "crates/loom-core/src/coordinator/mod.rs".into(),
            "crates/loom-core/src/store/mod.rs".into(),
            "crates/loom-core/src/checks/mod.rs".into(),
            "crates/loom-core/src/advisor/mod.rs".into(),
        ]),
        vec!["crates/loom-core/src/**"]
    );

    // Root-level files stay exact (never `**`).
    assert_eq!(suggest_path_globs(&["Cargo.toml".into()]), vec!["Cargo.toml"]);
    assert!(suggest_path_globs(&[]).is_empty());
}

#[test]
fn suggest_candidate_paths_scopes_code_kinds_and_keeps_preferences_and_requirements_global() {
    let changed = vec![
        "crates/loom-core/src/hub/threads.rs".to_owned(),
        "crates/loom-core/src/hub/maint.rs".to_owned(),
    ];

    // Decision, Pitfall, and Reference derive directory-level globs from git diff.
    for kind in [MemoryKind::Decision, MemoryKind::Pitfall, MemoryKind::Reference] {
        let paths = suggest_candidate_paths(&kind, &changed, "Hub curation rule", "Some detail", &[]);
        assert_eq!(paths, vec!["crates/loom-core/src/hub/**"], "expected auto-scoping for {kind:?}");
    }

    // Preference and Requirement stay global (empty) even when changed files and content name paths.
    for kind in [MemoryKind::Preference, MemoryKind::Requirement] {
        let paths = suggest_candidate_paths(
            &kind,
            &changed,
            "Always check crates/loom-core/src/hub/threads.rs",
            "Applies to crates/loom-core/src/memory.rs",
            &changed,
        );
        assert!(paths.is_empty(), "{kind:?} must remain global by default, got {paths:?}");
    }

    // Falls back to extracted paths in title/content when worktree_changed is empty.
    let from_text = suggest_candidate_paths(
        &MemoryKind::Pitfall,
        &[],
        "Scene render quirk",
        "Check crates/loom-app/src/scenes.rs and scripts/dist.sh",
        &[],
    );
    assert_eq!(from_text, vec!["crates/loom-app/src/**", "scripts/**"]);
}

#[test]
fn apply_patches_in_batch_applies_add_paths_and_skips_preferences_and_requirements() {
    let m = mem("mem_patches_in_batch");
    m.remember_with_meta(
        "decisions.md",
        "Hub thread reports auto-scope candidates",
        "Implemented in `crates/loom-core/src/hub/threads.rs` and `crates/loom-core/src/hub/maint.rs`.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("auto-scope remember candidates from worktree diff"), ..Default::default() },
        1,
    )
    .unwrap();
    m.remember_with_meta(
        "reference.md",
        "Crate checks module",
        "Uses `loom_core::checks` (not `std::fs` or `serde::Serialize`) and `view/settings.rs`.",
        MemoryKind::Reference,
        SectionMeta { hook: Some("loom_core::checks drives merge safeguards"), ..Default::default() },
        3,
    )
    .unwrap();
    m.remember_with_meta(
        "preferences.md",
        "Short sentences",
        "Even when editing `crates/loom-core/src/memory.rs`, keep prose short.",
        MemoryKind::Preference,
        SectionMeta { hook: Some("write in STE100"), ..Default::default() },
        4,
    )
    .unwrap();
    m.remember_with_meta(
        "requirements.md",
        "Canonical repo only",
        "Enforced by `scripts/check_repo_hygiene.py`.",
        MemoryKind::Requirement,
        SectionMeta { hook: Some("never push to github.com"), ..Default::default() },
        5,
    )
    .unwrap();

    let known_crates = vec!["loom-core".to_owned(), "loom-app".to_owned()];
    // Bare prose crate names do not trigger scoping; explicit `crate::mod` paths do.
    assert!(extract_backfill_globs_for_crates("General rule", "In loom-core and loom-app we keep errors clear.", &known_crates).is_empty());
    assert_eq!(
        extract_backfill_globs_for_crates("Checks API", "See `loom_core::checks` for details.", &known_crates),
        vec!["crates/loom-core/**"]
    );

    let patches = vec![
        MemoryPatch::AddPaths {
            file: "decisions.md".into(),
            title: "Hub thread reports auto-scope candidates".into(),
            paths: vec!["crates/loom-core/src/hub/**".into()],
        },
        MemoryPatch::AddPaths {
            file: "reference.md".into(),
            title: "Crate checks module".into(),
            paths: vec!["**/view/**".into(), "crates/loom-core/**".into()],
        },
        MemoryPatch::AddPaths {
            file: "preferences.md".into(),
            title: "Short sentences".into(),
            paths: vec!["crates/loom-core/src/**".into()],
        },
        MemoryPatch::AddPaths {
            file: "requirements.md".into(),
            title: "Canonical repo only".into(),
            paths: vec!["scripts/**".into()],
        },
    ];

    // Verify JSON wire format of `add_paths` patch operation.
    let json = serde_json::to_value(&patches[0]).unwrap();
    assert_eq!(json["op"], "add_paths");
    assert_eq!(serde_json::from_value::<MemoryPatch>(json).unwrap(), patches[0]);

    // Applying patches updates only allowed files and ignores any attempt to scope preferences/requirements.
    let updated = m.apply_patches_in_batch(&patches, 10, &mut HistoryBatch::new()).unwrap();
    assert_eq!(updated, 2);

    let dec = m.sections("decisions.md");
    assert_eq!(dec[0].paths, vec!["crates/loom-core/src/hub/**"]);
    let ref_sec = m.sections("reference.md");
    assert_eq!(ref_sec[0].paths, vec!["**/view/**", "crates/loom-core/**"]);
    assert!(m.sections("preferences.md")[0].paths.is_empty(), "preferences.md must stay global");
    assert!(m.sections("requirements.md")[0].paths.is_empty(), "requirements.md must stay global");
    assert!(m.index().contains("[paths: crates/loom-core/src/hub/**]"));
    assert!(m.history_len() >= 1);
}

#[test]
fn legacy_unset_kind_entries_inherit_file_category_for_patches() {
    let m = mem("mem_legacy_unset");
    // Legacy sections without `<!-- loom: kind=... -->` parse with `MemoryKind::Unset`.
    m.write_file("decisions.md", "# Decisions\n\n## Legacy hub rule\n\nLives in `crates/loom-core/src/hub/threads.rs`.\n", 1).unwrap();
    m.write_file("preferences.md", "# Preferences\n\n## Legacy pref\n\nMentions `crates/loom-core/src/hub/threads.rs`.\n", 2).unwrap();
    assert_eq!(m.sections("decisions.md")[0].kind, MemoryKind::Unset);
    assert_eq!(m.sections("preferences.md")[0].kind, MemoryKind::Unset);

    let patches = vec![
        MemoryPatch::AddPaths {
            file: "decisions.md".into(),
            title: "Legacy hub rule".into(),
            paths: vec!["crates/loom-core/src/hub/**".into()],
        },
        MemoryPatch::AddPaths {
            file: "preferences.md".into(),
            title: "Legacy pref".into(),
            paths: vec!["crates/loom-core/src/hub/**".into()],
        },
    ];
    assert_eq!(m.apply_patches_in_batch(&patches, 3, &mut HistoryBatch::new()).unwrap(), 1);
    assert_eq!(m.sections("decisions.md")[0].paths, vec!["crates/loom-core/src/hub/**"]);
    assert!(m.sections("preferences.md")[0].paths.is_empty(), "legacy preferences stay global");
}

#[test]
fn hubs_tier_writes_indexes_briefs_and_undoes() {
    let m = mem("mem_hubs_tier");
    safe_hub_file("").unwrap_err();
    safe_hub_file("MEMORY.md").unwrap_err();
    assert_eq!(safe_hub_file("../../etc/Sign at Land.md").unwrap(), "sign-at-land.md");

    let hub_v1 = "# Sign at Land\n<!-- loom: hook=Unsigned worker commits are signed once at Land; paths=crates/loom-core/src/pr.rs -->\n\nSynthesizes [Commits are signed once, at Land](../decisions.md#commits-are-signed-once-at-land).\n";
    assert_eq!(m.write_hub("sign-at-land.md", hub_v1, 10).unwrap(), "sign-at-land.md");
    assert_eq!(m.hub_files(), vec!["sign-at-land.md"]);
    assert!(m.read_hub("sign-at-land").contains("Commits are signed once"));
    assert!(m.index().contains("- [Sign at Land](hubs/sign-at-land.md) — Unsigned worker commits are signed once at Land [paths: crates/loom-core/src/pr.rs]"));

    // Matching path surfaces the scoped hub in brief_index; unrelated path omits it.
    let matching = m.brief_index(&["crates/loom-core/src/pr.rs".into()], INDEX_MAX_CHARS);
    assert!(matching.contains("hubs/sign-at-land.md"), "{matching}");
    let unrelated = m.brief_index(&["crates/loom-app/src/theme.rs".into()], INDEX_MAX_CHARS);
    assert!(!unrelated.contains("hubs/sign-at-land.md") && unrelated.contains("1 path-scoped"), "{unrelated}");

    // Updating and deleting hubs snapshot into .history/ and restore via undo().
    let hub_v2 = "# Sign at Land\n<!-- loom: hook=Updated hub hook -->\n\nUpdated synthesis.\n";
    m.write_hub("sign-at-land.md", hub_v2, 11).unwrap();
    assert!(m.read_hub("sign-at-land.md").contains("Updated synthesis."));
    assert_eq!(m.undo().unwrap().as_deref(), Some("hubs/sign-at-land.md"));
    assert!(m.read_hub("sign-at-land.md").contains("Commits are signed once"));

    assert!(m.delete_hub("sign-at-land.md", 12).unwrap());
    assert!(m.hub_files().is_empty());
    assert!(!m.index().contains("hubs/sign-at-land.md"));
    assert_eq!(m.undo().unwrap().as_deref(), Some("hubs/sign-at-land.md"));
    assert_eq!(m.hub_files(), vec!["sign-at-land.md"]);
}

#[test]
fn hubs_tier_enforces_file_count_and_size_caps() {
    let m = mem("mem_hubs_caps");
    // Single hub exceeding HUB_MAX_CHARS is rejected.
    let too_big = format!("# Giant Hub\n\n{}", "x".repeat(HUB_MAX_CHARS));
    m.write_hub("giant.md", &too_big, 1).unwrap_err();

    // Up to HUBS_MAX_FILES (6) hubs are allowed; a 7th new hub is rejected.
    for i in 0..HUBS_MAX_FILES {
        let body = format!("# Hub {i}\n\nConcise synthesis for subsystem {i}.\n");
        m.write_hub(&format!("hub-{i}.md"), &body, (i + 1) as i64).unwrap();
    }
    assert_eq!(m.hub_files().len(), HUBS_MAX_FILES);
    m.write_hub("hub-overflow.md", "# Overflow\n\nToo many hubs.\n", 20).unwrap_err();
    // Updating an existing hub still succeeds.
    m.write_hub("hub-0.md", "# Hub 0\n\nUpdated synthesis.\n", 21).unwrap();

    // Total size across all hubs cannot exceed HUBS_TOTAL_MAX_CHARS.
    let m2 = mem("mem_hubs_total_cap");
    let chunk = format!("# Big\n\n{}", "a".repeat(HUB_MAX_CHARS - 20));
    for i in 0..5 {
        m2.write_hub(&format!("big-{i}.md"), &chunk, (i + 1) as i64).unwrap();
    }
    let err = m2.write_hub("big-5.md", &chunk, 10).unwrap_err();
    assert!(err.to_string().contains(&HUBS_TOTAL_MAX_CHARS.to_string()), "{err}");
}

#[test]
fn hubs_caps_are_enforced_on_read_even_when_files_bypass_write_hub() {
    let m = mem("mem_hubs_read_caps");
    let hubs_dir = m.dir.join(HUBS_DIR);
    fs::create_dir_all(&hubs_dir).unwrap();

    // Drop 8 hubs directly on disk, including one oversized (> HUB_MAX_CHARS) Borges map.
    fs::write(hubs_dir.join("00-giant.md"), format!("# Giant Map\n\n{}", "g".repeat(HUB_MAX_CHARS + 100))).unwrap();
    for i in 1..=8 {
        fs::write(hubs_dir.join(format!("0{i}-sub.md")), format!("# Sub {i}\n\nConcise hub sub{i}token.\n")).unwrap();
    }
    m.rebuild_index().unwrap();

    let bounded = m.bounded_hubs();
    assert_eq!(bounded.len(), HUBS_MAX_FILES, "only first {HUBS_MAX_FILES} valid hubs are read");
    assert!(!bounded.iter().any(|(f, _)| f == "00-giant.md"), "oversized hub must be skipped on read");
    assert!(!bounded.iter().any(|(f, _)| f == "07-sub.md" || f == "08-sub.md"), "hubs past HUBS_MAX_FILES must be skipped");

    let idx = m.index();
    assert!(!idx.contains("00-giant.md") && !idx.contains("07-sub.md") && !idx.contains("08-sub.md"), "{idx}");
    assert!(idx.contains("01-sub.md") && idx.contains("06-sub.md"), "{idx}");

    let brief = m.brief_index(&[], INDEX_MAX_CHARS);
    assert!(!brief.contains("00-giant.md") && !brief.contains("07-sub.md"), "{brief}");

    assert!(m.search("Giant Map", 8).is_empty(), "oversized hub must not appear in search");
    assert!(m.search("sub7token", 8).is_empty(), "hub past file cap must not appear in search");
    assert!(!m.search("sub1token", 8).is_empty());

    // Settings > Memory still lists oversized and over-cap hubs so the user can edit or delete them.
    let editable: Vec<String> = m.all_editable_files().into_iter().map(|(f, _)| f).collect();
    assert!(editable.contains(&"hubs/00-giant.md".to_owned()), "oversized hub must remain visible in Settings: {editable:?}");
    assert!(editable.contains(&"hubs/07-sub.md".to_owned()), "over-cap hub must remain visible in Settings: {editable:?}");

    // Total-size cap on read: 6 files of 3,900 chars each (23,400 total > 20,000) keeps only 5.
    let m2 = mem("mem_hubs_read_total_cap");
    let d2 = m2.dir.join(HUBS_DIR);
    fs::create_dir_all(&d2).unwrap();
    let body = format!("# Big\n\n{}", "b".repeat(HUB_MAX_CHARS - 100));
    for i in 0..6 {
        fs::write(d2.join(format!("big-{i}.md")), &body).unwrap();
    }
    assert_eq!(m2.bounded_hubs().len(), 5, "6th hub would exceed HUBS_TOTAL_MAX_CHARS");
}

#[test]
fn forget_never_resurfaces_in_search_while_curation_drops_stay_searchable_and_editable() {
    let m = mem("mem_archive_live");
    m.remember_with_meta("decisions.md", "Old signing flow", "Used manual GPG signing.", MemoryKind::Decision, SectionMeta { hook: Some("legacy GPG signing"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("decisions.md", "Current signing flow", "Sign once at Land.", MemoryKind::Decision, SectionMeta { hook: Some("sign at land"), ..Default::default() }, 2).unwrap();

    // Explicit forget leaves only a tombstone — never archives and never resurfaces in search.
    assert_eq!(m.forget(Some("decisions.md"), "Old signing flow", 3).unwrap(), 1);
    assert!(!m.index().contains("Old signing flow"));
    assert!(m.archive_files().is_empty(), "explicit forget must not populate memory/archive/");
    assert!(m.search("manual GPG", 8).is_empty(), "forgotten entry must not resurface via search");

    // Archived retired sections in memory/archive/<file> stay searchable.
    m.remember_with_meta("decisions.md", "Retired flow", "Superseded legacy_alpha_pipeline.", MemoryKind::Decision, SectionMeta { hook: Some("retired"), ..Default::default() }, 4).unwrap();
    let retired: Vec<Section> = m.sections("decisions.md").into_iter().filter(|s| s.title == "Retired flow").collect();
    let archived_text = render_sections("decisions.md", &retired);
    let rewritten = "# Decisions\n\n## Current signing flow\n<!-- loom: kind=decision; hook=sign at land -->\n\nSign once at Land.\n";
    m.write_file("archive/decisions.md", &archived_text, 5).unwrap();
    m.write_file("decisions.md", rewritten, 5).unwrap();
    let archived_hits = m.search("legacy_alpha_pipeline", 8);
    assert_eq!(archived_hits.len(), 1, "{archived_hits:?}");
    assert_eq!(archived_hits[0].source, SearchSource::Archive);
    assert_eq!(archived_hits[0].file, "archive/decisions.md");

    // Undoing the topic rewrite restores the topic section and removes its archive duplicate.
    assert_eq!(m.undo().unwrap().as_deref(), Some("decisions.md"));
    let after_undo = m.search("legacy_alpha_pipeline", 8);
    assert_eq!(after_undo.len(), 1, "undo must not leave duplicate topic + archive hits: {after_undo:?}");
    assert_eq!(after_undo[0].source, SearchSource::Topic);
    assert!(m.archive_files().is_empty(), "restored section should be removed from archive on undo");

    // Re-archive then explicitly forget: tombstoned archived title must not resurface.
    m.write_file("archive/decisions.md", &archived_text, 6).unwrap();
    m.write_file("decisions.md", rewritten, 6).unwrap();
    assert_eq!(m.forget(None, "Retired flow", 7).unwrap(), 0);
    assert!(m.search("legacy_alpha_pipeline", 8).is_empty(), "tombstoned archived title must not resurface");

    // Settings > Memory exposes topic, hub, and archive files and supports editing/deleting/undoing them.
    m.write_file("hubs/sign-at-land.md", "# Sign at Land\n\nConcise hub.\n", 7).unwrap();
    m.write_file("archive/notes.md", "# Notes\n\n## Old note\n\nArchived detail.\n", 8).unwrap();
    let editable: Vec<String> = m.all_editable_files().into_iter().map(|(f, _)| f).collect();
    assert!(editable.contains(&"decisions.md".to_owned()), "{editable:?}");
    assert!(editable.contains(&"hubs/sign-at-land.md".to_owned()), "{editable:?}");
    assert!(editable.contains(&"archive/notes.md".to_owned()), "{editable:?}");
    m.delete_file("archive/notes.md", 9).unwrap();
    assert!(!m.archive_files().contains(&"notes.md".to_owned()));
    assert_eq!(m.undo().unwrap().as_deref(), Some("archive/notes.md"));
    assert!(m.archive_files().contains(&"notes.md".to_owned()));
}

#[test]
fn search_matches_topics_hubs_and_archives_case_insensitively_with_ranking() {
    let m = mem("mem_search");
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Commits are signed once, at Land",
        "Threads auto-push unsigned commits and Loom signs once at Land.",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("unsigned worker commits signed at Land"),
            paths: &["crates/loom-core/src/pr.rs".into()],
            rejected_alternatives: &["Sign every worker commit as it is made".into()],
            ..Default::default()
        },
        None,
        1,
    )
    .unwrap();
    m.remember_with_meta("pitfalls.md", "Unrelated theme pitfall", "Use theme.rs surface tokens.", MemoryKind::Pitfall, SectionMeta { hook: Some("dark mode bg"), ..Default::default() }, 2).unwrap();
    m.write_hub(
        "sign-at-land.md",
        "# Sign at Land\n<!-- loom: hook=Cross-thread synthesis of signing and force-push-with-lease -->\n\nLinks [Commits are signed once, at Land](../decisions.md#commits-are-signed-once-at-land).\n",
        3,
    )
    .unwrap();
    // Seed an archived entry under memory/archive/*.md.
    fs::create_dir_all(m.dir.join(ARCHIVE_DIR)).unwrap();
    fs::write(
        m.dir.join(ARCHIVE_DIR).join("decisions.md"),
        "# Decisions\n\n## Legacy GPG signing flow\n<!-- loom: kind=decision; hook=old pre-land signing note -->\n\nReplaced by sign-at-land.\n",
    )
    .unwrap();

    let hits = m.search("SIGN AT LAND", 8);
    assert_eq!(hits.len(), 3, "{hits:?}");
    // Hub and topic exact/multi-token hits are all found, plus the archived entry.
    assert!(hits.iter().any(|h| h.source == SearchSource::Hub && h.file == "hubs/sign-at-land.md"));
    assert!(hits.iter().any(|h| h.source == SearchSource::Topic && h.file == "decisions.md"));
    assert!(hits.iter().any(|h| h.source == SearchSource::Archive && h.file == "archive/decisions.md"));
    assert!(!hits.iter().any(|h| h.title.contains("Unrelated")));

    // Formatted output is bounded and readable.
    let formatted = m.format_search_results("sign at land", 8, 600);
    assert!(formatted.chars().count() <= 600, "len={}", formatted.chars().count());
    assert!(formatted.contains("# Memory search: \"sign at land\""), "{formatted}");
    assert!(m.format_search_results("zzzz_no_match_9999", 8, 600).contains("No memory entries matched"));
    assert!(m.search("   ", 8).is_empty());
}

#[test]
fn provenance_and_verified_round_trip_and_stay_out_of_brief_index() {
    let m = mem("mem_prov_rt");
    m.write_file("decisions.md", "# Decisions\n\n## Legacy rule\n<!-- loom: kind=decision; hook=legacy hook -->\n\nStill works.\n", 1).unwrap();
    m.remember_with_meta(
        "decisions.md",
        "Dated decision",
        "Verified on a calendar date.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("dated provenance hook"), paths: &["crates/loom-core/src/memory.rs".into()], rejected_alternatives: &["SQLite store".into()], source: Some("t-0211"), verified: Some("2026-04-12"), ..Default::default() },
        2,
    )
    .unwrap();
    m.remember_with_meta(
        "decisions.md",
        "Commit decision",
        "Verified at a short git OID.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("oid provenance hook"), source: Some("t-0212"), verified: Some("c6ee9bf4"), ..Default::default() },
        3,
    )
    .unwrap();

    let secs = m.sections("decisions.md");
    assert_eq!(secs.len(), 3);
    assert_eq!((secs[0].title.as_str(), secs[0].source.as_deref(), secs[0].verified.as_deref()), ("Legacy rule", None, None));
    assert_eq!((secs[1].title.as_str(), secs[1].source.as_deref(), secs[1].verified.as_deref()), ("Dated decision", Some("t-0211"), Some("2026-04-12")));
    assert_eq!((secs[2].title.as_str(), secs[2].source.as_deref(), secs[2].verified.as_deref()), ("Commit decision", Some("t-0212"), Some("c6ee9bf4")));

    let raw = m.read("decisions.md");
    assert!(raw.contains("<!-- loom: kind=decision; hook=legacy hook -->"), "{raw}");
    assert!(raw.contains("; source=t-0211; verified=2026-04-12 -->"), "{raw}");
    assert!(raw.contains("; source=t-0212; verified=c6ee9bf4 -->"), "{raw}");

    let brief = m.brief_index(&["crates/loom-core/src/memory.rs".into()], INDEX_MAX_CHARS);
    let idx = m.index();
    for text in [&brief, &idx] {
        for forbidden in ["source=", "verified=", "t-0211", "2026-04-12", "c6ee9bf4"] {
            assert!(!text.contains(forbidden), "{text}");
        }
    }

    m.remember_with_meta(
        "decisions.md",
        "Dated decision",
        "Updated body.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("updated hook"), verified: Some("2026-04-13"), ..Default::default() },
        4,
    )
    .unwrap();
    let updated = m.sections("decisions.md").into_iter().find(|s| s.title == "Dated decision").unwrap();
    assert_eq!((updated.source.as_deref(), updated.verified.as_deref()), (Some("t-0211"), Some("2026-04-13")));
}

#[test]
fn provenance_and_verified_sanitization_prevents_comment_injection() {
    let m = mem("mem_prov_san");
    let long_id = "t-".to_owned() + &"9".repeat(60);
    m.remember_with_meta(
        "pitfalls.md",
        "Injected meta",
        "Body.",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("sanitization test"),
            source: Some("  t-0211; verified=9999-01-01 -->\ninjected"),
            verified: Some("2026-04-12 -->; evil=1\nnext"),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    m.remember_with_meta(
        "pitfalls.md",
        "Empty and long meta",
        "Body.",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("edge cases"),
            source: Some(&long_id),
            verified: Some("<!-- -->"),
            ..Default::default()
        },
        2,
    )
    .unwrap();

    let secs = m.sections("pitfalls.md");
    assert_eq!(secs[0].source.as_deref(), Some("t-0211"));
    assert_eq!(secs[0].verified.as_deref(), Some("2026-04-12"));
    assert_eq!(secs[1].source.as_deref().map(str::len), Some(40));
    assert_eq!(secs[1].verified, None);

    let raw = m.read("pitfalls.md");
    assert!(!raw.contains("9999-01-01"), "{raw}");
    assert!(!raw.contains("evil=1"), "{raw}");
    assert!(!raw.contains("injected"), "{raw}");
}

#[test]
fn infer_candidate_provenance_matches_normalized_title_only() {
    let c1 = Candidate {
        thread: "t-0101".into(),
        title: "First Rule".into(),
        kind: MemoryKind::Decision,
        content: "a".into(),
        source: Some("t-0099".into()),
        source_turn: Some(4),
        cue: Some("when touching store".into()),
        evidence: Some("store.rs:42".into()),
        confidence: Some(MemoryConfidence::High),
        verified: Some("2026-04-12".into()),
        ts: 1,
        ..Default::default()
    };
    let c2 = Candidate {
        thread: "t-0102".into(),
        title: "Second Rule".into(),
        kind: MemoryKind::Pitfall,
        content: "b".into(),
        verified: Some("c6ee9bf4".into()),
        ts: 2,
        ..Default::default()
    };
    let c3 = Candidate { thread: "t-0101".into(), title: "Another Rule".into(), kind: MemoryKind::Decision, content: "c".into(), ts: 3, ..Default::default() };

    assert_eq!(
        infer_candidate_provenance("first rule", &[c1.clone(), c2.clone()]),
        CandidateProvenance {
            source: Some("t-0099".into()),
            source_turn: Some(4),
            cue: Some("when touching store".into()),
            evidence: Some("store.rs:42".into()),
            confidence: Some(MemoryConfidence::High),
            verified: Some("2026-04-12".into()),
        }
    );
    assert_eq!(
        infer_candidate_provenance("  second  rule ", &[c1.clone(), c2.clone()]),
        CandidateProvenance { source: Some("t-0102".into()), verified: Some("c6ee9bf4".into()), ..Default::default() }
    );
    assert_eq!(infer_candidate_provenance("Unrelated synthesis", &[c1.clone(), c3]), CandidateProvenance::default());
    assert_eq!(infer_candidate_provenance("Unrelated synthesis", &[c1, c2]), CandidateProvenance::default());
    assert_eq!(infer_candidate_provenance("Anything", &[]), CandidateProvenance::default());
}

fn seed_dream_ops_fixture() -> (Memory, Vec<DreamOp>) {
    let m = mem("mem_dream_all");
    m.remember_with_meta_and_tier("pitfalls.md", "UTC note A", "Run tests with TZ=UTC.", MemoryKind::Pitfall, SectionMeta { hook: Some("long hook for utc note A"), paths: &["crates/loom-core/src/time.rs".into()], rejected_alternatives: &["Use local timezone".into()], ..Default::default() }, None, 1).unwrap();
    m.remember_with_meta_and_tier("pitfalls.md", "UTC note B", "Also set TZ=UTC in CI.", MemoryKind::Pitfall, SectionMeta { hook: Some("duplicate utc note"), paths: &["scripts/verify.py".into()], rejected_alternatives: &["Mock clock globally".into()], ..Default::default() }, None, 2).unwrap();
    m.remember_with_meta("decisions.md", "Keep plain Markdown", "Store memory in plain Markdown.", MemoryKind::Decision, SectionMeta { hook: Some("very verbose initial hook"), ..Default::default() }, 3).unwrap();
    m.remember_with_meta("decisions.md", "Old 0.1 migration", "Migrated from v0.1.", MemoryKind::Decision, SectionMeta { hook: Some("legacy migration note"), ..Default::default() }, 4).unwrap();
    m.remember_with_meta("reference.md", "Auth refactor (t-0042, pending)", "Waiting on t-0042 to land.", MemoryKind::Reference, SectionMeta { hook: Some("t-0042 auth pending"), ..Default::default() }, 5).unwrap();
    m.remember_with_meta("reference.md", "Obsolete flag", "Use --old-flag.", MemoryKind::Reference, SectionMeta { hook: Some("removed flag"), ..Default::default() }, 6).unwrap();

    let ops = vec![
        DreamOp::Merge { file: "pitfalls.md".into(), target_title: "UTC note A".into(), source_titles: vec!["UTC note B".into()], source_file: None, hook: Some("tests and CI require TZ=UTC".into()), content: "Always run tests and CI with TZ=UTC.".into(), kind: None, paths: None, rejected_alternatives: None },
        DreamOp::UpdateHook { file: "decisions.md".into(), title: "Keep plain Markdown".into(), hook: "plain Markdown topic files + generated MEMORY.md".into() },
        DreamOp::AddPaths { file: "decisions.md".into(), title: "Keep plain Markdown".into(), paths: vec!["crates/loom-core/src/memory.rs".into(), "crates/loom-core/src/hub/maint.rs".into()], replace: false },
        DreamOp::DemoteArchive { file: "decisions.md".into(), title: "Old 0.1 migration".into(), reason: Some("historical migration completed".into()) },
        DreamOp::MarkVerified { file: "reference.md".into(), title: "Auth refactor (t-0042, pending)".into(), verified: Some("abc1234".into()), hook: Some("t-0042 auth refactor landed".into()), content: Some("Auth refactor landed in t-0042.".into()) },
        DreamOp::Forget { file: Some("reference.md".into()), title: "Obsolete flag".into(), reason: Some("flag removed".into()) },
    ];
    (m, ops)
}

#[test]
fn dream_ops_apply_all_six_operations_and_preserve_metadata() {
    let (m, ops) = seed_dream_ops_fixture();
    let report = m.apply_dream_ops_in_batch(&ops, 100, &mut HistoryBatch::new());
    assert_eq!(report.requested, 6);
    assert_eq!(report.applied, 6, "errors: {:?}", report.errors);
    assert!(report.errors.is_empty(), "{:?}", report.errors);

    let pitfalls = m.sections("pitfalls.md");
    assert_eq!(pitfalls.len(), 1);
    assert_eq!((pitfalls[0].title.as_str(), pitfalls[0].hook.as_str()), ("UTC note A", "tests and CI require TZ=UTC"));
    assert_eq!(pitfalls[0].paths, vec!["crates/loom-core/src/time.rs", "scripts/verify.py"]);
    assert_eq!(pitfalls[0].rejected_alternatives, vec!["Use local timezone", "Mock clock globally"]);

    let decisions = m.sections("decisions.md");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].hook, "plain Markdown topic files + generated MEMORY.md");
    assert_eq!(decisions[0].paths, vec!["crates/loom-core/src/memory.rs", "crates/loom-core/src/hub/maint.rs"]);
    assert_eq!(decisions[0].content, "Store memory in plain Markdown.");

    assert!(!m.index().contains("Old 0.1 migration"));
    let archived = m.sections(ARCHIVE_FILE);
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].title, "Old 0.1 migration");
    assert!(archived[0].content.contains("historical migration completed"));

    let refs = m.sections("reference.md");
    assert_eq!(refs.len(), 1);
    assert_eq!((refs[0].verified.as_deref(), refs[0].hook.as_str(), refs[0].content.as_str()), (Some("abc1234"), "t-0042 auth refactor landed", "Auth refactor landed in t-0042."));

    assert!(m.is_tombstoned("Obsolete flag"));
    m.push_candidate(&Candidate { thread: "t-0099".into(), title: "Obsolete flag".into(), kind: MemoryKind::Reference, content: "re-proposed".into(), ts: 101, ..Default::default() }).unwrap();
    assert!(m.peek_inbox(5).is_empty(), "tombstoned title must be dropped from inbox");
}

#[test]
fn dream_ops_snapshot_once_per_file_for_single_undo_and_respect_tombstones() {
    let m = mem("mem_dream_undo");
    m.remember_with_meta("pitfalls.md", "One", "Body one.", MemoryKind::Pitfall, SectionMeta { hook: Some("hook one"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("pitfalls.md", "Two", "Body two.", MemoryKind::Pitfall, SectionMeta { hook: Some("hook two"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta("pitfalls.md", "Three", "Body three.", MemoryKind::Pitfall, SectionMeta { hook: Some("hook three"), ..Default::default() }, 3).unwrap();
    m.forget(Some("pitfalls.md"), "Deleted earlier", 4).unwrap();
    let before = m.read("pitfalls.md");
    let hist_before = m.history_len();

    let ops = vec![
        DreamOp::UpdateHook { file: "pitfalls.md".into(), title: "One".into(), hook: "tight one".into() },
        DreamOp::AddPaths { file: "pitfalls.md".into(), title: "One".into(), paths: vec!["crates/loom-core/**".into()], replace: false },
        DreamOp::Forget { file: Some("pitfalls.md".into()), title: "Two".into(), reason: None },
        // Invalid ops that must be rejected without aborting valid ops:
        DreamOp::Merge {
            file: "pitfalls.md".into(),
            target_title: "Deleted earlier".into(),
            source_titles: vec!["Three".into()],
            source_file: None,
            hook: None,
            content: "resurrected".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        },
        DreamOp::UpdateHook { file: "../../project.json".into(), title: "Missing".into(), hook: "nope".into() },
    ];

    let report = m.apply_dream_ops_in_batch(&ops, 50, &mut HistoryBatch::new());
    assert_eq!(report.applied, 3);
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);
    assert!(report.errors[0].contains("tombstoned"), "{:?}", report.errors);
    assert_eq!(m.history_len(), hist_before + 1, "pitfalls.md snapshotted once for the whole batch");
    assert!(m.sections("pitfalls.md").iter().any(|s| s.title == "Three"), "failed merge left Three intact");

    // A single undo restores pitfalls.md to its exact pre-dreaming state.
    assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
    assert_eq!(m.read("pitfalls.md"), before);
}

#[test]
fn referenced_threads_collects_distinct_sorted_thread_ids() {
    let m = mem("mem_ref_threads");
    m.remember_with_meta("decisions.md", "Pending work", "Waiting on t-0042 and @t-0007 (again t-0042).", MemoryKind::Decision, SectionMeta { hook: Some("pending"), ..Default::default() }, 1).unwrap();
    assert_eq!(m.referenced_threads(), vec!["t-0007", "t-0042"]);
}

#[test]
fn dream_forget_not_found_does_not_write_tombstone() {
    let m = mem("mem_dream_forget_miss");
    m.remember_with_meta("pitfalls.md", "Real pitfall", "Lives in pitfalls.md.", MemoryKind::Pitfall, SectionMeta { hook: Some("keep me"), ..Default::default() }, 1).unwrap();
    let tombstones_path = m.dir.join("tombstones.jsonl");
    let before_tombstones = fs::read_to_string(&tombstones_path).unwrap_or_default();
    let hist_before = m.history_len();

    let report = m.apply_dream_ops_in_batch(
        &[
            DreamOp::Forget { file: Some("decisions.md".into()), title: "Real pitfall".into(), reason: None },
            DreamOp::Forget { file: None, title: "Totally nonexistent".into(), reason: None },
        ],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(report.applied, 0);
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);
    assert_eq!(fs::read_to_string(&tombstones_path).unwrap_or_default(), before_tombstones, "not-found dream forget must leave tombstones.jsonl unchanged");
    assert!(!m.is_tombstoned("Real pitfall"));
    assert!(!m.is_tombstoned("Totally nonexistent"));
    assert_eq!(m.history_len(), hist_before, "no-op failed batch must not create a history entry");
    // Live entry still accepts candidate updates and merges.
    m.push_candidate(&Candidate {
        thread: "t-0010".into(),
        title: "Real pitfall".into(),
        kind: MemoryKind::Pitfall,
        content: "updated detail".into(),
        paths: Vec::new(),
        rejected_alternatives: Vec::new(),
        source: None,
        verified: None,
        ts: 11,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(m.peek_inbox(5).len(), 1);
}

#[test]
fn dream_undo_reverses_first_time_archive_and_cross_file_merge_atomically() {
    let m = mem("mem_dream_atomic_undo");
    m.remember_with_meta("decisions.md", "Canonical decision", "Original decision.", MemoryKind::Decision, SectionMeta { hook: Some("main rule"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("decisions.md", "Legacy note", "Historical note.", MemoryKind::Decision, SectionMeta { hook: Some("old rule"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta("pitfalls.md", "Duplicate pitfall", "Same rule in pitfalls.", MemoryKind::Pitfall, SectionMeta { hook: Some("dup rule"), ..Default::default() }, 3).unwrap();

    // 1. First-time demote_archive creates archive.md; a single undo restores decisions.md AND removes archive.md.
    let decisions_before_archive = m.read("decisions.md");
    assert!(!m.dir.join(ARCHIVE_FILE).exists());
    let r1 = m.apply_dream_ops_in_batch(
        &[DreamOp::DemoteArchive { file: "decisions.md".into(), title: "Legacy note".into(), reason: Some("old".into()) }],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r1.applied, 1);
    assert!(m.dir.join(ARCHIVE_FILE).exists());
    assert!(!m.index().contains("Legacy note"));

    assert!(m.undo().unwrap().is_some());
    assert_eq!(m.read("decisions.md"), decisions_before_archive);
    assert!(!m.dir.join(ARCHIVE_FILE).exists(), "single undo must remove newly created archive.md");
    assert!(m.index().contains("Legacy note"));

    // 2. Cross-file merge modifies pitfalls.md and decisions.md; a single undo restores BOTH files.
    let decisions_before_merge = m.read("decisions.md");
    let pitfalls_before_merge = m.read("pitfalls.md");
    let r2 = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Canonical decision".into(),
            source_titles: vec!["Duplicate pitfall".into()],
            source_file: Some("pitfalls.md".into()),
            hook: Some("unified rule".into()),
            content: "Merged decision and pitfall.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        20,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r2.applied, 1, "{:?}", r2.errors);
    assert!(m.sections("pitfalls.md").is_empty());
    assert!(m.read("decisions.md").contains("Merged decision and pitfall."));

    assert!(m.undo().unwrap().is_some());
    assert_eq!(m.read("decisions.md"), decisions_before_merge, "single undo must restore target file");
    assert_eq!(m.read("pitfalls.md"), pitfalls_before_merge, "single undo must restore source file simultaneously");
}

#[test]
fn dream_undo_reverts_tombstones_written_by_dream_forget() {
    let m = mem("mem_dream_forget_undo");
    m.remember_with_meta("pitfalls.md", "Temp rule", "Body.", MemoryKind::Pitfall, SectionMeta { hook: Some("temporary"), ..Default::default() }, 1).unwrap();
    // Case A: tombstones.jsonl does not exist yet (.absent marker).
    let r1 = m.apply_dream_ops_in_batch(
        &[DreamOp::Forget { file: Some("pitfalls.md".into()), title: "Temp rule".into(), reason: None }],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r1.applied, 1);
    assert!(m.is_tombstoned("Temp rule"));
    assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
    assert!(m.sections("pitfalls.md").iter().any(|s| s.title == "Temp rule"));
    assert!(!m.is_tombstoned("Temp rule"), "undoing dream forget must un-tombstone the title");
    assert!(!m.dir.join("tombstones.jsonl").exists());

    // Case B: tombstones.jsonl already exists with an earlier tombstone; undo keeps the earlier one
    // and removes only the batch's tombstone.
    m.forget(None, "Older forgotten fact", 15).unwrap();
    assert!(m.is_tombstoned("Older forgotten fact"));
    let r2 = m.apply_dream_ops_in_batch(
        &[DreamOp::Forget { file: Some("pitfalls.md".into()), title: "Temp rule".into(), reason: None }],
        20,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r2.applied, 1);
    assert!(m.is_tombstoned("Temp rule"));
    assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
    assert!(!m.is_tombstoned("Temp rule"), "undo must revert batch tombstone while preserving prior tombstones");
    assert!(m.is_tombstoned("Older forgotten fact"));
    // Restored title accepts new candidates and merges again.
    m.push_candidate(&Candidate {
        thread: "t-0020".into(),
        title: "Temp rule".into(),
        kind: MemoryKind::Pitfall,
        content: "updated".into(),
        paths: Vec::new(),
        rejected_alternatives: Vec::new(),
        source: None,
        verified: None,
        ts: 21,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(m.peek_inbox(5).len(), 1);
}

#[test]
fn dream_merge_scopes_to_target_file_and_rejects_missing_sources() {
    let m = mem("mem_dream_merge_scope");
    m.remember_with_meta("decisions.md", "Target", "Target body.", MemoryKind::Decision, SectionMeta { hook: Some("target"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("decisions.md", "Shared", "Decisions copy.", MemoryKind::Decision, SectionMeta { hook: Some("dup in decisions"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta("pitfalls.md", "Shared", "Pitfalls copy.", MemoryKind::Pitfall, SectionMeta { hook: Some("unrelated pitfall"), ..Default::default() }, 3).unwrap();

    // Missing source_title must fail without rewriting Target.
    let bad = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Target".into(),
            source_titles: vec!["Nonexistent source".into()],
            source_file: None,
            hook: Some("should not apply".into()),
            content: "Overwritten.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(bad.applied, 0);
    assert_eq!(bad.errors.len(), 1);
    assert!(bad.errors[0].contains("source_title(s) not found"), "{:?}", bad.errors);
    assert!(m.read("decisions.md").contains("Target body."));

    // Merging with source_file=None removes "Shared" only from decisions.md, leaving pitfalls.md intact.
    let ok = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Target".into(),
            source_titles: vec!["Shared".into()],
            source_file: None,
            hook: Some("merged".into()),
            content: "Merged decisions.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        20,
        &mut HistoryBatch::new(),
    );
    assert_eq!(ok.applied, 1, "{:?}", ok.errors);
    assert_eq!(m.sections("decisions.md").len(), 1);
    assert_eq!(m.sections("pitfalls.md").len(), 1, "unrelated same-titled entry in pitfalls.md must remain intact");
    assert!(m.read("pitfalls.md").contains("Pitfalls copy."));
}

#[test]
fn dream_demote_archive_disambiguates_duplicate_titles_instead_of_overwriting() {
    let m = mem("mem_dream_archive_dedup");
    m.remember_with_meta("decisions.md", "Release process", "Old v1 release steps.", MemoryKind::Decision, SectionMeta { hook: Some("v1 release"), ..Default::default() }, 1).unwrap();
    let r1 = m.apply_dream_ops_in_batch(
        &[DreamOp::DemoteArchive { file: "decisions.md".into(), title: "Release process".into(), reason: Some("superseded by v2".into()) }],
        2,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r1.applied, 1, "{:?}", r1.errors);

    m.remember_with_meta("decisions.md", "Release process", "Newer v2 release steps.", MemoryKind::Decision, SectionMeta { hook: Some("v2 release"), ..Default::default() }, 3).unwrap();
    let r2 = m.apply_dream_ops_in_batch(
        &[DreamOp::DemoteArchive { file: "decisions.md".into(), title: "Release process".into(), reason: Some("superseded by v3".into()) }],
        4,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r2.applied, 1, "{:?}", r2.errors);

    let archived = m.sections(ARCHIVE_FILE);
    assert_eq!(archived.len(), 2, "second archive must not overwrite earlier archived entry: {archived:?}");
    assert_eq!(archived[0].title, "Release process");
    assert!(archived[0].content.contains("Old v1 release steps."));
    assert_eq!(archived[1].title, "Release process (archived 2)");
    assert!(archived[1].content.contains("Newer v2 release steps."));
}

#[test]
fn dream_undo_reverts_only_batch_tombstones_preserving_later_forgets_and_clears() {
    let m = mem("mem_dream_tombstone_delta");
    m.remember_with_meta("pitfalls.md", "X", "Body X.", MemoryKind::Pitfall, SectionMeta { hook: Some("rule X"), ..Default::default() }, 1).unwrap();
    // Pre-existing tombstone Z that will later be cleared by remember_with_meta().
    m.forget(None, "Z", 2).unwrap();
    assert!(m.is_tombstoned("Z"));

    // 1. Dream batch forgets X.
    let r = m.apply_dream_ops_in_batch(
        &[DreamOp::Forget { file: Some("pitfalls.md".into()), title: "X".into(), reason: None }],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r.applied, 1);
    assert!(m.is_tombstoned("X"));

    // 2. After the batch, user forgets an absent title Y (no topic file snapshot created).
    assert_eq!(m.forget(None, "Y", 15).unwrap(), 0);
    assert!(m.is_tombstoned("Y"));

    // 3. After the batch, user explicitly remembers Z (clearing Z's tombstone, creating no history
    //    entry because Z's target file did not exist yet).
    m.remember_with_meta("reference.md", "Z", "Z is back.", MemoryKind::Reference, SectionMeta { hook: Some("revived Z"), ..Default::default() }, 16).unwrap();
    assert!(!m.is_tombstoned("Z"));

    // 4. Undo pops the dream batch: X is restored and un-tombstoned, Y stays tombstoned, and Z stays cleared!
    assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
    assert!(m.sections("pitfalls.md").iter().any(|s| s.title == "X"));
    assert!(!m.is_tombstoned("X"), "batch tombstone for X must be reverted");
    assert!(m.is_tombstoned("Y"), "tombstone for absent title Y added after batch must stay tombstoned");
    assert!(!m.is_tombstoned("Z"), "tombstone for Z cleared after batch must stay cleared");
}

#[test]
fn merge_drops_verified_and_cap_reports_truncation() {
    let m = mem("mem_dream_minor_fixes");
    m.remember_with_meta("reference.md", "Auth refactor (t-0042, pending)", "Waiting on t-0042.", MemoryKind::Reference, SectionMeta { hook: Some("t-0042 pending"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("reference.md", "Auth refactor dup", "Dup body.", MemoryKind::Reference, SectionMeta { hook: Some("dup"), ..Default::default() }, 2).unwrap();

    let verify_report = m.apply_dream_ops_in_batch(
        &[DreamOp::MarkVerified {
            file: "reference.md".into(),
            title: "Auth refactor (t-0042, pending)".into(),
            verified: Some("abc123".into()),
            hook: None,
            content: Some("Landed in t-0042.".into()),
        }],
        3,
        &mut HistoryBatch::new(),
    );
    assert_eq!(verify_report.applied, 1, "{:?}", verify_report.errors);
    assert_eq!(m.sections("reference.md")[0].verified.as_deref(), Some("abc123"));

    // Merging a verified entry with new synthesized content drops the prior `verified` stamp.
    let merge_report = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "reference.md".into(),
            target_title: "Auth refactor (t-0042, pending)".into(),
            source_titles: vec!["Auth refactor dup".into()],
            source_file: None,
            hook: Some("merged auth".into()),
            content: "Synthesized merged body.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        4,
        &mut HistoryBatch::new(),
    );
    assert_eq!(merge_report.applied, 1, "{:?}", merge_report.errors);
    let merged = m.sections("reference.md");
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].verified, None, "merge must not inherit stale verified stamp onto rewritten content");

    // Passing > MAX_DREAM_OPS records the real requested count and reports the ignored tail.
    let mut many = Vec::new();
    for i in 0..(MAX_DREAM_OPS + 3) {
        many.push(DreamOp::UpdateHook {
            file: "reference.md".into(),
            title: "Auth refactor (t-0042, pending)".into(),
            hook: format!("hook {i}"),
        });
    }
    let report = m.apply_dream_ops_in_batch(&many, 5, &mut HistoryBatch::new());
    assert_eq!(report.requested, MAX_DREAM_OPS + 3);
    assert_eq!(report.applied, MAX_DREAM_OPS);
    assert!(report.errors.iter().any(|e| e.contains("3 op(s) beyond MAX_DREAM_OPS")), "{:?}", report.errors);
}

#[test]
fn flat_archive_is_excluded_from_apply_patches() {
    let m = mem("mem_archive_excluded");
    m.remember_with_meta("decisions.md", "Pending item 00", "Waiting on pending work.", MemoryKind::Decision, SectionMeta { hook: Some("pending check"), ..Default::default() }, 1).unwrap();
    let demote = m.apply_dream_ops_in_batch(
        &[DreamOp::DemoteArchive { file: "decisions.md".into(), title: "Pending item 00".into(), reason: Some("historical".into()) }],
        100,
        &mut HistoryBatch::new(),
    );
    assert_eq!(demote.applied, 1, "{:?}", demote.errors);
    let patched = m
        .apply_patches_in_batch(
            &[MemoryPatch::AddPaths {
                file: ARCHIVE_FILE.into(),
                title: "Pending item 00".into(),
                paths: vec!["crates/loom-core/**".into()],
            }],
            201,
            &mut HistoryBatch::new(),
        )
        .unwrap();
    assert_eq!(patched, 0, "apply_patches_in_batch must ignore archive.md");
}

#[test]
fn dream_ops_reject_paths_on_global_files_and_strip_inherited_paths() {
    let m = mem("mem_dream_global_guards");
    m.remember_with_meta("preferences.md", "Terse replies", "User prefers terse replies.", MemoryKind::Preference, SectionMeta { hook: Some("keep replies short"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("requirements.md", "Offline tests", "Tests must run offline.", MemoryKind::Requirement, SectionMeta { hook: Some("never hit real CLIs"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta(
        "decisions.md",
        "Scoped duplicate",
        "Scoped copy of offline tests rule.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("scoped copy"), paths: &["crates/loom-core/**".into()], ..Default::default() },
        3,
    )
    .unwrap();

    // DreamOp::AddPaths on preferences.md and requirements.md must be rejected mechanically.
    let add_report = m.apply_dream_ops_in_batch(
        &[
            DreamOp::AddPaths {
                file: "preferences.md".into(),
                title: "Terse replies".into(),
                paths: vec!["crates/loom-core/**".into()],
                replace: false,
            },
            DreamOp::AddPaths {
                file: "requirements.md".into(),
                title: "Offline tests".into(),
                paths: vec!["crates/loom-core/**".into()],
                replace: true,
            },
        ],
        10,
        &mut HistoryBatch::new(),
    );
    assert_eq!(add_report.applied, 0);
    assert_eq!(add_report.errors.len(), 2, "{:?}", add_report.errors);
    assert!(add_report.errors[0].contains("global file preferences.md"));
    assert!(add_report.errors[1].contains("global file requirements.md"));
    assert!(m.sections("preferences.md")[0].paths.is_empty());
    assert!(m.sections("requirements.md")[0].paths.is_empty());

    // DreamOp::Merge with explicit paths= into preferences.md or requirements.md must be rejected.
    let explicit_merge = m.apply_dream_ops_in_batch(
        &[
            DreamOp::Merge {
                file: "preferences.md".into(),
                target_title: "Terse replies".into(),
                source_titles: vec![],
                source_file: None,
                hook: None,
                content: "Updated pref.".into(),
                kind: None,
                paths: Some(vec!["crates/loom-app/**".into()]),
                rejected_alternatives: None,
            },
            DreamOp::Merge {
                file: "requirements.md".into(),
                target_title: "Offline tests".into(),
                source_titles: vec!["Scoped duplicate".into()],
                source_file: Some("decisions.md".into()),
                hook: None,
                content: "Merged req.".into(),
                kind: None,
                paths: Some(vec!["crates/loom-core/**".into()]),
                rejected_alternatives: None,
            },
        ],
        11,
        &mut HistoryBatch::new(),
    );
    assert_eq!(explicit_merge.applied, 0);
    assert_eq!(explicit_merge.errors.len(), 2, "{:?}", explicit_merge.errors);
    assert!(m.sections("decisions.md").iter().any(|s| s.title == "Scoped duplicate"), "rejected merge must not remove source");

    // DreamOp::Merge from scoped decisions.md into requirements.md with paths: None succeeds and strips inherited paths.
    let strip_merge = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "requirements.md".into(),
            target_title: "Offline tests".into(),
            source_titles: vec!["Scoped duplicate".into()],
            source_file: Some("decisions.md".into()),
            hook: Some("tests run offline".into()),
            content: "Merged offline tests requirement.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        12,
        &mut HistoryBatch::new(),
    );
    assert_eq!(strip_merge.applied, 1, "{:?}", strip_merge.errors);
    assert!(strip_merge.errors.is_empty());
    assert!(m.sections("requirements.md")[0].paths.is_empty(), "inherited paths must be stripped into global files");
    assert!(m.sections("decisions.md").is_empty(), "source entry should be removed from decisions.md");
    // Both global entries remain visible in brief_index regardless of repo paths.
    let brief = m.brief_index(&["unrelated/path.txt".into()], 4096);
    assert!(brief.contains("Terse replies") && brief.contains("Offline tests"), "{brief}");
}

#[test]
fn add_paths_replace_replaces_dead_globs_or_clears_paths() {
    let m = mem("mem_add_paths_replace");
    m.remember_with_meta(
        "decisions.md",
        "Hub protocol",
        "Lives in hub.",
        MemoryKind::Decision,
        SectionMeta { hook: Some("hub protocol"), paths: &["crates/old-crate/**".into()], ..Default::default() },
        1,
    )
    .unwrap();

    // JSON without `replace` defaults to false (append/merge).
    let append_op: DreamOp = serde_json::from_value(serde_json::json!({
        "op": "add_paths",
        "file": "decisions.md",
        "title": "Hub protocol",
        "paths": ["crates/loom-core/src/hub/**"]
    }))
    .unwrap();
    let r1 = m.apply_dream_ops_in_batch(&[append_op], 2, &mut HistoryBatch::new());
    assert_eq!(r1.applied, 1, "{:?}", r1.errors);
    assert_eq!(m.sections("decisions.md")[0].paths, vec!["crates/old-crate/**", "crates/loom-core/src/hub/**"]);

    // `replace: true` replaces dead globs instead of appending.
    let replace_op: DreamOp = serde_json::from_value(serde_json::json!({
        "op": "add_paths",
        "file": "decisions.md",
        "title": "Hub protocol",
        "paths": ["crates/loom-core/src/hub/**"],
        "replace": true
    }))
    .unwrap();
    let r2 = m.apply_dream_ops_in_batch(&[replace_op], 3, &mut HistoryBatch::new());
    assert_eq!(r2.applied, 1, "{:?}", r2.errors);
    assert_eq!(m.sections("decisions.md")[0].paths, vec!["crates/loom-core/src/hub/**"]);

    // `replace: true` with empty paths clears all globs.
    let clear_op = DreamOp::AddPaths {
        file: "decisions.md".into(),
        title: "Hub protocol".into(),
        paths: Vec::new(),
        replace: true,
    };
    let r3 = m.apply_dream_ops_in_batch(&[clear_op], 4, &mut HistoryBatch::new());
    assert_eq!(r3.applied, 1, "{:?}", r3.errors);
    assert!(m.sections("decisions.md")[0].paths.is_empty());
}

#[test]
fn dream_merge_collapses_same_file_duplicates_rejects_cross_file_and_rolls_back() {
    let m = mem("mem_merge_hardening");
    // Write two same-file duplicate titles in decisions.md.
    m.write_file(
        "decisions.md",
        "# Decisions\n\n## Dup Rule\n<!-- loom: kind=decision; hook=first -->\n\nFirst body.\n\n## Dup Rule\n<!-- loom: kind=decision; hook=second; paths=crates/loom-core/** -->\n\nSecond body.\n",
        1,
    )
    .unwrap();
    assert_eq!(m.sections("decisions.md").len(), 2);

    // Merging same-file duplicate collapses both occurrences into one section and preserves metadata.
    let r_dup = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Dup Rule".into(),
            source_titles: vec![],
            source_file: None,
            hook: Some("merged".into()),
            content: "Combined body.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        2,
        &mut HistoryBatch::new(),
    );
    assert_eq!(r_dup.applied, 1, "{:?}", r_dup.errors);
    let dec = m.sections("decisions.md");
    assert_eq!(dec.len(), 1, "same-file duplicate titles must collapse into one section");
    assert_eq!(dec[0].content, "Combined body.");
    assert_eq!(dec[0].paths, vec!["crates/loom-core/**"]);

    // Cross-file duplicate target_title not in source_titles is rejected.
    m.remember_with_meta("pitfalls.md", "Shared Title", "In pitfalls.", MemoryKind::Pitfall, SectionMeta { hook: Some("pitfall copy"), ..Default::default() }, 3).unwrap();
    m.remember_with_meta("decisions.md", "Other Source", "In decisions.", MemoryKind::Decision, SectionMeta { hook: Some("other"), ..Default::default() }, 4).unwrap();
    let err = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Shared Title".into(),
            source_titles: vec!["Other Source".into()],
            source_file: None,
            hook: Some("h".into()),
            content: "Body.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        5,
        &mut HistoryBatch::new(),
    );
    assert_eq!(err.applied, 0);
    assert!(err.errors.iter().any(|e| e.contains("already exists in pitfalls.md")), "{:?}", err.errors);

    // Cross-file merge with source_file="pitfalls.md" but target_title NOT in source_titles is also rejected.
    let err2 = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Shared Title".into(),
            source_titles: vec!["Other Source".into()],
            source_file: Some("pitfalls.md".into()),
            hook: Some("h".into()),
            content: "Body.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        6,
        &mut HistoryBatch::new(),
    );
    assert_eq!(err2.applied, 0);
    assert!(err2.errors.iter().any(|e| e.contains("already exists in pitfalls.md")), "{:?}", err2.errors);

    // Cross-file merge write failure on source file rolls back target_file without losing source.
    let dec_before = m.read("decisions.md");
    let pit_before = m.read("pitfalls.md");
    TEST_FAIL_WRITE_FILE.with(|slot| *slot.borrow_mut() = Some("pitfalls.md".into()));
    let fail_merge = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Shared Title".into(),
            source_titles: vec!["Shared Title".into(), "Other Source".into()],
            source_file: Some("pitfalls.md".into()),
            hook: Some("merged".into()),
            content: "Merged across files.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        7,
        &mut HistoryBatch::new(),
    );
    TEST_FAIL_WRITE_FILE.with(|slot| *slot.borrow_mut() = None);
    assert_eq!(fail_merge.applied, 0);
    assert!(!fail_merge.errors.is_empty());
    assert_eq!(m.read("decisions.md"), dec_before, "target_file must roll back when source removal fails");
    assert_eq!(m.read("pitfalls.md"), pit_before, "source_file must remain intact");

    // Demote write failure on source file rolls back newly created archive.md.
    assert!(!m.dir.join(ARCHIVE_FILE).exists());
    TEST_FAIL_WRITE_FILE.with(|slot| *slot.borrow_mut() = Some("pitfalls.md".into()));
    let fail_demote = m.apply_dream_ops_in_batch(
        &[DreamOp::DemoteArchive { file: "pitfalls.md".into(), title: "Shared Title".into(), reason: Some("stale".into()) }],
        8,
        &mut HistoryBatch::new(),
    );
    TEST_FAIL_WRITE_FILE.with(|slot| *slot.borrow_mut() = None);
    assert_eq!(fail_demote.applied, 0);
    assert!(!fail_demote.errors.is_empty());
    assert!(!m.dir.join(ARCHIVE_FILE).exists(), "newly created archive.md must be removed on rollback");
    assert_eq!(m.read("pitfalls.md"), pit_before, "source file must remain intact on demote failure");

    // Cross-file merge succeeds once source_file and target_title are included in source_titles.
    let ok_merge = m.apply_dream_ops_in_batch(
        &[DreamOp::Merge {
            file: "decisions.md".into(),
            target_title: "Shared Title".into(),
            source_titles: vec!["Shared Title".into(), "Other Source".into()],
            source_file: Some("pitfalls.md".into()),
            hook: Some("merged".into()),
            content: "Merged across files.".into(),
            kind: None,
            paths: None,
            rejected_alternatives: None,
        }],
        9,
        &mut HistoryBatch::new(),
    );
    assert_eq!(ok_merge.applied, 1, "{:?}", ok_merge.errors);
    assert!(m.sections("pitfalls.md").is_empty());
    assert!(m.sections("decisions.md").iter().any(|s| s.title == "Shared Title"));
}

#[test]
fn lint_detects_dead_path_globs_against_repo_root() {
    let m = mem("mem_lint_dead_paths");
    let repo = temp_home("mem_lint_repo");
    fs::create_dir_all(repo.join("crates/loom-core/src/hub")).unwrap();
    fs::create_dir_all(repo.join("target")).unwrap();
    fs::write(repo.join("crates/loom-core/src/memory.rs"), "// live").unwrap();
    fs::write(repo.join("crates/loom-core/src/hub/maint.rs"), "// live").unwrap();
    fs::write(repo.join("target/generated.rs"), "// ignored build output").unwrap();

    let abs_live = repo.join("crates/loom-core/src/memory.rs").to_string_lossy().into_owned();
    m.remember_with_meta_and_tier(
        "decisions.md",
        "Live scoped entry",
        "Covers live files.",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("all globs match real files"),
            paths: &[
                "crates/loom-core/src/memory.rs".into(),
                "crates/loom-core/src/hub".into(),
                abs_live,
                "crates/loom-core/src/hub/**".into(),
                "crates/loom-core/src/{memory,missing}.rs".into(),
                "target/**".into(),
            ],
            ..Default::default()
        },
        None,
        1,
    )
    .unwrap();
    m.remember_with_meta_and_tier(
        "pitfalls.md",
        "Dead scoped entry",
        "Old paths.",
        MemoryKind::Pitfall,
        SectionMeta {
            hook: Some("stale paths after refactor"),
            paths: &[
                "crates/loom-core/src/deleted.rs".into(),
                "crates/removed/**".into(),
            ],
            ..Default::default()
        },
        None,
        2,
    )
    .unwrap();

    let empty_resolved = HashSet::new();
    assert!(m.lint_repos(&[], &empty_resolved).is_empty(), "without repo_root, dead-path lint is skipped");

    let findings = m.lint_repos(&[repo], &empty_resolved);
    assert_eq!(findings.len(), 2, "expected 2 dead path findings (existing target/** must not be flagged): {findings:?}");
    assert!(findings.iter().all(|f| f.kind == MemoryLintKind::DeadPath && f.file == "pitfalls.md" && f.title == "Dead scoped entry"));
    assert!(findings.iter().any(|f| f.detail.contains("crates/loom-core/src/deleted.rs")));
    assert!(findings.iter().any(|f| f.detail.contains("crates/removed/**")));
}

#[test]
fn lint_detects_stale_pending_thread_references() {
    let m = mem("mem_lint_stale_pending");
    let entries = [
        ("decisions.md", "Follow-up for t-0123", "Still waiting on t-0123 to finish.", MemoryKind::Decision, "Pending land of t-0123", 1),
        ("pitfalls.md", "Duplicate tid mention", "Both @t-0456 and t-0456 are pending review.", MemoryKind::Pitfall, "pending @t-0456", 2),
        ("reference.md", "Word boundary check", "Word depending must not trigger.", MemoryKind::Reference, "depending on t-0123", 3),
        ("reference.md", "Open thread", "t-0999 is still open and pending.", MemoryKind::Reference, "pending t-0999", 4),
        ("reference.md", "Completed thread note", "Landed cleanly in t-0123.", MemoryKind::Reference, "completed in t-0123", 5),
    ];
    for (file, title, body, kind, hook, ts) in entries {
        m.remember_with_meta(file, title, body, kind, SectionMeta { hook: Some(hook), ..Default::default() }, ts).unwrap();
    }
    let resolved: HashSet<String> = ["t-0123".into(), "t-0456".into()].into_iter().collect();
    let findings = m.lint_repos(&[], &resolved);
    assert_eq!(findings.len(), 2, "expected 2 stale pending findings: {findings:?}");
    assert!(findings.iter().any(|f| f.kind == MemoryLintKind::StalePendingThread && f.file == "decisions.md" && f.title == "Follow-up for t-0123" && f.detail.contains("t-0123")));
    assert!(findings.iter().any(|f| f.kind == MemoryLintKind::StalePendingThread && f.file == "pitfalls.md" && f.title == "Duplicate tid mention" && f.detail.contains("t-0456")));
}

#[test]
fn lint_detects_duplicate_normalized_titles_across_different_topic_files() {
    let m = mem("mem_lint_dups");
    m.remember_with_meta("decisions.md", "Use UTC in tests", "Run with TZ=UTC.", MemoryKind::Decision, SectionMeta { hook: Some("utc rule"), ..Default::default() }, 1).unwrap();
    m.remember_with_meta("pitfalls.md", "  use   UTC  in tests ", "Timezone flake.", MemoryKind::Pitfall, SectionMeta { hook: Some("utc pitfall"), ..Default::default() }, 2).unwrap();
    m.remember_with_meta("reference.md", "Unique entry", "Only here.", MemoryKind::Reference, SectionMeta { hook: Some("unique"), ..Default::default() }, 3).unwrap();

    let findings = m.lint_repos(&[], &HashSet::new());
    assert_eq!(findings.len(), 1, "expected 1 cross-file duplicate: {findings:?}");
    assert_eq!(findings[0].kind, MemoryLintKind::DuplicateTitle);
    assert_eq!(findings[0].file, "pitfalls.md");
    assert!(findings[0].detail.contains("decisions.md"), "{:?}", findings[0]);
}

#[test]
fn lint_detects_malformed_and_oversized_hooks() {
    let m = mem("mem_lint_hooks");
    let ok_140 = "a".repeat(HOOK_MAX_CHARS);
    let too_long_141 = "b".repeat(HOOK_MAX_CHARS + 1);
    let raw = format!(
        "# Decisions\n\n\
         ## Valid max-length hook\n<!-- loom: kind=decision; hook={ok_140} -->\n\nBody.\n\n\
         ## Oversized hook\n<!-- loom: kind=decision; hook={too_long_141} -->\n\nBody.\n\n\
         ## Empty hook\n<!-- loom: kind=decision; hook=   -->\n\nBody.\n\n\
         ## Missing metadata\n\nNo comment line here.\n\n\
         ## Unclosed metadata\n<!-- loom: kind=decision; hook=oops\n\nBody.\n\n\
         ## Disallowed comment terminator\n<!-- loom: kind=decision; hook=bad --> trailing -->\n\nBody.\n"
    );
    m.write_file("decisions.md", &raw, 1).unwrap();

    let findings = m.lint_repos(&[], &HashSet::new());
    assert_eq!(findings.len(), 4, "expected 4 invalid hook findings (legacy section without metadata is allowed): {findings:?}");
    assert!(findings.iter().all(|f| f.kind == MemoryLintKind::InvalidHook && f.file == "decisions.md"));
    assert!(!findings.iter().any(|f| f.title == "Valid max-length hook"));
    assert!(!findings.iter().any(|f| f.title == "Missing metadata"));
    assert!(findings.iter().any(|f| f.title == "Oversized hook" && f.detail.contains("141")));
    assert!(findings.iter().any(|f| f.title == "Empty hook" && f.detail.contains("empty")));
    assert!(findings.iter().any(|f| f.title == "Unclosed metadata" && f.detail.contains("missing `-->`")));
    assert!(findings.iter().any(|f| f.title == "Disallowed comment terminator" && f.detail.contains("disallowed")));
}

#[test]
fn lint_returns_empty_for_clean_memory_and_formats_findings() {
    let m = mem("mem_lint_clean");
    m.remember_with_meta("decisions.md", "Clean rule", "All good.", MemoryKind::Decision, SectionMeta { hook: Some("short valid hook"), ..Default::default() }, 1).unwrap();
    let clean = m.lint_repos(&[], &HashSet::new());
    assert!(clean.is_empty());
    assert_eq!(format_lint_findings(&clean), "");

    let formatted = format_lint_findings(&[MemoryLintFinding {
        kind: MemoryLintKind::DeadPath,
        file: "pitfalls.md".into(),
        title: "Old path".into(),
        detail: "dead path glob `src/gone.rs` matches 0 files".into(),
    }]);
    assert!(formatted.starts_with("<memory_lint>\n"));
    assert!(formatted.contains("[dead_path] pitfalls.md :: Old path — dead path glob `src/gone.rs` matches 0 files"));
    assert!(formatted.ends_with("</memory_lint>\n"));

    // Capping at LINT_PROMPT_MAX_FINDINGS keeps prompt output bounded.
    let many: Vec<MemoryLintFinding> = (0..(LINT_PROMPT_MAX_FINDINGS + 7))
        .map(|i| MemoryLintFinding {
            kind: MemoryLintKind::InvalidHook,
            file: "decisions.md".into(),
            title: format!("Item {i}"),
            detail: "missing metadata".into(),
        })
        .collect();
    let capped = format_lint_findings(&many);
    assert!(capped.contains("(+7 more findings omitted)"), "{capped}");
    assert!(!capped.contains(&format!("Item {}", LINT_PROMPT_MAX_FINDINGS)), "{capped}");
}

#[test]
fn lint_repos_matches_globs_across_multiple_repo_roots_and_avoids_false_dead_paths() {
    let m = mem("mem_lint_multi_repo");
    let repo_a = temp_home("mem_lint_repo_a");
    let repo_b = temp_home("mem_lint_repo_b");
    fs::create_dir_all(repo_a.join("src")).unwrap();
    fs::create_dir_all(repo_a.join("generated")).unwrap();
    fs::create_dir_all(repo_a.join("vendor/lib")).unwrap();
    fs::create_dir_all(repo_b.join("pkg/api")).unwrap();
    fs::write(repo_a.join(".gitignore"), "generated/\nvendor/\n").unwrap();
    fs::write(repo_a.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(repo_a.join("generated/out.rs"), "// gitignored but exists").unwrap();
    fs::write(repo_a.join("vendor/lib/mod.rs"), "// vendored file").unwrap();
    fs::write(repo_b.join("pkg/api/handler.rs"), "// in repo B").unwrap();

    m.remember_with_meta_and_tier(
        "decisions.md",
        "Multi-repo entry",
        "Covers both repos.",
        MemoryKind::Decision,
        SectionMeta {
            hook: Some("paths across repo A and repo B"),
            paths: &[
                "src/main.rs".into(),
                "pkg/api/**".into(),
                "pkg/api/handler.rs".into(),
                "generated/**".into(),
                "vendor/**".into(),
                "nowhere/**".into(),
            ],
            ..Default::default()
        },
        None,
        1,
    )
    .unwrap();

    let findings = m.lint_repos(&[repo_a, repo_b], &HashSet::new());
    assert_eq!(findings.len(), 1, "only genuinely missing nowhere/** may be DeadPath: {findings:?}");
    assert!(findings[0].detail.contains("nowhere/**"));
}

#[test]
fn glob_check_never_emits_dead_path_on_truncated_walk_or_nonempty_skipped_dir() {
    let repo = temp_home("mem_lint_safeguard1");
    fs::create_dir_all(repo.join("a")).unwrap();
    fs::create_dir_all(repo.join("b")).unwrap();
    fs::create_dir_all(repo.join("target/gen")).unwrap();
    fs::write(repo.join("a/one.txt"), "1").unwrap();
    fs::write(repo.join("a/two.txt"), "2").unwrap();
    fs::write(repo.join("b/deep.rs"), "fn deep() {}").unwrap();
    fs::write(repo.join("target/gen/code.rs"), "fn gen() {}").unwrap();

    // 1. Truncated unprefixed walk (max_entries = 2) must return Inconclusive, never NoMatch.
    let mut walks = vec![None];
    let truncated_unprefixed = check_glob_against_roots("**/*.rs", &[repo.as_path()], &mut walks, 2);
    assert_eq!(truncated_unprefixed, GlobMatchStatus::Inconclusive);

    // 2. Truncated prefixed walk (max_entries = 1) must return Inconclusive, never NoMatch.
    let truncated_prefixed = check_glob_against_roots("a/*.rs", &[repo.as_path()], &mut walks, 1);
    assert_eq!(truncated_prefixed, GlobMatchStatus::Inconclusive);

    // 3. Unprefixed glob matching a file only inside a skipped dir (`target/`) must not return NoMatch.
    let repo_skipped = temp_home("mem_lint_safeguard1_skipped");
    fs::create_dir_all(repo_skipped.join("target/gen")).unwrap();
    fs::write(repo_skipped.join("target/gen/only.rs"), "fn only() {}").unwrap();
    let mut walks_skipped = vec![None];
    let skipped_status = check_glob_against_roots("**/*.rs", &[repo_skipped.as_path()], &mut walks_skipped, 1000);
    assert_ne!(skipped_status, GlobMatchStatus::NoMatch, "must not report DeadPath when skipped target/ holds existing files");
}

fn assert_needs_review_does_not_mutate(m: &Memory) {
    let repo = temp_home("mem_needs_review_repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/live.rs"), "fn ok() {}").unwrap();
    m.remember_with_meta(
        "reference.md",
        "Moved module",
        "Old module path.",
        MemoryKind::Reference,
        SectionMeta { hook: Some("moved module"), paths: &["src/deleted.rs".into()], source: Some("t-0042"), source_turn: Some(2), ..Default::default() },
        3,
    )
    .unwrap();
    let before = m.read("reference.md");
    let findings = m.lint_repos(&[repo], &HashSet::new());
    let review = needs_review_findings(&findings);
    assert_eq!(review.len(), 1, "{findings:?}");
    assert_eq!((review[0].file.as_str(), review[0].title.as_str()), ("reference.md", "Moved module"));
    assert_eq!(m.read("reference.md"), before, "derived needs_review must never mutate memory files");
    assert!(!before.contains("needs_review"), "needs_review must never be persisted on disk");
}

#[test]
fn memory_provenance_round_trips_and_keeps_legacy_files_byte_compatible() {
    let m = mem("mem_provenance_roundtrip");
    m.remember_with_meta("decisions.md", "Legacy rule", "Plain decision body.", MemoryKind::Decision, SectionMeta { hook: Some("legacy hook"), source: Some("t-0010"), ..Default::default() }, 1).unwrap();
    let legacy_raw = m.read("decisions.md");
    assert!(legacy_raw.contains("<!-- loom: kind=decision; hook=legacy hook; source=t-0010 -->"), "{legacy_raw}");
    assert!(!legacy_raw.contains("source_turn=") && !legacy_raw.contains("cue=") && !legacy_raw.contains("evidence=") && !legacy_raw.contains("confidence="));

    let long_cue = format!("when touching {}; {}", "a".repeat(160), "extra");
    let long_ev = format!("observed {} --> ok", "b".repeat(220));
    m.remember_with_meta(
        "pitfalls.md",
        "Check lock ordering",
        "Always lock A before B.",
        MemoryKind::Pitfall,
        SectionMeta { hook: Some("lock order rule"), source: Some("t-0042"), source_turn: Some(3), cue: Some(&long_cue), evidence: Some(&long_ev), confidence: Some(MemoryConfidence::High), verified: Some("2026-12-16"), ..Default::default() },
        2,
    )
    .unwrap();
    let raw = m.read("pitfalls.md");
    assert!(raw.contains("source=t-0042; source_turn=3;") && raw.contains("confidence=high; verified=2026-12-16") && !raw.contains("--> ok"), "{raw}");
    let secs = m.sections("pitfalls.md");
    assert_eq!(secs.len(), 1);
    assert_eq!((secs[0].source_thread(), secs[0].source_turn, secs[0].confidence), (Some("t-0042"), Some(3), Some(MemoryConfidence::High)));
    assert!(secs[0].cue.as_ref().unwrap().chars().count() <= CUE_MAX_CHARS);
    assert!(secs[0].evidence.as_ref().unwrap().chars().count() <= EVIDENCE_MAX_CHARS);

    let c_old: Candidate = serde_json::from_str(r#"{"thread":"t-0001","title":"Lock order","kind":"pitfall","content":"old","source_thread":"t-0001","source_turn":1,"cue":"old cue","evidence":"old ev","confidence":"low","ts":10}"#).unwrap();
    let c_new: Candidate = serde_json::from_str(r#"{"thread":"t-0002","title":"lock  order","kind":"pitfall","content":"new","source_turn":4,"cue":"new cue","confidence":"high","ts":20}"#).unwrap();
    assert_eq!(c_old.source_thread(), Some("t-0001"));
    let deduped = dedupe_candidates(&[c_old, c_new]);
    assert_eq!(deduped.len(), 1);
    assert_eq!((deduped[0].source_thread(), deduped[0].source_turn, deduped[0].cue.as_deref(), deduped[0].evidence.as_deref(), deduped[0].confidence), (Some("t-0001"), Some(4), Some("new cue"), Some("old ev"), Some(MemoryConfidence::High)));

    assert_needs_review_does_not_mutate(&m);
}
