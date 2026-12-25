//! The project library (the Context tab): files the user added (`library/files/`) plus files
//! threads produced (`library/artifacts/<tid>/`). A real folder, so workers can simply read it.
//! Copies are snapshots: replacing the source on disk later does not change the library.

use crate::model::{LibItem, LibVersion};
use crate::store::{read_json, write_json};
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const MAX_FILES_PER_ADD: usize = 1_000;
pub const MAX_FILE_BYTES: u64 = 480 * 1024 * 1024;
pub const MAX_VERSIONS_PER_ARTIFACT: usize = 20;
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
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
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
        let id = unique_id(items, &sha256);
        items.push(LibItem { id, path, origin: origin.to_owned(), thread: thread.map(str::to_owned), size, sha256, added: ts, versions: Vec::new() });
        Ok(())
    }

    fn copy_snapshot(&self, src: &Path, rel: &Path) -> Result<()> {
        let dest = self.dir.join(rel);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(src, &dest).with_context(|| format!("copy {} into the library", src.display()))?;
        Ok(())
    }

    fn seed_legacy_v1(&self, items: &mut [LibItem], tid: &str) -> Result<()> {
        if items.iter().filter(|i| i.thread.as_deref() == Some(tid)).any(|i| !i.versions.is_empty()) { return Ok(()); }
        let prefix = format!("artifacts/{tid}/");
        for it in items.iter_mut().filter(|i| i.thread.as_deref() == Some(tid)) {
            let Some(rel_s) = it.path.strip_prefix(&prefix) else { continue };
            let latest = self.dir.join(&it.path);
            if !latest.is_file() { continue; }
            let v1_rel = version_rel(tid, 1, Path::new(rel_s));
            self.copy_snapshot(&latest, &v1_rel)?;
            it.versions.push(LibVersion { version: 1, turn: 0, path: v1_rel.to_string_lossy().into_owned(), sha256: it.sha256.clone(), size: it.size, added: it.added });
        }
        Ok(())
    }

    fn prune_thread_versions(&self, items: &mut [LibItem], tid: &str) {
        let (mut kept, mut dropped) = (std::collections::HashSet::new(), std::collections::BTreeSet::new());
        for it in items.iter_mut().filter(|i| i.thread.as_deref() == Some(tid)) {
            while it.versions.len() > MAX_VERSIONS_PER_ARTIFACT { dropped.insert(it.versions.remove(0).version); }
            kept.extend(it.versions.iter().map(|v| v.version));
        }
        for ver in dropped.into_iter().filter(|v| !kept.contains(v)) {
            let _ = fs::remove_dir_all(self.dir.join("artifacts").join(tid).join("versions").join(format!("v{ver}")));
        }
    }

    fn commit_thread_snapshot(&self, items: &mut Vec<LibItem>, tid: &str, changed: &[(PathBuf, PathBuf, String, u64)], turn: u32, ts: i64, out: &mut AddOutcome) -> Result<()> {
        self.seed_legacy_v1(items, tid)?;
        let next_ver = items.iter().filter(|i| i.thread.as_deref() == Some(tid)).flat_map(|i| i.versions.iter().map(|v| v.version)).max().unwrap_or(0).saturating_add(1);
        let mut changed_paths = std::collections::HashSet::new();
        for (rel, src, sha256, size) in changed {
            let dest_rel = Path::new("artifacts").join(tid).join(rel);
            let path = dest_rel.to_string_lossy().into_owned();
            let mut versions = items.iter().find(|i| i.path == path).map(|i| i.versions.clone()).unwrap_or_default();
            self.copy_snapshot(src, &dest_rel)?;
            let ver_rel = version_rel(tid, next_ver, rel);
            self.copy_snapshot(src, &ver_rel)?;
            versions.push(LibVersion { version: next_ver, turn, path: ver_rel.to_string_lossy().into_owned(), sha256: sha256.clone(), size: *size, added: ts });
            items.retain(|i| i.path != path);
            let id = unique_id(items, sha256);
            items.push(LibItem { id, path: path.clone(), origin: "thread".to_owned(), thread: Some(tid.to_owned()), size: *size, sha256: sha256.clone(), added: ts, versions });
            changed_paths.insert(path.clone());
            out.added.push(path);
        }
        // Carry over unchanged thread artifacts into v{next_ver}/ so every snapshot resolves sibling CSS/JS/images.
        let prefix = format!("artifacts/{tid}/");
        for it in items.iter().filter(|i| i.thread.as_deref() == Some(tid) && !changed_paths.contains(&i.path)) {
            if let Some(rel_s) = it.path.strip_prefix(&prefix) && self.dir.join(&it.path).is_file() {
                self.copy_snapshot(&self.dir.join(&it.path), &version_rel(tid, next_ver, Path::new(rel_s)))?;
            }
        }
        self.prune_thread_versions(items, tid);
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
    /// Keeps `library/artifacts/<tid>/<rel>` as the latest copy and writes immutable snapshots to
    /// `library/artifacts/<tid>/versions/v<N>/<rel>` with SHA-256 dedupe and retention cap.
    /// Only regular files directly named by the report are taken; anything that escapes the
    /// outbox (absolute paths, `..`, symlinks) is refused. Never imports a whole worktree.
    pub fn ingest_outbox(&self, outbox: &Path, tid: &str, declared: &[String], turn: u32, ts: i64) -> Result<AddOutcome> {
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
        let mut changed: Vec<(PathBuf, PathBuf, String, u64)> = Vec::new();
        for name in names.into_iter().take(MAX_FILES_PER_ADD) {
            let Some(rel) = safe_rel(Path::new(&name)) else {
                out.skipped.push(format!("{name} (unsafe path)"));
                continue;
            };
            if is_reserved_artifact_rel(&rel) {
                out.skipped.push(format!("{name} (reserved versions/ path)"));
                continue;
            }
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
            let (sha256, size) = sha256_file(&src)?;
            let dest_rel = Path::new("artifacts").join(tid).join(&rel);
            let path = dest_rel.to_string_lossy().into_owned();
            let unchanged = items.iter().find(|i| i.path == path).is_some_and(|i| i.sha256 == sha256) && self.dir.join(&dest_rel).is_file();
            if !unchanged {
                changed.push((rel, src, sha256, size));
            }
        }
        if !changed.is_empty() {
            self.commit_thread_snapshot(&mut items, tid, &changed, turn, ts, &mut out)?;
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
        if let Some(tid) = it.thread.as_deref() && let Some(rel_s) = it.path.strip_prefix(&format!("artifacts/{tid}/")) {
            let vroot = self.dir.join("artifacts").join(tid).join("versions");
            if let Ok(rd) = fs::read_dir(&vroot) {
                for e in rd.flatten() {
                    let f = e.path().join(rel_s);
                    let _ = fs::remove_file(&f);
                    let mut cur = f.parent();
                    while let Some(dir) = cur {
                        if dir == vroot || !dir.starts_with(&vroot) || fs::remove_dir(dir).is_err() { break; }
                        cur = dir.parent();
                    }
                }
            }
        }
        self.save(&items)?;
        Ok(true)
    }

    pub fn abs(&self, item: &LibItem) -> PathBuf {
        self.dir.join(&item.path)
    }
}

fn is_reserved_artifact_rel(rel: &Path) -> bool {
    matches!(rel.components().next(), Some(Component::Normal(p)) if p.to_str().is_some_and(|s| s.eq_ignore_ascii_case("versions")))
}

fn unique_id(items: &[LibItem], sha256: &str) -> String {
    let base = format!("f-{}", &sha256[..10]);
    if items.iter().any(|i| i.id == base) { format!("{base}-{}", items.len()) } else { base }
}

fn version_rel(tid: &str, ver: u32, rel: &Path) -> PathBuf {
    Path::new("artifacts").join(tid).join("versions").join(format!("v{ver}")).join(rel)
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
        fs::write(src.join("docs/.hidden"), "SECRET").unwrap();
        fs::write(src.join("docs/node_modules/x/i.js"), "x").unwrap();
        let lib = Library::new(home.join("library"));
        let out = lib.add_paths(&[src.join("spec.md"), src.join("docs")], false, 5).unwrap();
        assert_eq!(out.added, vec!["files/spec.md", "files/docs/a.md", "files/docs/sub/b.md"]);
        assert!(out.clashes.is_empty());
        let items = lib.items();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|i| i.origin == "user" && i.sha256.len() == 64));
        assert!(!home.join("library/files/docs/.hidden").exists());
    }

    #[test]
    fn a_name_clash_needs_replace_and_the_copy_is_a_snapshot() {
        let home = temp_home("lib2");
        let f = home.join("spec.md");
        fs::write(&f, "v1").unwrap();
        let lib = Library::new(home.join("library"));
        lib.add_paths(std::slice::from_ref(&f), false, 1).unwrap();
        fs::write(&f, "v2 on disk").unwrap();
        assert_eq!(fs::read_to_string(home.join("library/files/spec.md")).unwrap(), "v1", "the library copy does not follow the source");
        let clash = lib.add_paths(std::slice::from_ref(&f), false, 2).unwrap();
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
        let out = lib.ingest_outbox(&outbox, "t-0001", &declared, 1, 9).unwrap();
        assert_eq!(out.added, vec!["artifacts/t-0001/notes.md"]);
        assert_eq!(out.skipped.len(), 4);
        let items = lib.items();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].origin.as_str(), items[0].thread.as_deref()), ("thread", Some("t-0001")));
        assert!(lib.remove(&items[0].id).unwrap());
        assert!(lib.items().is_empty());
    }

    #[test]
    fn keeps_user_folders_like_output_logs_build_and_pkg_while_skipping_deps() {
        let home = temp_home("lib4");
        let src = home.join("bundle");
        for sub in ["output", "logs", "build", "pkg", "node_modules", "target"] {
            fs::create_dir_all(src.join(sub)).unwrap();
            fs::write(src.join(sub).join("f.txt"), sub).unwrap();
        }
        let lib = Library::new(home.join("library"));
        let out = lib.add_paths(&[src], false, 10).unwrap();
        let mut added = out.added.clone();
        added.sort();
        assert_eq!(added, vec![
            "files/bundle/build/f.txt",
            "files/bundle/logs/f.txt",
            "files/bundle/output/f.txt",
            "files/bundle/pkg/f.txt",
        ]);
        assert_eq!(out.skipped.len(), 2, "only node_modules and target should be skipped: {:?}", out.skipped);
    }

    #[test]
    fn outbox_turn_versioning_dedupes_identical_sha256_and_preserves_latest_path() {
        let home = temp_home("lib5");
        let outbox = home.join("outbox");
        fs::create_dir_all(outbox.join("sub")).unwrap();
        let lib = Library::new(home.join("library"));
        let declared = vec!["sub/proto.html".to_owned()];

        // Turn 1: initial snapshot creates latest + versions/v1.
        fs::write(outbox.join("sub/proto.html"), "<h1>v1</h1>").unwrap();
        let o1 = lib.ingest_outbox(&outbox, "t-0414", &declared, 1, 100).unwrap();
        assert_eq!(o1.added, vec!["artifacts/t-0414/sub/proto.html"]);

        // Turn 2: identical bytes -> SHA-256 dedupe skips creating v2.
        let o2 = lib.ingest_outbox(&outbox, "t-0414", &declared, 2, 200).unwrap();
        assert!(o2.added.is_empty(), "identical bytes must dedupe: {o2:?}");
        let items = lib.items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].versions.len(), 1);
        assert_eq!(items[0].versions[0].version, 1);
        assert_eq!(items[0].versions[0].turn, 1);
        assert_eq!(items[0].versions[0].path, "artifacts/t-0414/versions/v1/sub/proto.html");

        // Turn 3: changed bytes -> latest updated, immutable v1 preserved, v2 added.
        fs::write(outbox.join("sub/proto.html"), "<h1>v2 updated</h1>").unwrap();
        let o3 = lib.ingest_outbox(&outbox, "t-0414", &declared, 3, 300).unwrap();
        assert_eq!(o3.added, vec!["artifacts/t-0414/sub/proto.html"]);
        let items = lib.items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].versions.len(), 2);
        assert_eq!((items[0].versions[0].version, items[0].versions[0].turn), (1, 1));
        assert_eq!((items[0].versions[1].version, items[0].versions[1].turn), (2, 3));
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0414/sub/proto.html")).unwrap(), "<h1>v2 updated</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0414/versions/v1/sub/proto.html")).unwrap(), "<h1>v1</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0414/versions/v2/sub/proto.html")).unwrap(), "<h1>v2 updated</h1>");

        // Removing the item removes latest + all version snapshots.
        assert!(lib.remove(&items[0].id).unwrap());
        assert!(!home.join("library/artifacts/t-0414/sub/proto.html").exists());
        assert!(!home.join("library/artifacts/t-0414/versions/v1/sub/proto.html").exists());
        assert!(!home.join("library/artifacts/t-0414/versions/v2/sub/proto.html").exists());
    }

    #[test]
    fn outbox_turn_versioning_enforces_20_version_retention_cap() {
        let home = temp_home("lib6");
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        let lib = Library::new(home.join("library"));
        let declared = vec!["card.html".to_owned()];

        for t in 1..=25u32 {
            fs::write(outbox.join("card.html"), format!("<div>turn {t}</div>")).unwrap();
            lib.ingest_outbox(&outbox, "t-0415", &declared, t, i64::from(t) * 10).unwrap();
        }
        let items = lib.items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].versions.len(), MAX_VERSIONS_PER_ARTIFACT);
        assert_eq!(items[0].versions.first().unwrap().version, 6);
        assert_eq!(items[0].versions.last().unwrap().version, 25);
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/card.html")).unwrap(), "<div>turn 25</div>");
        for pruned in 1..=5 {
            assert!(!home.join(format!("library/artifacts/t-0415/versions/v{pruned}/card.html")).exists(), "v{pruned} must be pruned");
        }
        for kept in 6..=25 {
            assert!(home.join(format!("library/artifacts/t-0415/versions/v{kept}/card.html")).exists(), "v{kept} must remain");
        }
    }

    #[test]
    fn legacy_lib_item_json_without_versions_field_deserializes_and_upgrades_on_next_turn() {
        let home = temp_home("lib7");
        let lib = Library::new(home.join("library"));
        lib.ensure().unwrap();
        let latest = home.join("library/artifacts/t-0009/doc.html");
        fs::create_dir_all(latest.parent().unwrap()).unwrap();
        fs::write(&latest, "<p>old</p>").unwrap();
        let (old_sha, old_size) = sha256_file(&latest).unwrap();
        // Legacy index.json without "versions" key.
        let legacy = serde_json::json!([{
            "id": "f-legacy0001",
            "path": "artifacts/t-0009/doc.html",
            "origin": "thread",
            "thread": "t-0009",
            "size": old_size,
            "sha256": old_sha,
            "added": 42
        }]);
        fs::write(home.join("library/index.json"), serde_json::to_string_pretty(&legacy).unwrap()).unwrap();
        let loaded = lib.items();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].versions.is_empty());

        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        fs::write(outbox.join("doc.html"), "<p>new</p>").unwrap();
        lib.ingest_outbox(&outbox, "t-0009", &["doc.html".to_owned()], 2, 100).unwrap();
        let upgraded = lib.items();
        assert_eq!(upgraded[0].versions.len(), 2);
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0009/versions/v1/doc.html")).unwrap(), "<p>old</p>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0009/versions/v2/doc.html")).unwrap(), "<p>new</p>");
    }

    #[test]
    fn html_only_turn_preserves_sibling_assets_in_new_version_snapshot() {
        let home = temp_home("lib8");
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        let lib = Library::new(home.join("library"));

        // Turn 1: HTML + CSS declared together.
        fs::write(outbox.join("p.html"), "<link rel='stylesheet' href='style.css'><h1>v1</h1>").unwrap();
        fs::write(outbox.join("style.css"), "h1 { color: red; }").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["p.html".into(), "style.css".into()], 1, 100).unwrap();

        // Turn 2: only HTML changes; style.css is unchanged (even if omitted from declared list).
        fs::write(outbox.join("p.html"), "<link rel='stylesheet' href='style.css'><h1>v2</h1>").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["p.html".into()], 2, 200).unwrap();

        // Both v1 and v2 snapshots contain p.html and style.css coherently.
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v1/p.html")).unwrap(), "<link rel='stylesheet' href='style.css'><h1>v1</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v1/style.css")).unwrap(), "h1 { color: red; }");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v2/p.html")).unwrap(), "<link rel='stylesheet' href='style.css'><h1>v2</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v2/style.css")).unwrap(), "h1 { color: red; }");

        // Turn 3: only CSS changes -> v3 snapshot carries over v2 HTML + v3 CSS.
        fs::write(outbox.join("style.css"), "h1 { color: blue; }").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["style.css".into()], 3, 300).unwrap();
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v3/p.html")).unwrap(), "<link rel='stylesheet' href='style.css'><h1>v2</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v3/style.css")).unwrap(), "h1 { color: blue; }");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v1/style.css")).unwrap(), "h1 { color: red; }");
    }

    #[test]
    fn outbox_ingestion_rejects_reserved_versions_prefix_to_protect_snapshots() {
        let home = temp_home("lib9");
        let outbox = home.join("outbox");
        fs::create_dir_all(outbox.join("versions/v1")).unwrap();
        let lib = Library::new(home.join("library"));

        fs::write(outbox.join("proto.html"), "<h1>immutable v1</h1>").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["proto.html".into()], 1, 100).unwrap();

        // Malicious or accidental outbox deliverables targeting versions/ (any case on macOS) must be rejected.
        fs::write(outbox.join("versions/v1/proto.html"), "<h1>TAMPERED</h1>").unwrap();
        let out = lib.ingest_outbox(&outbox, "t-0415", &["versions/v1/proto.html".into(), "Versions/v1/proto.html".into(), "VERSIONS/v1/proto.html".into()], 2, 200).unwrap();
        assert!(out.added.is_empty());
        assert_eq!(out.skipped.len(), 3);
        assert!(out.skipped.iter().all(|s| s.contains("reserved versions/")));
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v1/proto.html")).unwrap(), "<h1>immutable v1</h1>");
    }

    #[test]
    fn identical_bytes_still_dedupe_after_multi_file_pruning() {
        let home = temp_home("lib10");
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        let lib = Library::new(home.join("library"));

        fs::write(outbox.join("stable.html"), "<h1>stable</h1>").unwrap();
        fs::write(outbox.join("churn.html"), "<h1>c1</h1>").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["stable.html".into(), "churn.html".into()], 1, 10).unwrap();

        // 21 turns of churn on churn.html prune v1 from stable.html's recorded versions.
        for t in 2..=22u32 {
            fs::write(outbox.join("churn.html"), format!("<h1>c{t}</h1>")).unwrap();
            lib.ingest_outbox(&outbox, "t-0415", &["churn.html".into()], t, i64::from(t) * 10).unwrap();
        }
        // Re-declaring identical stable.html must still dedupe with zero new versions created.
        let out = lib.ingest_outbox(&outbox, "t-0415", &["stable.html".into()], 23, 230).unwrap();
        assert!(out.added.is_empty(), "identical bytes must dedupe after pruning: {out:?}");
        assert!(!home.join("library/artifacts/t-0415/versions/v23").exists());
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v22/stable.html")).unwrap(), "<h1>stable</h1>");
    }

    #[test]
    fn unrelated_file_churn_does_not_delete_prototypes_prior_versions() {
        let home = temp_home("lib11");
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).unwrap();
        let lib = Library::new(home.join("library"));

        // Turn 1 & 2: prototype.html gets v1 and v2; notes.md gets v1.
        fs::write(outbox.join("prototype.html"), "<h1>proto v1</h1>").unwrap();
        fs::write(outbox.join("notes.md"), "n1").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["prototype.html".into(), "notes.md".into()], 1, 10).unwrap();
        fs::write(outbox.join("prototype.html"), "<h1>proto v2</h1>").unwrap();
        lib.ingest_outbox(&outbox, "t-0415", &["prototype.html".into()], 2, 20).unwrap();

        // Turns 3..=24: 22 turns of unrelated notes.md churn (> 20 retention cap).
        for t in 3..=24u32 {
            fs::write(outbox.join("notes.md"), format!("n{t}")).unwrap();
            lib.ingest_outbox(&outbox, "t-0415", &["notes.md".into()], t, i64::from(t) * 10).unwrap();
        }
        let items = lib.items();
        let proto = items.iter().find(|i| i.path.ends_with("prototype.html")).unwrap();
        let notes = items.iter().find(|i| i.path.ends_with("notes.md")).unwrap();
        // Prototype keeps BOTH v1 and v2 intact on disk; notes.md keeps its newest 20 versions.
        assert_eq!(proto.versions.len(), 2);
        assert_eq!((proto.versions[0].version, proto.versions[1].version), (1, 2));
        assert_eq!(notes.versions.len(), MAX_VERSIONS_PER_ARTIFACT);
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v1/prototype.html")).unwrap(), "<h1>proto v1</h1>");
        assert_eq!(fs::read_to_string(home.join("library/artifacts/t-0415/versions/v2/prototype.html")).unwrap(), "<h1>proto v2</h1>");
        // Unreferenced old notes-only snapshot (v3) is pruned while v1/v2 stay because prototype.html owns them.
        assert!(!home.join("library/artifacts/t-0415/versions/v3").exists());
    }
}
