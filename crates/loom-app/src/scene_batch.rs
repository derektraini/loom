//! `loom --scene-batch JOBS.json`: render many fixture scenes in one process.
//!
//! One `loom --scene X --snap` launch pays process start, font loading and GPU device creation
//! for a single picture; the full scene sweep (every scene, light and dark) paid it ~150 times.
//! A batch reads a JSON list of jobs and renders them all from one startup:
//!
//! ```json
//! [{"scene": "conversation", "size": "1280x800", "theme": "dark", "scale": 2,
//!   "tree": "out/conversation-dark.json", "snap": "out/conversation-dark.png"}]
//! ```
//!
//! `size` (default the app's window size), `theme` (default dark), `scale` (default 2) and
//! either output are optional; a job with neither output still builds and settles the scene,
//! which proves it renders. Every job gets a fresh `Runtime<UiState>` so no state leaks from one
//! scene to the next; only the headless GPU device and renderer are shared, and they are made on
//! the first job that asks for a PNG (tree-only batches never touch the GPU).
//!
//! Prints one `scene=… theme=… ok|error=…` line per job and `batch=ok|failed jobs=N failed=M`;
//! exits non-zero when any job failed.

use crate::bridge::{Boot, initial_state};
use crate::state::UiState;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
use rune::{App, Env, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Debug, Clone)]
pub struct Job {
    pub scene: String,
    #[serde(default)]
    pub size: Option<Size>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub scale: Option<f32>,
    #[serde(default)]
    pub tree: Option<PathBuf>,
    #[serde(default)]
    pub snap: Option<PathBuf>,
}

/// `"1280x800"` or `[1280, 800]`.
#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
pub enum Size {
    Text(String),
    Pair(f32, f32),
}

impl Size {
    fn get(&self) -> Result<(f32, f32), String> {
        match self {
            Size::Pair(w, h) => Ok((*w, *h)),
            Size::Text(t) => {
                let (w, h) = t.split_once('x').ok_or_else(|| format!("size {t:?} is not WxH"))?;
                Ok((w.trim().parse().map_err(|_| format!("bad width in {t:?}"))?, h.trim().parse().map_err(|_| format!("bad height in {t:?}"))?))
            }
        }
    }
}

/// The GPU pieces one batch shares, made lazily.
struct Gfx {
    gpu: Gpu,
    renderer: Renderer,
}

/// Build a scene in a fresh headless runtime and let every transition finish.
pub fn settled(scene: &str, size: (f32, f32), dark: bool, scale: f32) -> Result<Runtime<UiState>, String> {
    let f = crate::scenes::SCENES.iter().find(|(n, _)| *n == scene).map(|(_, f)| *f).ok_or_else(|| format!("no scene named {scene:?}"))?;
    let mut rt = App::new(crate::spec())
        .chrome(crate::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, Env::new(dark, scale));
    rt.frame(0.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    Ok(rt)
}

/// The element tree in the shape `scripts/scene_assert.py` reads (a subset of Rune's `--tree`).
pub fn tree_json(rt: &Runtime<UiState>, size: (f32, f32), scene: &str, theme: &str) -> Value {
    let r2 = |v: f32| (v * 100.0).round() / 100.0;
    let els: Vec<Value> = rt
        .elements()
        .into_iter()
        .map(|e| {
            let mut v = json!({
                "path": e.path,
                "role": e.role,
                "rect": e.rect.map(r2),
                "opacity": (e.opacity * 1000.0).round() / 1000.0,
                "focusable": e.focusable,
                "focused": e.focused,
                "inert": e.inert,
                "fill": e.fill.hex(),
            });
            if e.exiting {
                v["exiting"] = true.into();
            }
            for (k, val) in [("key", e.key), ("label", e.label), ("text", e.text), ("help", e.help)] {
                if let Some(val) = val {
                    v[k] = val.into();
                }
            }
            if let Some(c) = e.text_color {
                v["color"] = c.hex().into();
            }
            v
        })
        .collect();
    json!({ "scene": scene, "theme": theme, "viewport": [size.0, size.1], "elements": els })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn run_job(job: &Job, gfx: &mut Option<Gfx>) -> Result<(), String> {
    let size = job.size.as_ref().map(Size::get).transpose()?.unwrap_or(crate::SIZE);
    let theme = job.theme.as_deref().unwrap_or("dark");
    let dark = match theme {
        "dark" => true,
        "light" => false,
        t => return Err(format!("theme {t:?} is not light or dark")),
    };
    let scale = job.scale.unwrap_or(2.0);
    let mut rt = settled(&job.scene, size, dark, scale)?;
    if let Some(tree) = &job.tree {
        let v = tree_json(&rt, size, &job.scene, theme);
        write_file(tree, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes())?;
    }
    if let Some(snap) = &job.snap {
        let g = gfx.get_or_insert_with(|| {
            let gpu = Gpu::headless();
            let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            Gfx { gpu, renderer }
        });
        let (w, h) = ((size.0 * scale).round() as u32, (size.1 * scale).round() as u32);
        let target = Offscreen::new(&g.gpu.device, w, h);
        rt.frame(1.0 / 60.0);
        g.renderer.render_runtime_to_offscreen(&g.gpu.device, &g.gpu.queue, &target, &mut rt);
        let rgba = target.read(&g.gpu.device);
        write_png(snap, w, h, &rgba).map_err(|e| format!("{}: {e}", snap.display()))?;
    }
    Ok(())
}

/// Run every job in `path`; returns the process exit code.
pub fn run(path: &Path) -> i32 {
    let jobs: Vec<Job> = match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())) {
        Ok(j) => j,
        Err(e) => {
            println!("batch=failed why=\"{}: {e}\"", path.display());
            return 2;
        }
    };
    let mut gfx = None;
    let mut failed = 0;
    for job in &jobs {
        let theme = job.theme.as_deref().unwrap_or("dark");
        match run_job(job, &mut gfx) {
            Ok(()) => println!("scene={} theme={theme} ok", job.scene),
            Err(e) => {
                failed += 1;
                println!("scene={} theme={theme} error=\"{e}\"", job.scene);
            }
        }
    }
    println!("batch={} jobs={} failed={failed}", if failed == 0 { "ok" } else { "failed" }, jobs.len());
    i32::from(failed > 0)
}

/// `--scene-batch PATH` on the command line, if given.
pub fn arg() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == "--scene-batch").and_then(|i| args.get(i + 1)).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse_from_text_or_pairs() {
        assert_eq!(Size::Text("900x560".into()).get().unwrap(), (900.0, 560.0));
        assert_eq!(Size::Pair(10.0, 20.0).get().unwrap(), (10.0, 20.0));
        assert!(Size::Text("900".into()).get().is_err());
    }

    #[test]
    fn a_tree_only_batch_renders_every_scene_without_a_gpu_and_names_unknown_ones() {
        let dir = std::env::temp_dir().join(format!("loom-scene-batch-{}", std::process::id()));
        let jobs = json!([
            {"scene": "conversation", "theme": "light", "tree": dir.join("a.json")},
            {"scene": "thread-open", "size": [900, 560], "tree": dir.join("b.json")},
            {"scene": "no-such-scene"}
        ]);
        let path = dir.join("jobs.json");
        write_file(&path, jobs.to_string().as_bytes()).unwrap();
        assert_eq!(run(&path), 1, "the unknown scene fails the batch");
        let a: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("a.json")).unwrap()).unwrap();
        assert_eq!(a["theme"], "light");
        assert!(a["elements"].as_array().unwrap().iter().any(|e| e["key"] == "composer"), "the conversation scene has its composer");
        let b: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("b.json")).unwrap()).unwrap();
        assert_eq!(b["viewport"], json!([900.0, 560.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
