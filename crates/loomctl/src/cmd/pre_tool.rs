//! `loomctl pre-tool <project> [get | set <path> | clear] [--home dir] [--json]`: show, set or
//! turn off a project's `pre_tool` policy script (Project Settings > Workflow > Policy script).
//!
//! `get` (the default) only reads `project.json`. `set` checks the path as the hub does
//! (`loom_core::model::check_pre_tool`: an absolute path to an executable file) and refuses
//! anything else.
//! Exit codes: 0 done, 1 refused (unknown project, bad path), 2 usage.

use loom_core::store::Store;
use serde_json::json;

use crate::args::Args;

const USAGE: &str = "loomctl pre-tool <project> [get | set <path> | clear] [--home dir] [--json]";

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let store = match args.opt("--home")? {
        Some(h) => Store::new(h),
        None => Store::open_default(),
    };
    let json = args.flag("--json");
    let pos = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    let (slug, change) = match pos.as_slice() {
        [slug] => (slug, None),
        [slug, verb] if verb == "get" => (slug, None),
        [slug, verb] if verb == "clear" => (slug, Some(None)),
        [slug, verb, path] if verb == "set" => (slug, Some(Some(path.trim().to_owned()))),
        _ => anyhow::bail!("usage: {USAGE}"),
    };
    let projects = store.list_projects();
    if !projects.iter().any(|p| &p.slug == slug) {
        let slugs: Vec<&str> = projects.iter().map(|p| p.slug.as_str()).collect();
        eprintln!("{}", super::inspect::unknown_project("pre-tool", slug, &slugs));
        return Ok(1);
    }
    let mut project = store.load_project(slug)?;
    if let Some(next) = change {
        // An empty path is the same as clear, as in Settings.
        let next = next.filter(|p| !p.is_empty());
        if let Some(path) = &next
            && let Err(why) = loom_core::model::check_pre_tool(path)
        {
            eprintln!("loomctl pre-tool: {why}");
            return Ok(1);
        }
        project = store.load_project(slug)?;
        project.pre_tool = next;
        store.save_project(&project)?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&json!({"project": project.slug, "pre_tool": project.pre_tool}))?);
    } else {
        match &project.pre_tool {
            Some(path) => println!("{}: policy script {path}", project.slug),
            None => println!("{}: no policy script", project.slug),
        }
    }
    Ok(0)
}
