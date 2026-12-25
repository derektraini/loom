//! Image tiles and the read-only image viewer: pasted images as tiles in both composers and in
//! sent messages, and the clean read-only image preview.

use super::*;
use crate::view::viewer::Viewer;
use std::path::{Path, PathBuf};

/// A screenshot-like picture: a window with a toolbar, a sidebar, cards and a red banner.
fn screenshot(w: u32, h: u32, accent: [u8; 3]) -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([244, 245, 247, 255]));
    let mut fill = |x: u32, y: u32, rw: u32, rh: u32, c: [u8; 3]| {
        for yy in y..(y + rh).min(h) {
            for xx in x..(x + rw).min(w) {
                img.put_pixel(xx, yy, image::Rgba([c[0], c[1], c[2], 255]));
            }
        }
    };
    let (u, v) = (w / 40, h / 30);
    fill(0, 0, w, v * 3, [32, 35, 42]);
    for i in 0..3 {
        fill(u + i * u * 2, v, u, u.min(v), [[255, 95, 87], [254, 188, 46], [40, 200, 64]][i as usize]);
    }
    fill(0, v * 3, u * 9, h, [229, 231, 235]);
    for i in 0..6 {
        fill(u, v * (5 + i * 3), u * 7, v, if i == 1 { accent } else { [203, 207, 214] });
    }
    for (i, x) in [u * 11, u * 21, u * 31].into_iter().enumerate() {
        fill(x, v * 5, u * 8, v * 9, [255, 255, 255]);
        fill(x + u, v * 6, u * 6, v * 4, [[214, 228, 255], [222, 247, 230], [255, 238, 214]][i]);
        fill(x + u, v * 11, u * 4, v, [140, 146, 156]);
        fill(x + u, v * 12 + v / 2, u * 6, v / 2, [190, 195, 204]);
    }
    fill(u * 11, v * 16, u * 28, v * 3, [254, 226, 226]);
    fill(u * 11, v * 16, u / 2, v * 3, [220, 38, 38]);
    fill(u * 12, v * 17, u * 14, v, [185, 28, 28]);
    fill(u * 11, v * 21, u * 28, v * 6, [255, 255, 255]);
    fill(u * 31, v * 25, u * 8, v * 2, accent);
    img
}

/// The scene home with the project's attachments folder, and the images written into it.
fn images_home(s: &mut UiState) -> (PathBuf, Vec<PathBuf>) {
    let home = std::env::temp_dir().join("loom-scene-images");
    let att = home.join("projects").join("checkout-redesign").join(loom_core::attach::DIR);
    let _ = std::fs::create_dir_all(&att);
    let files = [
        ("CleanShot 2026-12-01 at 10.01.41@2x.png", 1440, 900, [37, 99, 235]),
        ("Pasted image 1796000000000-0.png", 1200, 800, [22, 163, 74]),
        ("footer-overlap.png", 900, 1200, [217, 119, 6]),
    ];
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, w, h, accent)| {
            let p = att.join(name);
            let _ = screenshot(*w, *h, *accent).save(&p);
            p
        })
        .collect();
    s.home = home.clone();
    for p in &paths {
        let _ = s.thumbs.get(p).wait();
    }
    (home, paths)
}

fn path_line(p: &Path) -> String {
    p.display().to_string()
}

/// The coordinator chat with a sent message carrying two images, and a draft with two more.
pub fn image_composer(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let (_, imgs) = images_home(s);
    let v = scene_view(s);
    v.conv.drain(2..);
    let src = PathBuf::from("/Users/you/Desktop/CleanShot 2026-12-01 at 10.01.41@2x.png");
    let user = conv(1, ConvBody::User { text: format!("The cart total wraps under the footer on small windows. What is going on?\n{}\n{}", path_line(&src), path_line(&imgs[2])), attachments: vec![format!("{} (copy of {})", imgs[0].display(), src.display()), imgs[2].display().to_string()] });
    v.conv[0] = user;
    set_text(v.conv[1].body.text_mut(), "Both screenshots show the footer drawn over the total row once the window is under 900 points tall. I will hand the fix to a thread.");
    s.draft = TextEdit::new("Here is the same page after the fix.");
    s.draft_images = vec![imgs[1].clone(), imgs[0].clone()];
}

/// A thread with a message that names an image, and a thread draft holding one.
pub fn image_thread(s: &mut UiState) {
    base(s);
    let (_, imgs) = images_home(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    let items = v.transcripts.entry("t-0001".into()).or_default();
    let n = items.iter().map(|i| i.n).max().unwrap_or(0) + 1;
    items.push(user(n, &format!("This is what I see after your change:\n{}", path_line(&imgs[2])), Delivery::Sent));
    s.thread_draft = TextEdit::new("And on the wide layout:");
    s.thread_draft_images = vec![imgs[0].clone()];
}

/// Read-only image preview opened on a staged image.
pub fn image_viewer(s: &mut UiState) {
    image_composer(s);
    let path = s.draft_images[1].clone();
    s.viewer = Some(Viewer::new(path));
}

/// Artifact viewer on an image with the side-by-side Coordinator/Thread chat drawer toggled open
/// and one message queued for the busy Coordinator.
pub fn image_viewer_chat(s: &mut UiState) {
    image_viewer(s);
    if let Some(v) = s.view_mut() {
        v.held = vec![loom_core::model::HeldMessage { id: 1, text: "Make the header one line.".into(), ts: 0, attachments: Vec::new() }];
    }
    if let Some(v) = &mut s.viewer {
        v.chat_open = true;
    }
}

/// Artifact viewer on an HTML prototype with the side-by-side chat drawer open.
pub fn html_viewer_chat(s: &mut UiState) {
    image_composer(s);
    let dir = std::env::temp_dir().join("loom-scene-html-viewer");
    let _ = std::fs::create_dir_all(&dir);
    let html_path = dir.join("overview-card.html");
    let body = "<!DOCTYPE html>\n<html>\n<head><title>Overview Card — Turn 2 Polish</title></head>\n<body>\n  <section id=\"card-ready-v2\" class=\"overview-card\">\n    <h2>Ready to land</h2>\n    <button class=\"contrast\">Sign &amp; Merge</button>\n  </section>\n</body>\n</html>\n";
    let _ = std::fs::write(&html_path, body);
    let mut v = Viewer::new(html_path);
    v.chat_open = true;
    v.tid_hint = Some("t-0001".into());
    s.viewer = Some(v);
}

/// Coordinator chat with inline HTML mockup & design artifact preview cards from a thread's
/// turn-versioned outbox.
pub fn coord_artifacts(s: &mut UiState) {
    base(s);
    let home = std::env::temp_dir().join("loom-scene-coord-artifacts");
    let lib = home.join("projects").join("checkout-redesign").join("library");
    let art = lib.join("artifacts").join("t-0001");
    let v1 = art.join("versions").join("v1");
    let v2 = art.join("versions").join("v2");
    let _ = std::fs::create_dir_all(&v1);
    let _ = std::fs::create_dir_all(&v2);
    let html_body = "<!DOCTYPE html>\n<html><head><title>Overview Card — Turn 2 Polish</title></head><body><h2>Ready to land</h2></body></html>\n";
    let _ = std::fs::write(art.join("overview-card.html"), html_body);
    let _ = std::fs::write(v1.join("overview-card.html"), html_body);
    let _ = std::fs::write(v2.join("overview-card.html"), html_body);
    let png = art.join("checkout-dark.png");
    let _ = screenshot(960, 640, [44, 69, 220]).save(&png);
    let _ = s.thumbs.get(&png).wait();
    s.home = home;
    if let Some(v) = s.views.get_mut("checkout-redesign") {
        let next_n = v.conv.last().map_or(1, |e| e.n + 1);
        v.conv.push(ConvEntry {
            n: next_n,
            ts: 1_796_000_200,
            body: ConvBody::Outcome(Outcome {
                text: "+2 commits · 4m".into(),
                thread: "t-0001".into(),
                title: "Design overview card polish".into(),
                status: OutcomeStatus::Ready,
                told: Vec::new(),
            }),
        });
        v.library.push(LibItem {
            id: "art-html-1".into(),
            path: "artifacts/t-0001/overview-card.html".into(),
            origin: "thread".into(),
            thread: Some("t-0001".into()),
            size: html_body.len() as u64,
            sha256: "deadbeef1234".into(),
            added: 1_796_000_200,
            versions: vec![
                LibVersion { version: 1, turn: 1, path: "artifacts/t-0001/versions/v1/overview-card.html".into(), sha256: "aaaa1111".into(), size: 112, added: 1_796_000_100 },
                LibVersion { version: 2, turn: 2, path: "artifacts/t-0001/versions/v2/overview-card.html".into(), sha256: "deadbeef1234".into(), size: html_body.len() as u64, added: 1_796_000_200 },
            ],
        });
        v.library.push(LibItem {
            id: "art-png-1".into(),
            path: "artifacts/t-0001/checkout-dark.png".into(),
            origin: "thread".into(),
            thread: Some("t-0001".into()),
            size: std::fs::metadata(&png).map_or(4096, |m| m.len()),
            sha256: "cafe5678".into(),
            added: 1_796_000_190,
            versions: vec![
                LibVersion { version: 1, turn: 2, path: "artifacts/t-0001/versions/v2/checkout-dark.png".into(), sha256: "cafe5678".into(), size: 4096, added: 1_796_000_190 },
            ],
        });
    }
}

/// Write deterministic PNG + SVG visual artifacts for the `review-artifacts` fixture scene and
/// wait for Rune's thumbnail decoder so headless captures draw them on frame 1.
pub fn review_artifact_files(s: &mut UiState) -> Vec<PathBuf> {
    let dir = std::env::temp_dir().join("loom-scene-review-artifacts");
    let _ = std::fs::create_dir_all(&dir);
    let png1 = dir.join("checkout-dark.png");
    let png2 = dir.join("footer-before.png");
    let svg = dir.join("architecture.svg");
    let _ = screenshot(960, 640, [77, 81, 207]).save(&png1);
    let _ = screenshot(960, 640, [22, 163, 74]).save(&png2);
    let svg_body = r##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="320" viewBox="0 0 480 320">
  <rect width="480" height="320" rx="16" fill="#1c1d20"/>
  <rect x="28" y="36" width="128" height="72" rx="10" fill="#2b2d33" stroke="#8b8ff0" stroke-width="2"/>
  <rect x="180" y="36" width="128" height="72" rx="10" fill="#2b2d33" stroke="#6ad496" stroke-width="2"/>
  <rect x="332" y="36" width="120" height="72" rx="10" fill="#2b2d33" stroke="#f0bd52" stroke-width="2"/>
  <path d="M156 72 H180 M308 72 H332" stroke="#a2a5aa" stroke-width="2.5"/>
  <rect x="88" y="168" width="304" height="96" rx="12" fill="#121314" stroke="#4d51cf" stroke-width="2"/>
  <circle cx="136" cy="216" r="18" fill="#4d51cf"/>
  <rect x="176" y="200" width="176" height="12" rx="6" fill="#eff0f2"/>
  <rect x="176" y="222" width="124" height="10" rx="5" fill="#84868b"/>
</svg>"##;
    let _ = std::fs::write(&svg, svg_body);
    let paths = vec![png1, svg, png2];
    for p in &paths {
        let _ = s.thumbs.get(p).wait();
    }
    paths
}
