//! `loomctl`: drive Loom without a window.
//!
//! One module per subcommand under `cmd/`; add a command by adding a module and a line to
//! [`COMMANDS`]. `doctor` is engine-level; `status` and `inspect` read the store;
//! `pre-tool` reads or sets one project's policy script; `smoke` drives the real hub against the
//! real CLI.

mod args;
mod cmd;

type Run = fn(&mut args::Args) -> anyhow::Result<i32>;

/// name, one-line help, entry point.
const COMMANDS: &[(&str, &str, Run)] = &[
    ("doctor", "probe the pi CLI                        [--json]", cmd::doctor::run),
    ("status", "projects and threads on disk            [--home dir] [--json]", cmd::status::run),
    ("inspect", "one project's effective settings       <project> [--prompts] [--thread <tid>] [--snapshot] [--home dir] [--json]", cmd::inspect::run),
    ("pre-tool", "show, set or clear a project's policy script <project> [get | set <path> | clear] [--home dir] [--json]", cmd::pre_tool::run),
    ("smoke", "real-CLI product checks R2 to R32 via the hub [--home dir] [--repo dir] <r2..r32, r8a, r8b>", cmd::smoke::run),
    ("swap", "detached atomic Loom.app bundle swapper  --wait-pid <pid> --staged <path> [--app path] [--home dir] [--json]", cmd::swap::run),
    ("update", "update Loom.app from GitHub Releases     [version] [--check] [--force] [--no-relaunch] [--stage-to path] [--app path] [--home dir] [--json]", cmd::update::run),
];

fn usage() -> String {
    let mut s = String::from("usage: loomctl <command> [options]\n\ncommands:\n");
    let is_internal = |n: &str| matches!(n, "smoke" | "swap");
    for (n, h, _) in COMMANDS.iter().filter(|(n, _, _)| !is_internal(n)) { s.push_str(&format!("  {n:<10} {h}\n")); }
    s.push_str("\ninternal / dev commands:\n");
    for (n, h, _) in COMMANDS.iter().filter(|(n, _, _)| is_internal(n)) { s.push_str(&format!("  {n:<10} {h}\n")); }
    s + "\nPass --json to print machine-readable JSON output, or --version for the version.\n"
}

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => return print!("{}", usage()),
        Some("--version" | "-V" | "version") => return println!("loomctl {}", env!("CARGO_PKG_VERSION")),
        _ => {}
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
