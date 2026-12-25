//! `loomctl status`: what is on disk, without starting a hub or touching any process.

use crate::args::Args;
use loom_core::store::Store;

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let store = match args.opt("--home")? {
        Some(h) => Store::new(h),
        None => Store::open_default(),
    };
    let json = args.flag("--json");
    let projects = store.list_projects();
    if json {
        let out: Vec<_> = projects
            .iter()
            .map(|p| {
                let grants = serde_json::json!({"always_allow_tools_count": p.always_allow_tools.len(), "outside_grants_count": p.outside_grants.len()});
                serde_json::json!({"project": p, "grants": grants, "threads": store.list_threads(&p.slug)})
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(0);
    }
    println!("{}", store.home.display());
    if projects.is_empty() {
        println!("  (no projects)");
    }
    let defaults = store.load_config().project_defaults();
    for p in projects {
        let e = p.effective(&defaults);
        println!("{} [{}] {:?}  coordinator {} {} · threads {} {}", p.name, p.slug, p.status, e.coordinator.model, e.coordinator.effort, e.threads.model, e.threads.effort);
        if !p.always_allow_tools.is_empty() || !p.outside_grants.is_empty() {
            println!("  grants: {} tool(s) always allowed inside, {} outside grant(s)", p.always_allow_tools.len(), p.outside_grants.len());
        }
        for t in store.list_threads(&p.slug) {
            println!("  {} {:<16} {}  {}", t.id, t.display_state().label(), t.title, t.branch().unwrap_or_default());
            if !t.reason().is_empty() {
                println!("      {}", t.reason());
            }
        }
    }
    Ok(0)
}
