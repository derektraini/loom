//! Loom: local projects for coding agents. `loom` opens the window; debug builds also take
//! Rune's headless flags (`--snap out.png --scene conversation --theme dark --tree out.json --settle`).

fn main() -> std::process::ExitCode {
    loom_app::run()
}
