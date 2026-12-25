//! In-process headless batch runner (`loom --scene-batch --manifest FILE`).
//!
//! Renders element trees (and optionally GPU-rendered PNGs, reusing one headless wgpu device)
//! across many `(scene, size, theme)` jobs in a single process startup. Each job builds a fresh
//! `Runtime<UiState>` so no state leaks across scenes, and a failure in one job is recorded without
//! aborting the remaining jobs.

use crate::bridge::{Boot, initial_state};
use crate::state::UiState;
use anyhow::{Context, Result, bail};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
use rune::{App, Env, Runtime, Shadow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Stack for a parallel tree-only worker: the main thread's size, since layout can nest deeply.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct BatchJob {
    scene: String,
    #[serde(default = "default_size")]
    size: [f32; 2],
    #[serde(default = "default_theme")]
    theme: String,
    #[serde(default = "default_scale")]
    scale: f32,
    tree: Option<PathBuf>,
    snap: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct JobOutcome {
    scene: String,
    size: [f32; 2],
    theme: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn default_size() -> [f32; 2] {
    [crate::SIZE.0, crate::SIZE.1]
}

fn default_theme() -> String {
    "dark".into()
}

fn default_scale() -> f32 {
    2.0
}

fn r2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn r3(v: f32) -> f64 {
    (f64::from(v) * 1000.0).round() / 1000.0
}

fn r4(v: f32) -> f64 {
    (f64::from(v) * 10000.0).round() / 10000.0
}

fn shadow_json(s: &Shadow) -> Value {
    json!({
        "x": r2(s.x),
        "y": r2(s.y),
        "blur": r2(s.blur),
        "spread": r2(s.spread),
        "color": s.color.hex(),
        "inset": s.inset,
    })
}

/// Detect duplicate sibling keys repaired by Rune (`key#dup1`, `key#dup2`, ...) or repeated
/// non-exiting sibling keys under the same parent path.
pub fn detect_key_warnings(els: &[rune::ElementInfo]) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for e in els {
        let Some(k) = e.key.as_deref() else { continue };
        let parent = e.path.rsplit_once('/').map_or("", |(p, _)| p);
        if let Some((orig, suffix)) = k.rsplit_once("#dup")
            && !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) {
                warnings.push(format!("duplicate sibling key {orig:?} under {parent:?} (renamed to {k:?})"));
                continue;
            }
        if !e.exiting && !seen.insert((parent, k)) {
            warnings.push(format!("duplicate sibling key {k:?} under {parent:?}"));
        }
    }
    warnings
}

fn element_json<S: 'static>(rt: &Runtime<S>, e: rune::ElementInfo) -> Value {
    let mut v = json!({
        "path": e.path,
        "role": e.role,
        "rect": e.rect.map(r2),
        "opacity": r3(e.opacity),
        "layerOpacity": r3(e.layer_opacity),
        "scale": r4(e.scale),
        "blur": r2(e.blur),
        "backdropBlur": r2(e.backdrop_blur),
        "radius": r2(e.radius),
        "focusable": e.focusable,
        "focused": e.focused,
        "focusVisible": e.focus_visible,
        "inert": e.inert,
        "loopPhase": e.loop_phase,
        "fill": e.fill.hex(),
    });
    if let Some(k) = &e.key {
        v["key"] = k.clone().into();
        if let Some(pose) = rt.presented_pose(k) {
            let sh = pose.shadows();
            if !sh.is_empty() {
                v["shadows"] = sh.iter().map(shadow_json).collect::<Vec<_>>().into();
            }
        }
    }
    attach_optional_fields(&mut v, e);
    v
}

fn attach_optional_fields(v: &mut Value, e: rune::ElementInfo) {
    if let Some(l) = e.label { v["label"] = l.into(); }
    if let Some(t) = e.text { v["text"] = t.into(); }
    if let Some(c) = e.border_color { v["borderColor"] = c.hex().into(); }
    if let Some(c) = e.text_color { v["color"] = c.hex().into(); }
    if let Some(ts) = e.text_style {
        let mut style = json!({
            "size": r2(ts.size),
            "weight": r2(ts.weight),
            "lineHeight": r2(ts.line_height),
            "tracking": r2(ts.tracking),
            "italic": ts.italic,
        });
        if let Some(family) = ts.family {
            style["family"] = family.into();
        }
        v["textStyle"] = style;
    }
    if let Some(h) = e.help { v["help"] = h.into(); }
    if let Some(d) = e.description { v["description"] = d.into(); }
    if let Some(s) = e.selected { v["selected"] = s.into(); }
    if let Some(l) = e.level { v["level"] = l.into(); }
    if let Some(x) = e.expanded { v["expanded"] = x.into(); }
    if e.item_selected { v["itemSelected"] = true.into(); }
    if e.rect.iter().zip(e.target.iter()).any(|(a, b)| (a - b).abs() > 0.01) {
        v["target"] = e.target.map(r2).to_vec().into();
    }
    if e.moving { v["moving"] = true.into(); }
    if e.exiting { v["exiting"] = true.into(); }
    if e.hover > 0.001 { v["hover"] = r2(e.hover).into(); }
    if e.press > 0.001 { v["press"] = r2(e.press).into(); }
}

pub fn tree_json<S: 'static>(rt: &Runtime<S>, size: (f32, f32), scale: f32, dark: bool) -> Value {
    let raw_els = rt.elements();
    let warnings = detect_key_warnings(&raw_els);
    let els: Vec<Value> = raw_els.into_iter().map(|e| element_json(rt, e)).collect();
    json!({
        "viewport": [f64::from(size.0), f64::from(size.1)],
        "scale": f64::from(scale),
        "dark_system": dark,
        "elements": els,
        "warnings": warnings,
    })
}

struct SnapEngine {
    gpu: Gpu,
    renderer: Renderer,
    targets: HashMap<(u32, u32), Offscreen>,
}

impl SnapEngine {
    fn new() -> Self {
        let gpu = Gpu::headless();
        let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        Self { gpu, renderer, targets: HashMap::new() }
    }

    fn snap(&mut self, rt: &mut Runtime<UiState>, size: (f32, f32), scale: f32, path: &Path) -> Result<()> {
        let wp = ((size.0 * scale).round() as u32).max(1);
        let hp = ((size.1 * scale).round() as u32).max(1);
        let target = self.targets.entry((wp, hp)).or_insert_with(|| Offscreen::new(&self.gpu.device, wp, hp));
        self.renderer.render_runtime_to_offscreen(&self.gpu.device, &self.gpu.queue, target, rt);
        let rgba = target.read(&self.gpu.device);
        write_png(path, wp, hp, &rgba).with_context(|| format!("writing {}", path.display()))
    }
}

fn run_one_job(
    job: &BatchJob,
    scene_map: &HashMap<&'static str, fn(&mut UiState)>,
    snap_engine: &mut Option<SnapEngine>,
) -> Result<()> {
    let Some(&scene_fn) = scene_map.get(job.scene.as_str()) else {
        bail!("unknown scene {:?}", job.scene);
    };
    let dark = job.theme != "light";
    let sz = (job.size[0], job.size[1]);
    let mut rt = App::new(crate::spec())
        .chrome(crate::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            scene_fn(&mut s);
            s
        })
        .headless_runtime(sz, Env::new(dark, job.scale));
    // Match Rune's `--settle` (initial frame + zero-dt layout settle passes, without
    // `settle_all()` which would snap stick-bottom scroll containers and fire `on_at_bottom`).
    rt.frame(0.0);
    for _ in 0..8 {
        if !rt.frame(0.0) {
            break;
        }
    }

    if let Some(tree_path) = &job.tree {
        if let Some(parent) = tree_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let val = tree_json(&rt, sz, job.scale, dark);
        let bytes = serde_json::to_vec(&val)?;
        std::fs::write(tree_path, bytes).with_context(|| format!("writing {}", tree_path.display()))?;
    }
    if let Some(snap_path) = &job.snap {
        let engine = snap_engine.get_or_insert_with(SnapEngine::new);
        engine.snap(&mut rt, sz, job.scale, snap_path)?;
    }
    Ok(())
}

fn execute_jobs(jobs: &[BatchJob], scene_map: &HashMap<&'static str, fn(&mut UiState)>) -> Vec<Result<()>> {
    let mut snap_engine: Option<SnapEngine> = None;
    let mut results: Vec<Option<Result<()>>> = jobs.iter().map(|_| None).collect();
    let tree_only: Vec<usize> = jobs.iter().enumerate().filter(|(_, j)| j.snap.is_none()).map(|(i, _)| i).collect();
    let workers = std::thread::available_parallelism().map_or(1, usize::from).min(8).min(tree_only.len());
    if workers > 1 {
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<(usize, Result<()>)>> = Mutex::new(Vec::with_capacity(tree_only.len()));
        std::thread::scope(|scope| {
            for n in 0..workers {
                let _ = std::thread::Builder::new()
                    .name(format!("scene-batch-{n}"))
                    .stack_size(WORKER_STACK_BYTES)
                    .spawn_scoped(scope, || {
                        let mut no_engine: Option<SnapEngine> = None;
                        while let Some(&i) = tree_only.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let r = run_one_job(&jobs[i], scene_map, &mut no_engine);
                            done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
                        }
                    });
            }
        });
        for (i, r) in done.into_inner().unwrap_or_else(|e| e.into_inner()) {
            results[i] = Some(r);
        }
    }
    for (job, slot) in jobs.iter().zip(results.iter_mut()) {
        if slot.is_none() {
            *slot = Some(run_one_job(job, scene_map, &mut snap_engine));
        }
    }
    results.into_iter().map(|r| r.unwrap_or_else(|| Err(anyhow::anyhow!("scene-batch job did not run")))).collect()
}

pub fn run_from_args(args: impl IntoIterator<Item = String>) -> Result<()> {
    let mut manifest: Option<String> = None;
    let mut report_path: Option<PathBuf> = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--scene-batch" => {}
            "--manifest" => manifest = Some(it.next().context("--manifest requires a path or '-'")?),
            "--report" => report_path = Some(PathBuf::from(it.next().context("--report requires a path")?)),
            other => bail!("unknown --scene-batch argument: {other}"),
        }
    }
    let mpath = manifest.context("--manifest FILE (or '-' for stdin) is required")?;
    let raw = if mpath == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).context("reading manifest from stdin")?;
        s
    } else {
        std::fs::read_to_string(&mpath).with_context(|| format!("reading manifest {mpath}"))?
    };
    let jobs: Vec<BatchJob> = serde_json::from_str(&raw).context("parsing scene-batch manifest JSON")?;
    let scene_map: HashMap<&'static str, fn(&mut UiState)> = crate::scenes::SCENES.iter().copied().collect();
    let results = execute_jobs(&jobs, &scene_map);

    let mut outcomes: Vec<JobOutcome> = Vec::with_capacity(jobs.len());
    let mut failures = 0usize;
    for (job, result) in jobs.iter().zip(results) {
        match result {
            Ok(()) => outcomes.push(JobOutcome { scene: job.scene.clone(), size: job.size, theme: job.theme.clone(), ok: true, error: None }),
            Err(e) => {
                failures += 1;
                let msg = format!("{e:#}");
                eprintln!("scene-batch: {} ({}x{} {}) failed: {msg}", job.scene, job.size[0] as u32, job.size[1] as u32, job.theme);
                outcomes.push(JobOutcome { scene: job.scene.clone(), size: job.size, theme: job.theme.clone(), ok: false, error: Some(msg) });
            }
        }
    }
    if let Some(rpath) = report_path {
        if let Some(parent) = rpath.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&rpath, serde_json::to_vec_pretty(&outcomes)?)
            .with_context(|| format!("writing report {}", rpath.display()))?;
    }
    if failures > 0 {
        bail!("{failures} of {} scene-batch job(s) failed", jobs.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, El, col, el};

    #[test]
    fn duplicate_sibling_keys_are_reported_as_warnings() {
        let mut rt = Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| -> El {
                col().key("root").size(200.0, 100.0).child(el().key("dup").size(40.0, 20.0)).child(el().key("dup").size(40.0, 20.0))
            },
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = tree_json(&rt, (200.0, 100.0), 1.0, true);
        let warnings = tree["warnings"].as_array().expect("warnings array");
        assert!(!warnings.is_empty(), "expected duplicate sibling key warning, got none: {tree}");
        assert!(warnings[0].as_str().unwrap_or("").contains("dup"), "warning should name the key: {warnings:?}");
    }

    #[test]
    fn r2_and_r3_round_without_f32_noise() {
        assert_eq!(r2(976.05_f32), 976.05_f64);
        assert_eq!(r3(0.1234_f32), 0.123_f64);
        assert_eq!(r4(0.97_f32), 0.97_f64);
    }
}
