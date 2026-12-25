//! Attachments for the coordinator: files the user names by absolute path (typed, dropped or
//! pasted into the composer) are copied into the project's `attachments/` folder, which the
//! coordinator's read-only tools and every worker thread can read.

use std::path::{Path, PathBuf};

/// The project's attachments folder name, under the project directory.
pub const DIR: &str = "attachments";
/// Files larger than this are named in the note but not copied.
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const MAX_FILES: usize = 10;
/// A path candidate longer than this is cut (at a character boundary) before it is tried.
const MAX_CANDIDATE_BYTES: usize = 4096;

/// One file named in a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    /// The path as the user gave it (tilde and `\ ` escapes resolved).
    pub source: PathBuf,
    /// Where the file is now, inside `attachments/`; `None` when it was not copied.
    pub stored: Option<PathBuf>,
    /// Why it was not copied.
    pub problem: Option<String>,
}

/// The absolute paths in `text` that name existing files, in order, without duplicates. A path
/// may contain spaces (macOS screenshot names do): the longest candidate that exists wins.
pub fn find_paths(text: &str, home: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            let (at, c) = chars[i];
            let prev = if i == 0 { None } else { Some(chars[i - 1].1) };
            let starts = prev.is_none_or(|p| p.is_whitespace() || "\"'`(<[".contains(p));
            let tilde = c == '~' && line[at..].starts_with("~/");
            if !starts || !(c == '/' || tilde) {
                i += 1;
                continue;
            }
            match longest_file(&line[at..], home) {
                Some((path, used)) => {
                    if !out.contains(&path) {
                        out.push(path);
                    }
                    // Skip past the match.
                    while i < chars.len() && chars[i].0 < at + used {
                        i += 1;
                    }
                }
                None => i += 1,
            }
        }
    }
    out
}

/// The longest prefix of `s` that names an existing regular file, and its byte length in `s`.
fn longest_file(s: &str, home: Option<&Path>) -> Option<(PathBuf, usize)> {
    // A candidate ends before a quote or bracket, at a space, or at the end of the line.
    let stop = s.find(['"', '`', '<', '>', '|']).unwrap_or(s.len());
    // Cap the candidate, backing up so the cut never lands inside a multi-byte character.
    let mut cut = stop.min(MAX_CANDIDATE_BYTES);
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let s = &s[..cut];
    let mut ends: Vec<usize> = s.char_indices().filter(|&(_, c)| c.is_whitespace()).map(|(i, _)| i).collect();
    ends.push(s.len());
    for &end in ends.iter().rev() {
        let mut cand = &s[..end];
        // Trailing sentence punctuation is not part of the path, unless the file has it.
        loop {
            if let Some(p) = resolve(cand, home).filter(|p| p.is_file()) {
                return Some((p, cand.len()));
            }
            match cand.chars().last() {
                Some(c) if ".,;:!?)]'".contains(c) => cand = &cand[..cand.len() - c.len_utf8()],
                _ => break,
            }
        }
    }
    None
}

/// `~/x` → `$HOME/x`; `a\ b` → `a b` (a path dragged from Terminal).
fn resolve(cand: &str, home: Option<&Path>) -> Option<PathBuf> {
    let unescaped = cand.replace("\\ ", " ");
    if let Some(rest) = unescaped.strip_prefix("~/") {
        return home.map(|h| h.join(rest));
    }
    Some(PathBuf::from(unescaped))
}

/// Copy each file into `project_dir/attachments/`. A file is used in place only when its real
/// path (symlinks and `..` resolved) lies in a folder both the coordinator and every worker
/// thread can read: `attachments/`, `library/`, and `memory/` when the project's memory is on.
/// Anything else, including other files in the project folder, is copied. An identical copy is
/// reused. Returns one row per path; paths past the per-message limit get a row saying so.
pub fn store(project_dir: &Path, paths: &[PathBuf], memory_enabled: bool) -> Vec<Attached> {
    let dir = project_dir.join(DIR);
    let root = project_dir.canonicalize().unwrap_or_else(|_| project_dir.to_path_buf());
    let mut readable = vec![root.join(DIR), root.join("library")];
    if memory_enabled {
        readable.push(root.join("memory"));
    }
    paths
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let row = |stored, problem: Option<String>| Attached { source: src.clone(), stored, problem };
            if i >= MAX_FILES {
                return row(None, Some(format!("only the first {MAX_FILES} files of a message are attached")));
            }
            let real = match src.canonicalize() {
                Ok(p) => p,
                Err(e) => return row(None, Some(format!("cannot read it: {e}"))),
            };
            if readable.iter().any(|d| real.starts_with(d)) {
                return row(Some(src.clone()), None);
            }
            let size = match std::fs::metadata(&real) {
                Ok(m) => m.len(),
                Err(e) => return row(None, Some(format!("cannot read it: {e}"))),
            };
            if size > MAX_BYTES {
                return row(None, Some(format!("too large to copy ({} MB, limit {} MB)", size / (1024 * 1024), MAX_BYTES / (1024 * 1024))));
            }
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return row(None, Some(format!("cannot create {}: {e}", dir.display())));
            }
            match copy_unique(&real, src, &dir) {
                Ok(dest) => row(Some(dest), None),
                Err(e) => row(None, Some(format!("copy failed: {e}"))),
            }
        })
        .collect()
}

/// Copy `real` into `dir`, named after `src` (what the user called it). A same-named file with
/// the same bytes is reused; one with different bytes gets a `-2`, `-3`, … suffix.
fn copy_unique(real: &Path, src: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let src_bytes = std::fs::read(real)?;
    for n in 1..1000 {
        let dest = dir.join(if n == 1 { name.clone() } else { format!("{stem}-{n}{ext}") });
        match std::fs::metadata(&dest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                crate::store::write_atomic(&dest, &src_bytes).map_err(std::io::Error::other)?;
                return Ok(dest);
            }
            Err(e) => return Err(e),
            // A different size cannot be the same file: skip it without reading it.
            Ok(m) if m.len() != src_bytes.len() as u64 => continue,
            Ok(_) => {
                if std::fs::read(&dest)? == src_bytes {
                    return Ok(dest);
                }
            }
        }
    }
    Err(std::io::Error::other("too many files with this name"))
}

/// One line per row, for the message's stored attachment list: where the file is now, or why it
/// was not attached.
pub fn lines(rows: &[Attached]) -> Vec<String> {
    rows.iter()
        .map(|r| match (&r.stored, &r.problem) {
            (Some(p), _) if *p == r.source => p.display().to_string(),
            (Some(p), _) => format!("{} (copy of {})", p.display(), r.source.display()),
            (None, why) => format!("{} was not attached: {}", r.source.display(), why.as_deref().unwrap_or("unknown")),
        })
        .collect()
}

/// The instruction block the coordinator's turn gets under the user's message, or `None` when
/// nothing was attached. It is never stored in the conversation or shown to the user.
pub fn note(lines: &[String]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let mut s = String::from("[Attachments: open each with the Read tool before you answer (it shows images). To give one to a thread, put its path in the prompt or message; threads can read these paths.]");
    for l in lines {
        s.push_str("\n- ");
        s.push_str(l);
    }
    Some(s)
}

/// `text` with the coordinator's attachment note under it.
pub fn for_coordinator(text: &str, lines: &[String]) -> String {
    match note(lines) {
        Some(n) => format!("{text}\n\n{n}"),
        None => text.to_owned(),
    }
}

/// `text` with the attachment paths under it, for a thread (a routed message, a new thread's
/// prompt): plain paths, no instructions meant for the coordinator.
pub fn for_thread(text: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        return text.to_owned();
    }
    let mut s = format!("{text}\n\nAttached files (you can read these paths):");
    for l in lines {
        s.push_str("\n- ");
        s.push_str(l);
    }
    s
}

/// Copy the files `text` names into the project and return the attachment lines for them
/// (empty when it names none). The text itself is not changed.
pub fn attach(project_dir: &Path, text: &str, home: Option<&Path>, memory_enabled: bool) -> Vec<String> {
    let paths = find_paths(text, home);
    lines(&store(project_dir, &paths, memory_enabled))
}

/// Where a pasted image is written before it is sent: outside any project, so `attach` copies
/// it into the project that receives the message. `seq` keeps two pastes in the same
/// millisecond apart.
pub fn paste_path(now_ms: u128, seq: u64) -> PathBuf {
    std::env::temp_dir().join("loom-paste").join(format!("Pasted image {now_ms}-{seq}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-attach-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_paths_with_spaces_punctuation_and_tilde() {
        let d = tmp("find");
        let shot = d.join("CleanShot 2026-12-01 at 10.01.41 AM.png");
        let doc = d.join("notes.md");
        std::fs::write(&shot, b"png").unwrap();
        std::fs::write(&doc, b"md").unwrap();
        let text = format!("Look at {}. And '{}', also {}", shot.display(), doc.display(), d.join("missing.png").display());
        assert_eq!(find_paths(&text, None), vec![shot.clone(), doc.clone()]);
        // Terminal-escaped spaces, and a tilde path.
        let escaped = shot.display().to_string().replace(' ', "\\ ");
        assert_eq!(find_paths(&format!("see {escaped}"), None), vec![shot.clone()]);
        let home = d.parent().unwrap();
        let rel = doc.strip_prefix(home).unwrap();
        assert_eq!(find_paths(&format!("~/{}", rel.display()), Some(home)), vec![doc.clone()]);
        // A directory and a mid-word slash are not attachments.
        assert!(find_paths(&format!("{} and a/b", d.display()), None).is_empty());
    }

    #[test]
    fn stores_copies_once_and_names_them_in_the_note() {
        let d = tmp("store");
        let project = d.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let src = d.join("shot.png");
        std::fs::write(&src, b"one").unwrap();
        let text = format!("what is {}?", src.display());
        let lines = attach(&project, &text, None, false);
        let dest = project.join("attachments/shot.png");
        assert_eq!(std::fs::read(&dest).unwrap(), b"one");
        assert_eq!(lines, vec![format!("{} (copy of {})", dest.display(), src.display())]);
        let out = for_coordinator(&text, &lines);
        assert!(out.starts_with(&format!("{text}\n\n[Attachments:")), "{out}");
        assert!(out.contains(&format!("\n- {} (copy of {})", dest.display(), src.display())), "{out}");
        // The thread form lists the same paths without the coordinator's instructions.
        let thread = for_thread(&text, &lines);
        assert!(thread.contains(&dest.display().to_string()) && !thread.contains("Read tool"), "{thread}");
        // The same file again reuses the copy; a different file with the same name gets a suffix.
        attach(&project, &src.display().to_string(), None, false);
        std::fs::write(&src, b"two").unwrap();
        attach(&project, &src.display().to_string(), None, false);
        assert_eq!(std::fs::read(project.join("attachments/shot-2.png")).unwrap(), b"two");
        assert!(!project.join("attachments/shot-3.png").exists());
        // Same size, different bytes: still a new suffix, not an overwrite.
        std::fs::write(&src, b"tre").unwrap();
        attach(&project, &src.display().to_string(), None, false);
        assert_eq!(std::fs::read(project.join("attachments/shot-3.png")).unwrap(), b"tre");
        assert_eq!(std::fs::read(&dest).unwrap(), b"one");
        // A file already in attachments/ is listed in place, and plain text names nothing.
        assert_eq!(attach(&project, &dest.display().to_string(), None, false), vec![dest.display().to_string()]);
        assert!(attach(&project, "no paths here /nope", None, false).is_empty());
        assert_eq!(for_coordinator("no paths here /nope", &[]), "no paths here /nope");
    }

    #[test]
    fn a_line_cut_inside_a_multibyte_character_does_not_panic() {
        // 4095 ASCII bytes, then a 3-byte character that straddles byte 4096.
        let line = format!("/{}€ tail", "a".repeat(4094));
        assert_eq!(line.as_bytes()[..4095].len(), 4095);
        assert!(!line.is_char_boundary(4096));
        assert!(find_paths(&line, None).is_empty());
        // The same after `~/` and with a long path made only of multi-byte characters.
        assert!(find_paths(&format!("see ~/{}", "é".repeat(3000)), Some(Path::new("/nonexistent"))).is_empty());
        assert!(find_paths(&format!("/{}", "日本語".repeat(1500)), None).is_empty());
    }

    #[test]
    fn only_folders_every_thread_can_read_are_used_in_place() {
        let d = tmp("readable");
        let project = d.join("project");
        for sub in ["attachments", "library", "memory"] {
            std::fs::create_dir_all(project.join(sub)).unwrap();
        }
        std::fs::write(d.join("secret.png"), b"secret").unwrap();
        std::fs::write(project.join("project.json"), b"{}").unwrap();
        std::fs::write(project.join("library/a.md"), b"lib").unwrap();
        std::fs::write(project.join("memory/m.md"), b"mem").unwrap();
        let stored = |rows: &[Attached]| rows.iter().map(|r| (r.stored.clone(), r.problem.clone())).collect::<Vec<_>>();

        // `..` under the project folder is not "inside" it: the real file is outside, so it is copied.
        let sneaky = project.join("attachments/../../secret.png");
        let rows = store(&project, std::slice::from_ref(&sneaky), false);
        assert_eq!(stored(&rows), vec![(Some(project.join("attachments/secret.png")), None)], "{rows:?}");
        assert_eq!(std::fs::read(project.join("attachments/secret.png")).unwrap(), b"secret");

        // A project file outside the readable folders (a worker cannot read it) is copied.
        let rows = store(&project, &[project.join("project.json")], false);
        assert_eq!(stored(&rows), vec![(Some(project.join("attachments/project.json")), None)], "{rows:?}");

        // A file in attachments/ or library/ stays where it is.
        let att = project.join("attachments/secret.png");
        let lib = project.join("library/a.md");
        let rows = store(&project, &[att.clone(), lib.clone()], false);
        assert_eq!(stored(&rows), vec![(Some(att), None), (Some(lib), None)]);
        assert!(!project.join("attachments/a.md").exists());

        // memory/ is readable by workers only when the project's memory is on.
        let mem = project.join("memory/m.md");
        assert_eq!(stored(&store(&project, std::slice::from_ref(&mem), true)), vec![(Some(mem), None)]);
        assert_eq!(stored(&store(&project, &[project.join("memory/m.md")], false)), vec![(Some(project.join("attachments/m.md")), None)]);

        // The project folder reached through a symlink is still the project folder.
        #[cfg(unix)]
        {
            let alias = d.join("alias");
            std::os::unix::fs::symlink(&project, &alias).unwrap();
            let via = alias.join("attachments/shot.png");
            std::fs::write(&via, b"x").unwrap();
            let rows = store(&project, std::slice::from_ref(&via), false);
            assert_eq!(stored(&rows), vec![(Some(via), None)], "an aliased path inside attachments/ is not copied again");
            assert!(!project.join("attachments/shot-2.png").exists());
        }
    }

    #[test]
    fn a_copy_does_not_read_or_clobber_what_it_cannot_inspect() {
        let d = tmp("collide");
        let dir = d.join("attachments");
        std::fs::create_dir_all(&dir).unwrap();
        let src = d.join("a.txt");
        std::fs::write(&src, b"hello").unwrap();
        std::fs::write(dir.join("a.txt"), b"a much longer, different file").unwrap();
        // A different size is skipped without a read; the next name is free.
        assert_eq!(copy_unique(&src, &src, &dir).unwrap(), dir.join("a-2.txt"));
        // An unreadable (not merely missing) name is an error, never an overwrite.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = d.join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::write(locked.join("a.txt"), b"keep").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let err = copy_unique(&src, &src, &locked);
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Running as root ignores the mode; elsewhere the error must surface.
            if let Err(e) = err {
                assert_ne!(e.kind(), std::io::ErrorKind::NotFound);
            }
            assert_eq!(std::fs::read(locked.join("a.txt")).unwrap(), b"keep");
        }
    }

    #[test]
    fn files_past_the_limit_are_named_not_silently_dropped() {
        let d = tmp("limit");
        let project = d.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let paths: Vec<PathBuf> = (0..MAX_FILES + 2)
            .map(|i| {
                let p = d.join(format!("f{i}.txt"));
                std::fs::write(&p, format!("file {i}")).unwrap();
                p
            })
            .collect();
        let rows = store(&project, &paths, false);
        assert_eq!(rows.len(), paths.len());
        assert!(rows[..MAX_FILES].iter().all(|r| r.stored.is_some() && r.problem.is_none()));
        for r in &rows[MAX_FILES..] {
            assert!(r.stored.is_none() && r.problem.as_deref().unwrap().contains("only the first 10 files"), "{r:?}");
        }
        assert!(!project.join(format!("attachments/f{MAX_FILES}.txt")).exists());
        let note = note(&lines(&rows)).unwrap();
        assert!(note.contains(&format!("{} was not attached: only the first 10 files", paths[MAX_FILES].display())), "{note}");
    }

    #[test]
    fn two_pastes_in_one_millisecond_get_different_paths() {
        assert_ne!(paste_path(5, 1), paste_path(5, 2));
        assert!(paste_path(5, 1).display().to_string().ends_with("Pasted image 5-1.png"));
    }
}
