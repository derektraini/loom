//! `loomctl inspect <project> [--home dir] [--json]`: one project's effective settings, as Loom
//! acts on them. Each overridable setting says whether it comes from the project or from the Loom
//! default in `config.json`. Read-only: it reads plain files, takes no hub lock, starts nothing,
//! and writes nothing. An unknown slug exits 1 with the nearest slug as a "Did you mean" hint.
//!
//! The idea (print the merged config, defaults, and what is discovered) comes from `egin info`.

use loom_core::coordinator::prompt::{
    Event, Packet, PromptBreakdown, PromptSnapshot, assemble_with_breakdown, worker_brief_breakdown,
};
use loom_core::model::{Config, Overridable, Project, ThreadMeta};
use loom_core::store::Store;
use serde_json::{Value, json};

use crate::args::Args;

struct InspectOpts {
    prompts: bool,
    thread: Option<String>,
    snapshot: bool,
}

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let store = match args.opt("--home")? {
        Some(h) => Store::new(h),
        None => Store::open_default(),
    };
    let prompts = args.flag("--prompts");
    let thread = args.opt("--thread")?;
    let snapshot = args.flag("--snapshot");
    let json = args.flag("--json");
    let pos = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    let [slug] = pos.as_slice() else {
        anyhow::bail!("needs one project slug: loomctl inspect <project> [--prompts] [--thread <tid>] [--snapshot] [--home dir] [--json]");
    };
    let projects = store.list_projects();
    let Some(project) = projects.iter().find(|p| &p.slug == slug) else {
        let slugs: Vec<&str> = projects.iter().map(|p| p.slug.as_str()).collect();
        eprintln!("{}", unknown_project("inspect", slug, &slugs));
        return Ok(1);
    };
    let mut threads = store.list_threads(&project.slug);
    threads.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(tid) = thread.as_deref()
        && !threads.iter().any(|t| t.id == tid)
    {
        eprintln!("loomctl inspect: no thread `{tid}` in project `{}`.", project.slug);
        return Ok(1);
    }
    let opts = InspectOpts { prompts, thread, snapshot };
    let report = report(&store, &store.load_config(), project, &threads, &skills(), &opts);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", text(&report, &opts));
    }
    Ok(0)
}

/// The message for a slug that matches no project, with the nearest slug when one is close.
pub(crate) fn unknown_project(command: &str, slug: &str, slugs: &[&str]) -> String {
    let mut s = format!("loomctl {command}: no project `{slug}`.");
    match suggest(slug, slugs) {
        Some(near) => s.push_str(&format!(" Did you mean `{near}`?")),
        None if slugs.is_empty() => s.push_str(" There are no projects."),
        None => s.push_str(&format!(" Projects: {}.", slugs.join(", "))),
    }
    s
}

/// Edit distance (insert, delete, substitute; each costs 1), over chars.
fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (up + 1).min(row[j] + 1).min(diag + usize::from(ca != *cb));
            diag = up;
        }
    }
    row[b.len()]
}

/// The nearest candidate (case-insensitive), if it is close enough to be a typo: at most a third
/// of the longer name's length, and never more than 3 edits. Ties go to the first candidate.
fn suggest<'a>(want: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let want = want.to_lowercase();
    candidates
        .iter()
        .map(|c| (levenshtein(&want, &c.to_lowercase()), *c))
        .filter(|(d, c)| *d <= (want.chars().count().max(c.chars().count()) / 3).clamp(1, 3))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// The skills pi loads for this user (follows `HOME` and `PI_CODING_AGENT_DIR`), as name and
/// description.
fn skills() -> Vec<(String, String)> {
    let mut catalog = loom_core::skills::Catalog::default();
    catalog.refresh();
    catalog.skills.into_iter().filter(|s| s.loads_on("pi")).map(|s| (s.name, s.description)).collect()
}

/// One overridable setting: the value Loom uses, where it comes from, and the Loom default.
fn setting(p: &Project, f: Overridable, value: Value, default: Value) -> Value {
    json!({"value": value, "source": if p.overrides(f) { "project" } else { "default" }, "default": default})
}

fn coordinator_breakdown(store: &Store, cfg: &Config, p: &Project, threads: &[ThreadMeta]) -> PromptBreakdown {
    let d = cfg.project_defaults();
    let settings = p.effective(&d);
    let instructions = loom_core::model::combined_instructions(&cfg.instructions, &store.instructions(&p.slug));
    let mem = loom_core::memory::Memory::new(store.memory_dir(&p.slug));
    let memory_index = mem.index();
    let preferences = mem.preferences();
    let library = loom_core::library::Library::new(store.library_dir(&p.slug)).items();
    let (plan, plan_meta) = store.plan(&p.slug);
    let conversation = store.conversation(&p.slug);
    let routing_rules = store.routing_rules(&p.slug);
    let routing_stats = store.routing_stats(&p.slug);
    let routing_calibration = if routing_stats.paused { String::new() } else { routing_stats.cached_brief.clone() };
    let mut safeguards = std::collections::BTreeMap::new();
    for t in threads {
        let checks = store.checks(&p.slug, &t.id);
        if !checks.is_empty() {
            safeguards.insert(t.id.clone(), (checks, None));
        }
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |dur| dur.as_secs() as i64);
    let ev = Event::UserMessage { id: String::new(), text: String::new(), attachments: vec![] };
    let advisors = std::collections::BTreeMap::new();
    let (_, breakdown) = assemble_with_breakdown(&Packet {
        project: p,
        other_projects: &[],
        settings: &settings,
        supported_efforts: &[],
        routing_calibration: &routing_calibration,
        routing_rules: &routing_rules,
        instructions: &instructions,
        memory_index: &memory_index,
        preferences: &preferences,
        library: &library,
        threads,
        safeguards: &safeguards,
        advisors: &advisors,
        plan: &plan,
        plan_updated: plan_meta.updated_at,
        conversation: &conversation,
        now,
        event: &ev,
    });
    breakdown
}

fn thread_prompt_entry(store: &Store, slug: &str, t: &ThreadMeta) -> Value {
    let brief_path = store.thread_dir(slug, &t.id).join("brief.md");
    match std::fs::read_to_string(&brief_path) {
        Ok(brief) => json!({
            "tid": t.id,
            "title": t.title,
            "brief_present": true,
            "breakdown": worker_brief_breakdown(&brief),
        }),
        Err(_) => json!({
            "tid": t.id,
            "title": t.title,
            "brief_present": false,
            "breakdown": Value::Null,
        }),
    }
}

fn settings_report(p: &Project, cfg: &Config) -> (Value, usize, bool) {
    let d = cfg.project_defaults();
    let e = p.effective(&d);
    use Overridable::{
        Advisor, AdvisorReview, AutoContinueOnLimit, Autopilot, AutopilotAdvisorThreshold, AutopilotFixVerification,
        AutopilotMaxLoops, Coordinator, MaxParallel, MemoryEnabled, Notifications, PermissionMode, PrLandingMode,
        PullRequests, RequireGoAhead, SafeguardNudge, Threads,
    };
    let settings = json!({
        "coordinator": setting(p, Coordinator, json!(e.coordinator), json!(d.coordinator)),
        "threads": setting(p, Threads, json!(e.threads), json!(d.threads)),
        "advisor": setting(p, Advisor, json!(e.advisor), json!(d.advisor)),
        "advisor_review": setting(p, AdvisorReview, json!(e.advisor_review), json!(d.advisor_review)),
        "permission_mode": setting(p, PermissionMode, json!(e.permission_mode), json!(d.permission_mode)),
        "max_parallel_threads": setting(p, MaxParallel, json!(e.max_parallel_threads), json!(d.max_parallel_threads)),
        "require_go_ahead": setting(p, RequireGoAhead, json!(e.require_go_ahead), json!(d.require_go_ahead)),
        "auto_continue_on_limit": setting(p, AutoContinueOnLimit, json!(e.auto_continue_on_limit), json!(d.auto_continue_on_limit)),
        "pull_requests": setting(p, PullRequests, json!(e.pull_requests), json!(d.pull_requests)),
        "pr_landing_mode": setting(p, PrLandingMode, json!(e.pr_landing_mode), json!(d.pr_landing_mode)),
        "safeguard_nudge": setting(p, SafeguardNudge, json!(e.safeguard_nudge), json!(d.safeguard_nudge)),
        "autopilot": setting(p, Autopilot, json!(e.autopilot), json!(d.autopilot)),
        "autopilot_advisor_threshold": setting(p, AutopilotAdvisorThreshold, json!(e.autopilot_advisor_threshold), json!(d.autopilot_advisor_threshold)),
        "autopilot_max_loops": setting(p, AutopilotMaxLoops, json!(e.autopilot_max_loops), json!(d.autopilot_max_loops)),
        "autopilot_fix_verification": setting(p, AutopilotFixVerification, json!(e.autopilot_fix_verification), json!(d.autopilot_fix_verification)),
        "notifications": setting(p, Notifications, json!(e.notifications), json!(d.notifications)),
        "memory_enabled": setting(p, MemoryEnabled, json!(e.memory_enabled), json!(d.memory_enabled)),
    });
    (settings, e.parallel_cap(), e.memory_enabled)
}

fn report(store: &Store, cfg: &Config, p: &Project, threads: &[ThreadMeta], skills: &[(String, String)], opts: &InspectOpts) -> Value {
    let (settings, parallel_cap, memory_enabled) = settings_report(p, cfg);
    // The folders every thread of the project is given beside its worktree, as the hub adds them
    // when it opens a session: the library, the chat attachments, the memory (when on), and the
    // project's other repositories (all but the thread's own). Each thread also gets its outbox.
    let mut add_dirs = vec![store.library_dir(&p.slug), store.project_dir(&p.slug).join(loom_core::attach::DIR)];
    if memory_enabled {
        add_dirs.push(store.memory_dir(&p.slug));
    }
    add_dirs.extend(p.repos.iter().map(|r| std::path::PathBuf::from(&r.path)));
    let prompt_buckets = coordinator_breakdown(store, cfg, p, threads);
    let mut out = json!({
        "home": store.home,
        "project": {"slug": p.slug, "name": p.name, "status": p.status, "goal": p.goal, "prompt_snapshots": p.prompt_snapshots},
        "settings": settings,
        "parallel_cap": parallel_cap,
        "scope": {"always_allow_tools": p.always_allow_tools, "outside_grants": p.outside_grants, "add_dirs": add_dirs},
        "repos": p.repos,
        // Names only: values can be secrets.
        "env_keys": p.env.keys().collect::<Vec<_>>(),
        "instructions_chars": store.instructions(&p.slug).chars().count(),
        "skills": skills.iter().map(|(name, description)| json!({"name": name, "description": description})).collect::<Vec<_>>(),
        "app": {
            "max_budget_usd": cfg.max_budget_usd,
            "idle_grace_secs": cfg.idle_grace_secs,
            "coordinator_timeout_secs": cfg.coordinator_timeout_secs,
            "limit_grace_secs": cfg.limit_grace_secs,
            "away_after_secs": cfg.away_after_secs,
            "report_batch_secs": cfg.report_batch_secs,
            "stall_after_secs": cfg.stall_after_secs,
            "keep_awake": cfg.keep_awake,
            "worktree_root": store.worktree_root(cfg),
        },
        "prompt_buckets": prompt_buckets,
    });
    if let Some(obj) = out.as_object_mut() {
        if opts.prompts || opts.thread.is_some() {
            let entries: Vec<Value> = match opts.thread.as_deref() {
                Some(tid) => threads.iter().filter(|t| t.id == tid).map(|t| thread_prompt_entry(store, &p.slug, t)).collect(),
                None => threads.iter().map(|t| thread_prompt_entry(store, &p.slug, t)).collect(),
            };
            obj.insert("thread_prompts".into(), Value::Array(entries));
        }
        if opts.snapshot {
            let snap_path = match opts.thread.as_deref() {
                Some(tid) => store.thread_dir(&p.slug, tid).join("snapshots/latest.json"),
                None => store.project_dir(&p.slug).join("coordinator/snapshots/latest.json"),
            };
            let snap = store.read_json::<PromptSnapshot>(&snap_path).ok();
            obj.insert("snapshot".into(), snap.and_then(|s| serde_json::to_value(s).ok()).unwrap_or(Value::Null));
        }
    }
    out
}

/// A JSON value in one short line: strings bare, an agent choice as `provider model effort`.
fn short(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "none".into(),
        Value::Object(o) if o.contains_key("model") => ["provider", "model", "effort"].iter().filter_map(|k| o.get(*k).and_then(Value::as_str)).collect::<Vec<_>>().join(" "),
        Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => v.to_string(),
    }
}

fn write_bucket_table(out: &mut String, heading: &str, bd: &Value) {
    out.push_str(heading);
    out.push('\n');
    out.push_str(&format!("  {:<22} {:>10} {:>11}  {}\n", "bucket", "bytes", "est_tokens", "truncated"));
    for b in bd["buckets"].as_array().into_iter().flatten() {
        let name = b["name"].as_str().unwrap_or("");
        let bytes = b["bytes"].as_u64().unwrap_or(0);
        let tokens = b["est_tokens"].as_u64().unwrap_or(0);
        let trunc = if b["truncated"].as_bool().unwrap_or(false) { "yes" } else { "no" };
        out.push_str(&format!("  {name:<22} {bytes:>10} {tokens:>11}  {trunc}\n"));
    }
    let total_bytes = bd["total_bytes"].as_u64().unwrap_or(0);
    let total_tokens = bd["est_tokens"].as_u64().unwrap_or(0);
    out.push_str(&format!("  {:<22} {:>10} {:>11}\n", "total", total_bytes, total_tokens));
}

fn write_prompt_and_snapshot(s: &mut String, r: &Value, opts: &InspectOpts) {
    write_bucket_table(s, "prompt buckets (coordinator dry-run)", &r["prompt_buckets"]);
    if opts.prompts || opts.thread.is_some() {
        for tp in r["thread_prompts"].as_array().into_iter().flatten() {
            let tid = tp["tid"].as_str().unwrap_or("");
            let title = tp["title"].as_str().unwrap_or("");
            if tp["brief_present"].as_bool().unwrap_or(false) {
                write_bucket_table(s, &format!("thread prompt buckets ({tid} · {title})"), &tp["breakdown"]);
            } else {
                s.push_str(&format!("thread prompt buckets ({tid} · {title})\n  (no brief.md on disk)\n"));
            }
        }
    }
    if !opts.snapshot {
        return;
    }
    let snap = &r["snapshot"];
    if snap.is_null() {
        s.push_str("snapshot\n  none saved (enable Project Settings > Workflow > Prompt snapshots or LOOM_PROMPT_SNAPSHOTS=1)\n");
        return;
    }
    let role = snap["role"].as_str().unwrap_or("");
    let model = snap["model"].as_str().unwrap_or("");
    let effort = snap["effort"].as_str().unwrap_or("");
    let turn = snap["turn"].as_u64().map_or_else(|| "-".into(), |n| n.to_string());
    s.push_str(&format!("snapshot ({role} · turn {turn} · {model} · {effort})\n"));
    if let Some(h) = snap["brief_hash"].as_str() {
        s.push_str(&format!("  brief_hash  {h}\n"));
    }
    write_bucket_table(s, "  breakdown", &snap["breakdown"]);
    if let Some(body) = snap["message_body"].as_str().or_else(|| snap["prompt"].as_str()) {
        s.push_str("  body\n");
        for bl in body.lines() {
            s.push_str("    ");
            s.push_str(bl);
            s.push('\n');
        }
    }
}

fn text(r: &Value, opts: &InspectOpts) -> String {
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    let p = &r["project"];
    line(format!("{} [{}]  {}", short(&p["name"]), short(&p["slug"]), short(&p["status"])));
    line(format!("  home  {}", short(&r["home"])));
    if p["goal"].as_str().is_some_and(|g| !g.is_empty()) {
        line(format!("  goal  {}", short(&p["goal"])));
    }
    line("settings (project = set on this project, default = the Loom default)".into());
    let mut settings: Vec<(&String, &Value)> = r["settings"].as_object().into_iter().flatten().collect();
    settings.sort_by_key(|(name, _)| *name);
    for (name, v) in settings {
        let mut l = format!("  {name:<24} {:<40} {}", short(&v["value"]), short(&v["source"]));
        if v["source"] == "project" && v["value"] != v["default"] {
            l.push_str(&format!(" (default {})", short(&v["default"])));
        }
        line(l.trim_end().to_owned());
    }
    line(format!("  {:<24} {}", "parallel cap", r["parallel_cap"]));
    let list = |v: &Value| v.as_array().map(|a| a.iter().map(short).collect::<Vec<_>>().join(", ")).filter(|t| !t.is_empty()).unwrap_or_else(|| "none".into());
    let sc = &r["scope"];
    line("scope".into());
    line(format!("  always allowed inside   {}", list(&sc["always_allow_tools"])));
    let grants: Vec<String> = sc["outside_grants"].as_array().into_iter().flatten().map(|g| format!("{} ({} {} {})", short(&g["label"]), short(&g["tool"]), short(&g["access"]), short(&g["scope"]))).collect();
    line(format!("  outside grants          {}", if grants.is_empty() { "none".into() } else { grants.join("; ") }));
    line("  extra folders           (each thread also gets its outbox, excluding its own repository)".into());
    for d in sc["add_dirs"].as_array().into_iter().flatten() {
        line(format!("    {}", short(d)));
    }
    line(format!("repos ({})", r["repos"].as_array().map_or(0, Vec::len)));
    for repo in r["repos"].as_array().into_iter().flatten() {
        let base = repo["base"].as_str().filter(|b| !b.is_empty()).unwrap_or("current branch");
        line(format!("  {}  {}  base {}{}", short(&repo["name"]), short(&repo["path"]), base, if repo["use_worktree"] == false { " · no worktree" } else { "" }));
    }
    line(format!("env keys  {}", list(&r["env_keys"])));
    line(format!("instructions  {} characters", r["instructions_chars"]));
    line(format!("skills ({})", r["skills"].as_array().map_or(0, Vec::len)));
    for sk in r["skills"].as_array().into_iter().flatten() {
        line(format!("  /{}  {}", short(&sk["name"]), short(&sk["description"])).trim_end().to_owned());
    }
    line("app (config.json)".into());
    let mut app: Vec<(&String, &Value)> = r["app"].as_object().into_iter().flatten().collect();
    app.sort_by_key(|(name, _)| *name);
    for (name, v) in app {
        line(format!("  {name:<24} {}", short(v)));
    }
    write_prompt_and_snapshot(&mut s, r, opts);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance() {
        assert_eq!(levenshtein("", ""), 0);
        assert_eq!(levenshtein("abc", ""), 3);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("lom", "loom"), 1);
        assert_eq!(levenshtein("ab", "ba"), 2);
        assert_eq!(levenshtein("café", "cafe"), 1);
    }

    #[test]
    fn suggests_only_close_slugs() {
        let slugs = ["loom", "web-app", "notes"];
        assert_eq!(suggest("lom", &slugs), Some("loom"));
        assert_eq!(suggest("WEB-APP", &slugs), Some("web-app"));
        assert_eq!(suggest("webapp", &slugs), Some("web-app"));
        assert_eq!(suggest("zzzzzz", &slugs), None);
        assert_eq!(suggest("x", &[]), None);
        assert!(unknown_project("inspect", "lom", &slugs).ends_with("Did you mean `loom`?"));
        assert!(unknown_project("inspect", "zzz", &slugs).ends_with("Projects: loom, web-app, notes."));
        assert!(unknown_project("inspect", "zzz", &[]).ends_with("There are no projects."));
    }

    #[test]
    fn short_values() {
        assert_eq!(short(&json!({"provider": "pi", "model": "haiku", "effort": "low"})), "pi haiku low");
        assert_eq!((short(&json!("x")), short(&Value::Null), short(&json!(true))), ("x".into(), "none".into(), "true".into()));
    }
}
