//! `loomctl`: drive Loom without a window.
//!
//! One module per subcommand under `cmd/`; add a command by adding a module and a line to
//! [`COMMANDS`]. `doctor`, `oneshot` and `session` are engine-level; `status` reads the store;
//! `smoke` drives the real hub against the real CLI; `background` is the launchd agent's runner.

mod args;
mod cmd;

type Run = fn(&mut args::Args) -> anyhow::Result<i32>;

/// name, one-line help, entry point.
const COMMANDS: &[(&str, &str, Run)] = &[
    ("doctor", "probe installed CLIs                    [--provider claude|pi|codex] [--json]", cmd::doctor::run),
    ("oneshot", "run one stateless turn                  [--model m] [--effort e] [--schema file] [--system file] [--tools a,b] [--cwd dir] [--max-budget-usd x] [--timeout secs] \"<prompt>\"", cmd::oneshot::run),
    ("status", "projects and threads on disk            [--home dir] [--json]", cmd::status::run),
    ("smoke", "real-CLI product checks R2-R9 via the hub [--home dir] [--repo dir] <r2|r3|r4|r5|r6|r7|r8a|r8b|r9>", cmd::smoke::run),
    ("session", "drive a long-lived session from stdin   [--session-id id] [--resume] [--model m] [--effort e] [--permission-mode x] [--cwd dir] [--brief file] [--add-dir d] [--max-budget-usd x] [--auto-allow]", cmd::session::run),
    ("background", "schedules while Loom is closed           on|off|status|tick [--home dir] [--max-minutes n] [--handoff-grace secs]", cmd::background::run),
];

fn usage() -> String {
    let mut s = String::from("usage: loomctl <command> [options]\n\ncommands:\n");
    for (name, help, _) in COMMANDS {
        s.push_str(&format!("  {name:<10} {help}\n"));
    }
    s.push_str("\nproviders: session accepts claude|pi|codex; oneshot accepts claude|pi. Both default to claude. Events are printed as JSON lines.\n");
    s
}

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || matches!(argv[0].as_str(), "help" | "--help" | "-h") {
        print!("{}", usage());
        return;
    }
    let name = argv.remove(0);
    let Some((_, _, run)) = COMMANDS.iter().find(|(n, _, _)| *n == name) else {
        eprintln!("loomctl: unknown command `{name}`\n\n{}", usage());
        std::process::exit(2);
    };
    let mut args = args::Args::new(argv);
    match run(&mut args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("loomctl {name}: {e:#}");
            std::process::exit(2);
        }
    }
}
