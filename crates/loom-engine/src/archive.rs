//! Per-thread archive of raw CLI stdout lines, with size cap and rotation.
//!
//! Loom's normalized transcript keeps what the UI shows; this archive keeps the verbatim stdout
//! stream emitted by `claude` or `pi` (one line per record) so protocol issues can be diagnosed
//! after the fact. Writing is best-effort: an I/O error never interrupts a live worker session.
//!
//! Files open lazily on the first `write_line` in the stdout reader thread so spawning a session
//! never blocks the hub thread on disk I/O.

use crate::event::AgentEvent;
use crate::proc::LineHandler;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Size cap per archive file (2 MiB). With its one backup, a thread keeps at most ~4 MiB.
const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Append-only line writer that rotates `path` → `path.1` (replacing it) once writing the next
/// line would cross `max_bytes`.
pub struct RawArchive {
    path: PathBuf,
    max_bytes: u64,
    file: Option<File>,
    written: u64,
}

impl RawArchive {
    /// Prepare an archive at `path` with default limits. Does no filesystem I/O until the first
    /// line is written (on the stdout reader thread).
    pub fn open(path: PathBuf) -> Self {
        Self::with_max_bytes(path, DEFAULT_MAX_BYTES)
    }

    fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self { path, max_bytes, file: None, written: 0 }
    }

    fn open_append(&mut self) {
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            self.written = f.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(f);
        }
    }

    /// Path of the rotated backup, e.g. `raw.jsonl` → `raw.jsonl.1`.
    pub fn backup_path(path: &Path) -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".1");
        PathBuf::from(os)
    }

    /// Delete `path` and its rotated backup.
    pub fn remove_logs(path: &Path) {
        for p in [path.to_path_buf(), Self::backup_path(path)] {
            let _ = fs::remove_file(p);
        }
    }

    fn rotate(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        let _ = fs::rename(&self.path, Self::backup_path(&self.path));
        if let Ok(f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            self.written = f.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(f);
        }
    }

    /// Write one raw stdout line (appending `\n`), rotating first if the file would exceed the cap.
    pub fn write_line(&mut self, line: &str) {
        if self.file.is_none() {
            self.open_append();
        }
        let need = line.len() as u64 + 1;
        if self.max_bytes > 0 {
            // Re-read the on-disk size before rotating so a brief overlap with an earlier reader
            // (after force-stop, handoff, or restart) sees rotations or growth from the other
            // writer instead of rotating twice on a stale local counter.
            let disk_len = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
            if disk_len < self.written {
                // Another writer rotated or truncated the file out from under our handle: reopen.
                self.file = None;
                self.open_append();
            } else {
                self.written = disk_len;
            }
            if self.written > 0 && self.written.saturating_add(need) > self.max_bytes {
                self.rotate();
            }
        }
        let Some(f) = self.file.as_mut() else { return };
        let mut buf = Vec::with_capacity(line.len() + 1);
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
        if f.write_all(&buf).is_ok() {
            self.written = self.written.saturating_add(need);
        }
    }

    /// Record a marker when the stream reader dropped a line over `MAX_RECORD_BYTES`.
    pub fn write_oversized(&mut self, bytes: usize) {
        self.write_line(&format!("{{\"_loom\":\"oversized\",\"bytes\":{bytes}}}"));
    }

    pub fn flush(&mut self) {
        if let Some(f) = self.file.as_mut() {
            let _ = f.flush();
        }
    }
}

struct ArchivingHandler {
    inner: Box<dyn LineHandler>,
    archive: RawArchive,
}

impl LineHandler for ArchivingHandler {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        self.archive.write_line(line);
        self.inner.line(line)
    }

    fn oversized(&mut self, bytes: usize) -> Vec<AgentEvent> {
        self.archive.write_oversized(bytes);
        self.inner.oversized(bytes)
    }

    fn eof(&mut self, code: Option<i32>, stderr_tail: &[String]) -> Vec<AgentEvent> {
        self.archive.flush();
        self.inner.eof(code, stderr_tail)
    }
}

/// Wrap `inner` so every raw stdout line is archived to `raw_log`, when configured.
pub fn wrap_handler(inner: Box<dyn LineHandler>, raw_log: Option<&Path>) -> Box<dyn LineHandler> {
    match raw_log {
        Some(path) => Box::new(ArchivingHandler { inner, archive: RawArchive::open(path.to_path_buf()) }),
        None => inner,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("loom-archive-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn opens_lazily_appends_across_reopens_and_rotates_at_the_size_cap() {
        let dir = temp_dir("rotate");
        let path = dir.join("raw.jsonl");
        let backup1 = RawArchive::backup_path(&path);

        // Lazy open: constructing the archive touches nothing on disk until the first write.
        let mut a = RawArchive::with_max_bytes(path.clone(), 20);
        assert!(!path.exists(), "open must not touch disk on the hub thread");
        a.write_line("line-0001");
        a.write_line("line-0002");
        a.flush();
        drop(a);

        // Re-opening appends and picks up the existing on-disk size before rotating.
        let mut a = RawArchive::with_max_bytes(path.clone(), 20);
        // Writing a third 10-byte line exceeds 20 → rotates to raw.jsonl.1.
        a.write_line("line-0003");
        a.write_line("line-0004");
        a.flush();
        assert_eq!(fs::read_to_string(&backup1).unwrap(), "line-0001\nline-0002\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "line-0003\nline-0004\n");

        // Another rotation overwrites raw.jsonl.1, bounding total disk use.
        a.write_line("line-0005");
        a.flush();
        assert_eq!(fs::read_to_string(&backup1).unwrap(), "line-0003\nline-0004\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "line-0005\n");

        // An oversized-record marker rotates again when it crosses the cap and is kept intact.
        a.write_oversized(99999);
        a.flush();
        assert_eq!(fs::read_to_string(&backup1).unwrap(), "line-0005\n");
        let active = fs::read_to_string(&path).unwrap();
        assert!(active.contains("\"_loom\":\"oversized\",\"bytes\":99999"), "{active}");

        // remove_logs cleans up active + rotated backups.
        RawArchive::remove_logs(&path);
        assert!(!path.exists() && !backup1.exists());
    }

    #[test]
    fn rechecks_disk_size_when_another_writer_rotates_first() {
        let dir = temp_dir("overlap");
        let path = dir.join("raw.jsonl");
        let backup1 = RawArchive::backup_path(&path);

        let mut old_writer = RawArchive::with_max_bytes(path.clone(), 20);
        old_writer.write_line("aaaaaaaaa"); // 10 bytes
        old_writer.write_line("bbbbbbbbb"); // 20 bytes
        old_writer.flush();

        // A new session rotates the file while old_writer still holds its open handle.
        let mut new_writer = RawArchive::with_max_bytes(path.clone(), 20);
        new_writer.write_line("ccccccccc"); // rotates a+b into .1, writes c (10 bytes)
        new_writer.flush();
        assert_eq!(fs::read_to_string(&backup1).unwrap(), "aaaaaaaaa\nbbbbbbbbb\n");

        // old_writer sees disk_len (10) < self.written (20), reopens the new file, and appends
        // without clobbering .1 with a second rotation.
        old_writer.write_line("ddddddddd"); // 10 + 10 == 20: fits without rotating
        old_writer.flush();
        assert_eq!(fs::read_to_string(&backup1).unwrap(), "aaaaaaaaa\nbbbbbbbbb\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "ccccccccc\nddddddddd\n");
    }

    #[test]
    fn an_unwritable_path_is_non_fatal() {
        let dir = temp_dir("trunc");

        // Passing a directory as the log file path cannot open for writing, and never panics.
        let mut bad = RawArchive::with_max_bytes(dir.clone(), 100);
        bad.write_line("ignored");
        bad.flush();
    }
}
