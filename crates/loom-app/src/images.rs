//! Images in the composers and the transcripts: which pasted or dropped files are images, how
//! they are staged in the project's `attachments/` folder as soon as they arrive (so the tile,
//! the viewer and the agent all read the same copy), how a draft's images ride along when it
//! is sent, and which images a sent message shows as tiles instead of its raw paths.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The extensions shown as image tiles: the formats Rune decodes and the agents can read.
pub const EXTS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];

/// The header `attach::for_thread` puts over the paths it forwards to a thread.
const THREAD_HEADER: &str = "Attached files (you can read these paths):";

pub fn is_image(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// A line that is one path and nothing else: quotes, a `file://` prefix, Terminal's `\ `
/// escapes and `~/` resolved. `None` when it is not absolute.
fn line_path(line: &str, home: Option<&Path>) -> Option<PathBuf> {
    let mut s = line.trim();
    for q in ['"', '\'', '`'] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            s = &s[1..s.len() - 1];
        }
    }
    let s = s.strip_prefix("file://").unwrap_or(s).replace("\\ ", " ");
    let s = s.replace("%20", " ");
    let p = match s.strip_prefix("~/") {
        Some(rest) => home?.join(rest),
        None => PathBuf::from(s),
    };
    p.is_absolute().then_some(p)
}

/// Pasted text that is only paths to existing image files, one per line (as CleanShot or
/// Finder's Copy as Pathname give them): those files. `None` for anything else, which pastes as
/// text.
pub fn pasted_image_paths(text: &str, home: Option<&Path>) -> Option<Vec<PathBuf>> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let p = line_path(line, home).filter(|p| is_image(p) && p.is_file())?;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Copy an image into `project_dir/attachments/` (or use it in place when it is already where
/// every thread can read it). Returns where it is now.
pub fn stage(project_dir: &Path, src: &Path) -> Result<PathBuf, String> {
    let row = loom_core::attach::store(project_dir, &[src.to_path_buf()], false).pop().ok_or("nothing to store")?;
    row.stored.ok_or_else(|| row.problem.unwrap_or_else(|| "not attached".into()))
}

/// Write a pasted image (PNG bytes) straight into `project_dir/attachments/`.
pub fn stage_png(project_dir: &Path, png: &[u8]) -> Result<PathBuf, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = loom_core::attach::paste_path(ms, SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let dest = project_dir.join(loom_core::attach::DIR).join(name.file_name().ok_or("cannot save the pasted image: invalid filename")?);
    loom_core::store::write_atomic(&dest, png).map_err(|e| format!("cannot save the pasted image: {e}"))?;
    Ok(dest)
}

/// A draft's text with its images under it, one path per line: what the hub attaches (the
/// coordinator) or the thread reads.
pub fn with_images(text: &str, images: &[PathBuf]) -> String {
    let mut s = text.trim().to_owned();
    for p in images {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&p.display().to_string());
    }
    s
}

/// The images a sent message shows as tiles, and its text without the lines that only named
/// them. `attachments` are the message's `attach::lines` (the coordinator's); a thread message
/// has none, so its own lines that name an existing image are used, with the header the
/// coordinator puts over forwarded files.
pub fn message_images(text: &str, attachments: &[String]) -> (String, Vec<PathBuf>) {
    let mut images: Vec<PathBuf> = Vec::new();
    // Each attachment line is "<stored>", "<stored> (copy of <source>)" or "<source> was not attached: …".
    let mut named: Vec<PathBuf> = Vec::new();
    for l in attachments {
        if l.contains(" was not attached: ") {
            continue;
        }
        let (stored, source) = match l.split_once(" (copy of ") {
            Some((a, b)) => (PathBuf::from(a), Some(PathBuf::from(b.trim_end_matches(')')))),
            None => (PathBuf::from(l), None),
        };
        if is_image(&stored) {
            named.push(stored.clone());
            named.extend(source);
            if !images.contains(&stored) {
                images.push(stored);
            }
        }
    }
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        let bare = line.trim().strip_prefix("- ").unwrap_or(line.trim());
        match line_path(bare, None) {
            Some(p) if named.contains(&p) => continue,
            Some(p) if is_image(&p) && p.is_file() => {
                if !images.contains(&p) {
                    images.push(p);
                }
                continue;
            }
            _ => kept.push(line),
        }
    }
    // A forwarded-files header with nothing left under it goes too.
    if kept.last().is_some_and(|l| l.trim() == THREAD_HEADER) {
        kept.pop();
    }
    (kept.join("\n").trim_end().to_owned(), images)
}

/// The file name a tile and the viewer show.
pub fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Decoded images for tiles and the viewer, by path. Rune decodes them off the UI thread and
/// wakes the window when one is ready; each handle is kept for the session.
pub struct Thumbs {
    cache: RefCell<Option<rune::ImageCache>>,
    held: RefCell<HashMap<(PathBuf, bool), rune::Image>>,
    waker: Arc<Mutex<Option<rune::Waker>>>,
}

fn is_svg(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

impl Thumbs {
    pub fn new(waker: Arc<Mutex<Option<rune::Waker>>>) -> Thumbs {
        Thumbs { cache: RefCell::new(None), held: RefCell::new(HashMap::new()), waker }
    }

    fn get_sized(&self, path: &Path, viewer: bool) -> rune::Image {
        let key_viewer = viewer && is_svg(path);
        let key = (path.to_path_buf(), key_viewer);
        if let Some(img) = self.held.borrow().get(&key) {
            return img.clone();
        }
        let mut cache = self.cache.borrow_mut();
        let cache = cache.get_or_insert_with(|| {
            let slot = self.waker.clone();
            rune::ImageCache::new(Arc::new(move || {
                let w = slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(w) = w {
                    w();
                }
            }))
        });
        // Rasters decode at their own size, so one handle serves the tile (through its mips) and
        // the viewer; SVGs rasterize at 1024 pt when opened in the viewer.
        let target = if key_viewer { 1024.0 } else { 64.0 };
        let img = cache.file(path, target, 2.0);
        self.held.borrow_mut().insert(key, img.clone());
        img
    }

    /// The image at `path`, decoding or decoded for tile thumbnails.
    pub fn get(&self, path: &Path) -> rune::Image {
        self.get_sized(path, false)
    }

    /// The image at `path`, decoded at viewer resolution (1024 pt for SVGs; shared handle for rasters).
    pub fn get_for_viewer(&self, path: &Path) -> rune::Image {
        self.get_sized(path, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-images-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pasted_text_that_is_only_image_paths_becomes_images() {
        let d = tmp("paste");
        let shot = d.join("CleanShot 2026-12-01 at 10.01.41@2x.png");
        let jpg = d.join("photo.JPG");
        let doc = d.join("notes.md");
        for f in [&shot, &jpg, &doc] {
            std::fs::write(f, b"x").unwrap();
        }
        let s = shot.display().to_string();
        assert_eq!(pasted_image_paths(&s, None), Some(vec![shot.clone()]));
        // Quoted, escaped, file:// and with a trailing newline, as different apps copy it.
        assert_eq!(pasted_image_paths(&format!("'{s}'\n"), None), Some(vec![shot.clone()]));
        assert_eq!(pasted_image_paths(&s.replace(' ', "\\ "), None), Some(vec![shot.clone()]));
        assert_eq!(pasted_image_paths(&format!("file://{}", s.replace(' ', "%20")), None), Some(vec![shot.clone()]));
        // Two images, one per line, once each.
        assert_eq!(pasted_image_paths(&format!("{s}\n{}\n{s}", jpg.display()), None), Some(vec![shot.clone(), jpg.clone()]));
        let home = d.parent().unwrap();
        assert_eq!(pasted_image_paths(&format!("~/{}", jpg.strip_prefix(home).unwrap().display()), Some(home)), Some(vec![jpg.clone()]));
        // Anything else stays text: prose around a path, a non-image, a missing file, a relative path.
        assert_eq!(pasted_image_paths(&format!("look at {s}"), None), None);
        assert_eq!(pasted_image_paths(&doc.display().to_string(), None), None);
        assert_eq!(pasted_image_paths(&format!("{s}\n{}", doc.display()), None), None);
        assert_eq!(pasted_image_paths(&d.join("gone.png").display().to_string(), None), None);
        assert_eq!(pasted_image_paths("shot.png", None), None);
        assert_eq!(pasted_image_paths("  \n", None), None);
    }

    #[test]
    fn images_are_staged_in_the_project_and_ride_along_on_send() {
        let d = tmp("stage");
        let project = d.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let shot = d.join("shot.png");
        std::fs::write(&shot, b"png").unwrap();
        let staged = stage(&project, &shot).unwrap();
        assert_eq!(staged, project.join("attachments/shot.png"));
        assert_eq!(stage(&project, &staged).unwrap(), staged, "a staged file is used in place");
        let pasted = stage_png(&project, b"\x89PNG").unwrap();
        assert!(pasted.starts_with(project.join("attachments")) && name(&pasted).starts_with("Pasted image "), "{pasted:?}");
        assert_eq!(std::fs::read(&pasted).unwrap(), b"\x89PNG");
        assert!(stage(&project, &d.join("missing.png")).unwrap_err().contains("cannot read"));

        assert_eq!(with_images("  what is this?\n", std::slice::from_ref(&staged)), format!("what is this?\n{}", staged.display()));
        assert_eq!(with_images("", &[staged.clone(), pasted.clone()]), format!("{}\n{}", staged.display(), pasted.display()));
        assert_eq!(with_images("plain", &[]), "plain");
    }

    #[test]
    fn a_sent_message_shows_its_images_as_tiles_not_paths() {
        let d = tmp("message");
        let att = d.join("attachments");
        std::fs::create_dir_all(&att).unwrap();
        let shot = att.join("shot.png");
        std::fs::write(&shot, b"x").unwrap();
        let src = PathBuf::from("/Users/you/Desktop/CleanShot 1.png");
        let stored = att.join("CleanShot 1.png");
        // The coordinator: the attachment lines name the images, copies and in-place files alike.
        let text = format!("What is wrong here?\n{}\n{}\n/Users/you/notes.md", src.display(), shot.display());
        let lines = vec![format!("{} (copy of {})", stored.display(), src.display()), shot.display().to_string(), "/x/notes.md (copy of /Users/you/notes.md)".into(), "/Users/you/big.png was not attached: too large".into()];
        let (shown, images) = message_images(&text, &lines);
        assert_eq!(images, vec![stored.clone(), shot.clone()]);
        assert_eq!(shown, "What is wrong here?\n/Users/you/notes.md", "image paths leave the text; other paths stay");

        // A thread message: its own lines that name an existing image, and the forwarded header.
        let fwd = format!("Fix the footer.\n\n{THREAD_HEADER}\n- {}", shot.display());
        assert_eq!(message_images(&fwd, &[]), ("Fix the footer.".to_owned(), vec![shot.clone()]));
        // A path inside prose, or one that is gone, is left alone.
        let prose = format!("See {} please\n{}", shot.display(), att.join("gone.png").display());
        assert_eq!(message_images(&prose, &[]), (prose.clone(), vec![]));
        assert_eq!(message_images("hello", &[]), ("hello".to_owned(), vec![]));
    }

    #[test]
    fn is_image_accepts_svg_and_raster_extensions() {
        assert!(is_image(Path::new("diagram.svg")));
        assert!(is_image(Path::new("DIAGRAM.SVG")));
        assert!(is_image(Path::new("shot.png")));
        assert!(!is_image(Path::new("notes.md")));
    }
}
