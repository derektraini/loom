//! Audit (skills): quoted YAML descriptions in SKILL.md frontmatter are read the way YAML reads
//! them, so the slash picker shows the real text.

use loom_core::skills::{frontmatter, scan};
use std::path::{Path, PathBuf};

#[cfg(test)]
fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("loom-audit-skills-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("create temp skill home");
    d
}

#[cfg(test)]
fn skill(dir: &Path, folder: &str, body: &str) {
    std::fs::create_dir_all(dir.join(folder)).expect("create skill folder");
    std::fs::write(dir.join(folder).join("SKILL.md"), body).expect("write SKILL.md");
}

#[test]
fn a_double_quoted_description_unescapes_its_quotes() {
    let (_, d) = frontmatter("---\nname: interrogate\ndescription: \"Use for \\\"interrogate\\\" now.\"\n---");
    assert_eq!(d.as_deref(), Some("Use for \"interrogate\" now."));
}

#[test]
fn a_single_quoted_description_turns_doubled_quotes_into_one() {
    let h = home("sq");
    skill(&h.join(".agents/skills"), "wrap-up", "---\nname: wrap-up\ndescription: 'Never touches the session''s own repo.'\n---");
    let s = scan(&h);
    let _ = std::fs::remove_dir_all(&h);
    let w = s.iter().find(|s| s.name == "wrap-up").unwrap_or_else(|| panic!("wrap-up listed: {s:?}"));
    assert_eq!(w.description, "Never touches the session's own repo.");
}
