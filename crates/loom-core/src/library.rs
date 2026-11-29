//! The project library (the Context tab): files the user added (`library/files/`) plus files
//! threads produced (`library/artifacts/<tid>/`). A real folder, so workers can simply read it.
//! Copies are snapshots: replacing the source on disk later does not change the library.

use crate::model::LibItem;
use crate::store::{read_json, write_json};
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const MAX_FILES_PER_ADD: usize = 1_000;
pub const MAX_FILE_BYTES: u64 = 480 * 1024 * 1024;
const SKIP_DIRS: [&str; 4] = ["node_modules", "target", "__pycache__", ".git"];

pub struct Library {
    pub dir: PathBuf,
}

#[derive(Debug, Default, PartialEq)]
pub struct AddOutcome {
    pub added: Vec<String>,
    /// Names that already exist; nothing was written for these. The UI asks to Replace.
    pub clashes: Vec<String>,
    pub skipped: Vec<String>,
}

fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut f = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut n = 0u64;
    loop {
        let r = f.read(&mut buf)?;
        if r == 0 {
            break;
        }
        h.update(&buf[..r]);
        n += r as u64;
    }
    Ok((h.finalize().iter().map(|b| format!("{b:02x}")).collect(), n))
}

/// A relative path with no `..`, no absolute parts and no hidden components.
fn safe_rel(rel: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in rel.components() {
        match c {
            Component::Normal(p) => {
                let s = p.to_str()?;
                if s.starts_with('.') {
                    return None;
                }
                out.push(s);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

impl Library {
    pub fn new(dir: impl Into<PathBuf>) -> Library {
        Library { dir: dir.into() }
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(self.dir.join("files"))?;
        fs::create_dir_all(self.dir.join("artifacts"))?;
        Ok(())
    }

    pub fn items(&self) -> Vec<LibItem> {
        read_json(&self.dir.join("index.json")).unwrap_or_default()
    }

    fn save(&self, items: &[LibItem]) -> Result<()> {
        write_json(&self.dir.join("index.json"), &items)
    }

    fn put(&self, items: &mut Vec<LibItem>, src: &Path, rel: &Path, origin: &str, thread: Option<&str>, ts: i64) -> Result<()> {
        let dest = self.dir.join(rel);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(src, &dest).with_context(|| format!("copy {} into the library", src.display()))?;
        let (sha256, size) = sha256_file(&dest)?;
        let path = rel.to_string_lossy().into_owned();
        items.retain(|i| i.path != path);
        let id = format!("f-{}", &sha256[..10]);
        // Identical bytes under two names keep distinct ids.
        let id = if items.iter().any(|i| i.id == id) { format!("{id}-{}", items.len()) } else { id };
        items.push(LibItem { id, path, origin: origin.to_owned(), thread: thread.map(str::to_owned), size, sha256, added: ts });
        Ok(())
    }

    /// Copy user-picked files and folders into `library/files/`. Folders keep their relative
    /// layout under the folder's own name. Hidden files, symlinks, special files and dependency
    /// folders are skipped. Existing names are reported as clashes unless `replace`.
    pub fn add_paths(&self, paths: &[PathBuf], replace: bool, ts: i64) -> Result<AddOutcome> {
        self.ensure()?;
        let mut items = self.items();
        let mut out = AddOutcome::default();
        let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
        for p in paths {
            let meta = fs::symlink_metadata(p).with_context(|| format!("{} does not exist", p.display()))?;
            let Some(name) = p.file_name().map(PathBuf::from) else { continue };
            if meta.file_type().is_symlink() {
                out.skipped.push(format!("{} (symlink)", p.display()));
            } else if meta.is_dir() {
                walk(p, &name, &mut plan, &mut out.skipped)?;
            } else if meta.is_file() {
                plan.push((p.clone(), name));
            }
        }
        if plan.len() > MAX_FILES_PER_ADD {
            bail!("{} files is more than the limit of {MAX_FILES_PER_ADD} per add", plan.len());
        }
        for (src, rel) in plan {
            let Some(rel) = safe_rel(&rel) else {
                out.skipped.push(format!("{} (hidden or unsafe name)", src.display()));
                continue;
            };
            if fs::metadata(&src).map(|m| m.len()).unwrap_or(0) > MAX_FILE_BYTES {
                out.skipped.push(format!("{} (larger than 480 MB)", src.display()));
                continue;
            }
            let rel = Path::new("files").join(rel);
            let shown = rel.to_string_lossy().into_owned();
            if self.dir.join(&rel).exists() && !replace {
                out.clashes.push(shown);
                continue;
            }
            self.put(&mut items, &src, &rel, "user", None, ts)?;
            out.added.push(shown);
        }
        self.save(&items)?;
        Ok(out)
    }

    /// Collect a thread's declared deliverables from its outbox into `library/artifacts/<tid>/`.
    /// Only regular files directly named by the report are taken; anything that escapes the
    /// outbox (absolute paths, `..`, symlinks) is refused. Never imports a whole worktree.
    pub fn ingest_outbox(&self, outbox: &Path, tid: &str, declared: &[String], ts: i64) -> Result<AddOutcome> {
        self.ensure()?;
        let mut items = self.items();
        let mut out = AddOutcome::default();
        let outbox_real = fs::canonicalize(outbox).unwrap_or_else(|_| outbox.to_path_buf());
        // No declaration (a worker that skipped the report) still surfaces top-level outbox files.
        let names: Vec<String> = if declared.is_empty() {
            fs::read_dir(outbox).map(|rd| rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default()
        } else {
            declared.to_vec()
        };
        for name in names.into_iter().take(MAX_FILES_PER_ADD) {
            let Some(rel) = safe_rel(Path::new(&name)) else {
                out.skipped.push(format!("{name} (unsafe path)"));
                continue;
            };
            let src = outbox.join(&rel);
            let Ok(meta) = fs::symlink_metadata(&src) else {
                out.skipped.push(format!("{name} (not found in outbox)"));
                continue;
            };
            let inside = fs::canonicalize(&src).map(|r| r.starts_with(&outbox_real)).unwrap_or(false);
            if !meta.is_file() || meta.file_type().is_symlink() || !inside {
                out.skipped.push(format!("{name} (not a regular file inside the outbox)"));
                continue;
            }
            let dest_rel = Path::new("artifacts").join(tid).join(&rel);
            self.put(&mut items, &src, &dest_rel, "thread", Some(tid), ts)?;
            out.added.push(dest_rel.to_string_lossy().into_owned());
        }
        self.save(&items)?;
        Ok(out)
    }

    pub fn remove(&self, id: &str) -> Result<bool> {
        let mut items = self.items();
        let Some(pos) = items.iter().position(|i| i.id == id) else { return Ok(false) };
        let it = items.remove(pos);
        if let Some(rel) = safe_rel(Path::new(&it.path)) {
            let _ = fs::remove_file(self.dir.join(rel));
        }
        self.save(&items)?;
        Ok(true)
    }

    pub fn abs(&self, item: &LibItem) -> PathBuf {
        self.dir.join(&item.path)
    }
}

fn walk(dir: &Path, rel: &Path, plan: &mut Vec<(PathBuf, PathBuf)>, skipped: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let name_s = name.to_string_lossy();
        let Ok(ft) = e.file_type() else { continue };
        if name_s.starts_with('.') || ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if SKIP_DIRS.contains(&&*name_s) {
                skipped.push(format!("{} (dependency folder)", e.path().display()));
                continue;
            }
            walk(&e.path(), &rel.join(&name), plan, skipped)?;
        } else if ft.is_file() {
            plan.push((e.path(), rel.join(&name)));
        }
        if plan.len() > MAX_FILES_PER_ADD {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_home;

    #[test]
    fn adds_files_and_folders_skipping_hidden_and_dependency_dirs() {
        let home = temp_home("lib1");
        let src = home.join("src");
        fs::create_dir_all(src.join("docs/node_modules/x")).unwrap();
        fs::create_dir_all(src.join("docs/sub")).unwrap();
        fs::write(src.join("spec.md"), "v1").unwrap();
        fs::write(src.join("docs/a.md"), "a").unwrap();
        fs::write(src.join("docs/sub/b.md"), "b").unwrap();
        fs::write(src.join("docs/.env"), "SECRET").unwrap();
        fs::write(src.join("docs/node_modules/x/i.js"), "x").unwrap();
        let lib = Library::new(home.join("library"));
        let out = lib.add_paths(&[src.join("spec.md"), src.join("docs")], false, 5).unwrap();
        assert_eq!(out.added, vec!["files/spec.md", "files/docs/a.md", "files/docs/sub/b.md"]);
        assert!(out.clashes.is_empty());
        let items = lib.items();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|i| i.origin == "user" && i.sha256.len() == 64));
        assert!(!home.join("library/files/docs/.env").exists());
    }

    #[test]
    fn a_name_clash_needs_replace_and_the_copy_is_a_snapshot() {
        let home = temp_home("lib2");
        let f = home.join("spec.md");
        fs::write(&f, "v1").unwrap();
        let lib = Library::new(home.join("library"));
        lib.add_paths(&[f.clone()], false, 1).unwrap();
        fs::write(&f, "v2 on disk").unwrap();
        assert_eq!(fs::read_to_string(home.join("library/files/spec.md")).unwrap(), "v1", "the library copy does not follow the source");
        let clash = lib.add_paths(&[f.clone()], false, 2).unwrap();
        assert_eq!(clash.clashes, vec!["files/spec.md"]);
        assert!(clash.added.is_empty());
        let replaced = lib.add_paths(&[f], true, 3).unwrap();
        assert_eq!(replaced.added, vec!["files/spec.md"]);
        assert_eq!(lib.items().len(), 1);
        assert_eq!(fs::read_to_string(home.join("library/files/spec.md")).unwrap(), "v2 on disk");
    }

    #[test]
    fn outbox_ingestion_refuses_escapes() {
        let home = temp_home("lib3");
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        fs::write(outbox.join("notes.md"), "n").unwrap();
        fs::write(home.join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(home.join("secret.txt"), outbox.join("link.txt")).unwrap();
        let lib = Library::new(home.join("library"));
        let declared = vec!["notes.md".to_owned(), "../secret.txt".to_owned(), "/etc/passwd".to_owned(), "link.txt".to_owned(), "missing.md".to_owned()];
        let out = lib.ingest_outbox(&outbox, "t-0001", &declared, 9).unwrap();
        assert_eq!(out.added, vec!["artifacts/t-0001/notes.md"]);
        assert_eq!(out.skipped.len(), 4);
        let items = lib.items();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].origin.as_str(), items[0].thread.as_deref()), ("thread", Some("t-0001")));
        assert!(lib.remove(&items[0].id).unwrap());
        assert!(lib.items().is_empty());
    }
}
