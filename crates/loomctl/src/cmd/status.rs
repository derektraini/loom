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
        let out: Vec<_> = projects.iter().map(|p| serde_json::json!({"project": p, "threads": store.list_threads(&p.slug)})).collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(0);
    }
    println!("{}", store.home.display());
    if projects.is_empty() {
        println!("  (no projects)");
    }
    for p in projects {
        println!("{} [{}] {:?}  coordinator {} {} · threads {} {}", p.name, p.slug, p.status, p.coordinator.model, p.coordinator.effort, p.threads.model, p.threads.effort);
        for t in store.list_threads(&p.slug) {
            println!("  {} {:<16} {}  {}", t.id, t.display_state().label(), t.title, t.branch.unwrap_or_default());
            if !t.reason.is_empty() {
                println!("      {}", t.reason);
            }
        }
    }
    Ok(0)
}
