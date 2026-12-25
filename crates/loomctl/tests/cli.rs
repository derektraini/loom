//! `loomctl` end to end against `fakeagent` (selected through `LOOM_PI_BIN`).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

struct Fx {
    dir: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

#[cfg(test)]
impl Fx {
    fn new(name: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("loomctl-it-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).expect("create test work dir");
        Fx { dir }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loomctl"));
        c.args(args)
            .current_dir(self.dir.join("work"))
            .env("LOOM_PI_BIN", loom_fakeagent::bin_path())
            .env("LOOM_NO_LOGIN_SHELL", "1")
            .env("FAKEAGENT_LOG", self.dir.join("log"))
            .env("FAKEAGENT_SCENARIO", format!("{}/../../fixtures/scenarios/basic.json", env!("CARGO_MANIFEST_DIR")))
            .env_remove("LOOM_ROLE");
        c
    }

    fn run(&self, args: &[&str], stdin: &str) -> Out {
        let mut child = self.cmd(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("spawn loomctl");
        child.stdin.take().expect("piped loomctl stdin").write_all(stdin.as_bytes()).expect("write loomctl stdin");
        let out = child.wait_with_output().expect("wait for loomctl output");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn doctor_reports_pi_and_exits_by_it() {
    let fx = Fx::new("doctor");
    let out = fx.run(&["doctor", "--json"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let doctor: Value = serde_json::from_str(&out.stdout).unwrap();
    let probes = doctor["providers"].as_array().unwrap();
    assert_eq!(probes.len(), 1, "pi is the only provider: {probes:?}");
    assert_eq!(probes[0]["provider"], "pi");
    assert_eq!(probes[0]["source"], "env");
    assert_eq!(probes[0]["version"], "1.7.0");
    assert_eq!(probes[0]["signed_in"], true);
    assert_eq!(probes[0]["problems"], serde_json::json!([]));
    assert!(probes[0]["models"].as_array().is_some_and(|m| m.iter().any(|x| x == "anthropic/claude-haiku-5-5")), "{}", probes[0]);
    // Nothing about the account may be printed (scrub the binary path first so a checkout or
    // worktree folder whose name contains "email" does not trip the assertion).
    let mut scrubbed = doctor.clone();
    if let Some(arr) = scrubbed["providers"].as_array_mut() {
        for p in arr {
            p["path"] = Value::Null;
        }
    }
    let scrubbed_str = scrubbed.to_string();
    assert!(!scrubbed_str.contains("email") && !scrubbed_str.contains("orgName"), "{scrubbed_str}");

    let text = fx.run(&["doctor"], "");
    assert_eq!(text.code, 0);
    assert!(text.stdout.contains("pi") && text.stdout.contains("(via env)") && text.stdout.contains("status    ok"), "{}", text.stdout);

    let mut broken = fx.cmd(&["doctor"]);
    broken.env("LOOM_PI_BIN", fx.dir.join("no-pi-here"));
    let out = broken.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("problem   not an executable file"), "{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn status_json_counts_each_projects_grants() {
    let fx = Fx::new("status-grants");
    let home = fx.dir.join("loom-home");
    let store = loom_core::store::Store::new(&home);
    let grant = loom_core::scope::OutsideGrant::new("Write", "write", "/Users/you/notes", "Write to ~/notes · Write".into());
    for (slug, tools, grants) in [("granted", vec!["Bash".to_owned(), "WebFetch".to_owned()], vec![grant]), ("plain", vec![], vec![])] {
        let mut p: loom_core::model::Project = serde_json::from_value(serde_json::json!({
            "id": slug, "slug": slug, "name": slug, "created": 0,
            "coordinator": {"provider": "pi", "model": "opus", "effort": "low"},
            "threads": {"provider": "pi", "model": "opus", "effort": "medium"}
        }))
        .unwrap();
        p.always_allow_tools = tools;
        p.outside_grants = grants;
        store.save_project(&p).unwrap();
    }
    let out = fx.run(&["status", "--home", home.to_str().unwrap(), "--json"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    let counts = |slug: &str| v.as_array().unwrap().iter().find(|e| e["project"]["slug"] == slug).map(|e| (e["grants"]["always_allow_tools_count"].as_u64(), e["grants"]["outside_grants_count"].as_u64())).unwrap();
    assert_eq!(counts("granted"), (Some(2), Some(1)));
    assert_eq!(counts("plain"), (Some(0), Some(0)));
    let text = fx.run(&["status", "--home", home.to_str().unwrap()], "");
    assert!(text.stdout.contains("grants: 2 tool(s) always allowed inside, 1 outside grant(s)"), "{}", text.stdout);
}

#[cfg(test)]
/// Every file under `dir` with its size and modified time, to prove a command wrote nothing.
fn tree(dir: &std::path::Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("read test dir").flatten() {
            let m = e.metadata().expect("read entry metadata");
            if m.is_dir() {
                stack.push(e.path());
            }
            out.push((e.path(), m.len(), m.modified().expect("read entry mtime")));
        }
    }
    out.sort();
    out
}

#[cfg(test)]
fn seed_inspect_fixture(fx: &Fx) -> (std::path::PathBuf, std::path::PathBuf, loom_core::model::Config) {
    let home = fx.dir.join("loom-home");
    let store = loom_core::store::Store::new(&home);
    let cfg = loom_core::model::Config { default_permission_mode: loom_core::model::PermissionMode::Manual, default_memory_enabled: false, max_budget_usd: Some(0.5), ..loom_core::model::Config::default() };
    store.save_config(&cfg).expect("save config");
    let mut p: loom_core::model::Project = serde_json::from_value(serde_json::json!({
        "id": "loom", "slug": "loom", "name": "Loom", "created": 0, "goal": "Ship the inspect command.",
        "threads": {"provider": "pi", "model": "opus", "effort": "high"},
        "max_parallel_threads": 20,
        "repos": [{"name": "app", "path": "/src/app"}, {"name": "lib", "path": "/src/lib", "base": "main"}],
        "env": {"API_TOKEN": "secret-value"}
    }))
    .expect("project fixture json");
    p.always_allow_tools = vec!["bash".into()];
    p.outside_grants = vec![loom_core::scope::OutsideGrant::new("write", "write", "/Users/you/notes", "Write to ~/notes".into())];
    store.save_project(&p).expect("save project");
    store.save_instructions("loom", "Be brief.").expect("save instructions");
    let user = fx.dir.join("user");
    std::fs::create_dir_all(user.join(".agents/skills/rex")).expect("create skill dir");
    std::fs::write(user.join(".agents/skills/rex/SKILL.md"), "---\nname: rex\ndescription: Review a change.\n---\nbody\n").expect("write skill");
    (home, user, cfg)
}

#[test]
fn inspect_prints_effective_settings_and_where_each_comes_from() {
    let fx = Fx::new("inspect");
    let (home, user, cfg) = seed_inspect_fixture(&fx);
    let inspect = |args: &[&str]| {
        let mut all = vec!["inspect"];
        all.extend_from_slice(args);
        let out = fx.cmd(&all).env("HOME", &user).env_remove("PI_CODING_AGENT_DIR").env("LOOM_HOME", &home).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let before = tree(&home);

    let (code, stdout, stderr) = inspect(&["loom", "--json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    let s = &v["settings"];
    assert_eq!((s["threads"]["source"].as_str(), s["threads"]["value"]["model"].as_str()), (Some("project"), Some("opus")));
    assert_eq!(s["threads"]["default"], serde_json::json!(cfg.default_threads));
    assert_eq!((s["coordinator"]["source"].as_str(), &s["coordinator"]["value"]), (Some("default"), &serde_json::json!(cfg.default_coordinator)));
    assert_eq!((s["permission_mode"]["source"].as_str(), s["permission_mode"]["value"].as_str()), (Some("default"), Some("manual")));
    assert_eq!((s["memory_enabled"]["source"].as_str(), s["memory_enabled"]["value"].as_bool()), (Some("default"), Some(false)));
    assert_eq!((s["max_parallel_threads"]["value"].as_u64(), v["parallel_cap"].as_u64()), (Some(20), Some(8)), "the setting as asked, and the enforced cap");
    assert_eq!(s["auto_continue_on_limit"]["source"], "default");
    assert_eq!(v["project"]["goal"].as_str(), Some("Ship the inspect command."));
    assert_eq!(v["scope"]["always_allow_tools"], serde_json::json!(["bash"]));
    assert_eq!(v["scope"]["outside_grants"][0]["scope"], "/Users/you/notes");
    let dirs: Vec<&str> = v["scope"]["add_dirs"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(dirs.iter().any(|d| d.ends_with("projects/loom/library")) && dirs.contains(&"/src/app") && dirs.contains(&"/src/lib"), "{dirs:?}");
    assert!(!dirs.iter().any(|d| d.ends_with("/memory")), "memory is off, so its folder is not given: {dirs:?}");
    assert_eq!(v["env_keys"], serde_json::json!(["API_TOKEN"]));
    assert!(!stdout.contains("secret-value"), "env values are never printed");
    assert_eq!(v["instructions_chars"], 9);
    assert_eq!(v["skills"], serde_json::json!([{"name": "rex", "description": "Review a change."}]));
    assert_eq!(v["app"]["max_budget_usd"], 0.5);

    let (code, text, _) = inspect(&["loom"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("Loom [loom]  active") && text.contains("goal  Ship the inspect command."), "{text}");
    assert!(text.lines().any(|l| l.starts_with("  threads ") && l.contains("pi opus high") && l.contains("project (default ")), "{text}");
    assert!(text.lines().any(|l| l.starts_with("  permission_mode ") && l.contains("manual") && l.ends_with("default")), "{text}");
    assert!(text.contains("/rex  Review a change."), "{text}");
    assert!(text.contains("outside grants          Write to ~/notes (write write /Users/you/notes)"), "{text}");

    // A typo gets the nearest slug; nothing close gets the list.
    let (code, stdout, stderr) = inspect(&["lom"]);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty() && stderr.contains("no project `lom`. Did you mean `loom`?"), "{stderr}");
    let (code, _, stderr) = inspect(&["zzzzzz"]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("Projects: loom."), "{stderr}");
    assert_eq!(inspect(&[]).0, Some(2));
    assert_eq!(tree(&home), before);
    assert!(!home.join("hub.lock").exists());
}

#[test]
fn pre_tool_gets_sets_checks_and_clears_a_projects_policy_script() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new("pre-tool");
    let home = fx.dir.join("loom-home");
    let store = loom_core::store::Store::new(&home);
    let p: loom_core::model::Project = serde_json::from_value(serde_json::json!({"id": "loom", "slug": "loom", "name": "Loom", "created": 0})).unwrap();
    store.save_project(&p).unwrap();
    let script = fx.dir.join("policy.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let plain = fx.dir.join("plain.sh");
    std::fs::write(&plain, "exit 0\n").unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
    let h = home.to_str().unwrap();
    let saved = || store.load_project("loom").unwrap().pre_tool;

    // Off at first; get is the default verb.
    let out = fx.run(&["pre-tool", "loom", "--home", h], "");
    assert_eq!((out.code, out.stdout.trim()), (0, "loom: no policy script"), "{}", out.stderr);
    let out = fx.run(&["pre-tool", "loom", "get", "--home", h, "--json"], "");
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!({"project": "loom", "pre_tool": null}));
    assert!(!home.join("hub.lock").exists(), "get takes no lock");

    // Set: an executable file is stored.
    let path = script.to_str().unwrap();
    let out = fx.run(&["pre-tool", "loom", "set", path, "--home", h, "--json"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(serde_json::from_str::<Value>(&out.stdout).unwrap()["pre_tool"], path);
    assert_eq!(saved().as_deref(), Some(path));
    let out = fx.run(&["pre-tool", "loom", "--home", h], "");
    assert_eq!(out.stdout.trim(), format!("loom: policy script {path}"));

    // Refused as the hub refuses it, and nothing changes.
    for (bad, why) in [("policy.sh", "must be absolute"), (fx.dir.join("gone.sh").to_str().unwrap(), "does not exist"), (plain.to_str().unwrap(), "not executable"), (fx.dir.to_str().unwrap(), "not a file")] {
        let out = fx.run(&["pre-tool", "loom", "set", bad, "--home", h], "");
        assert_eq!(out.code, 1, "{bad}");
        assert!(out.stderr.contains(why), "{bad}: {}", out.stderr);
        assert_eq!(saved().as_deref(), Some(path), "{bad} left it as it was");
    }

    // Clear turns it off; so does set with an empty path.
    let out = fx.run(&["pre-tool", "loom", "clear", "--home", h], "");
    assert_eq!((out.code, out.stdout.trim()), (0, "loom: no policy script"), "{}", out.stderr);
    assert_eq!(saved(), None);
    assert!(!std::fs::read_to_string(store.project_dir("loom").join("project.json")).unwrap().contains("pre_tool"));
    fx.run(&["pre-tool", "loom", "set", path, "--home", h], "");
    assert_eq!(fx.run(&["pre-tool", "loom", "set", "", "--home", h], "").code, 0);
    assert_eq!(saved(), None);

    // An unknown project gets the nearest slug; a bad verb is a usage error.
    let out = fx.run(&["pre-tool", "lom", "--home", h], "");
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("loomctl pre-tool: no project `lom`. Did you mean `loom`?"), "{}", out.stderr);
    assert_eq!(fx.run(&["pre-tool", "loom", "frob", "--home", h], "").code, 2);
    assert_eq!(fx.run(&["pre-tool", "--home", h], "").code, 2);
}

#[test]
fn usage_and_unknown_commands() {
    let fx = Fx::new("usage");
    let out = fx.run(&["help"], "");
    assert_eq!(out.code, 0);
    for name in ["doctor", "status", "inspect", "pre-tool"] {
        assert!(out.stdout.contains(name));
    }
    let out = fx.run(&["frobnicate"], "");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("unknown command `frobnicate`"));
}

#[cfg(test)]
fn write_test_bundle(app_path: &std::path::Path, bundle_id: &str, version: &str) {
    let contents = app_path.join("Contents");
    std::fs::create_dir_all(&contents).expect("create test bundle Contents dir");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{bundle_id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
</dict>
</plist>
"#
    );
    std::fs::write(contents.join("Info.plist"), plist).expect("write test bundle Info.plist");
}

#[cfg(test)]
fn write_shim(dir: &std::path::Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write test shim script");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod test shim script");
}

#[cfg(test)]
fn sha256_bytes(payload: &[u8]) -> String {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            c.stdin.take().expect("shasum stdin").write_all(payload)?;
            c.wait_with_output()
        })
        .expect("run shasum");
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().expect("sha256 hex").to_owned()
}

#[cfg(test)]
fn write_release_json(path: &std::path::Path, version: &str, dmg_id: u64, sha_id: Option<u64>, dmg_size: usize) {
    let mut assets = vec![serde_json::json!({
        "id": dmg_id,
        "name": format!("Loom-{version}.dmg"),
        "size": dmg_size,
        "url": format!("https://api.github.com/repos/derektraini/loom/releases/assets/{dmg_id}")
    })];
    if let Some(id) = sha_id {
        assets.push(serde_json::json!({
            "id": id,
            "name": format!("Loom-{version}.dmg.sha256"),
            "size": 82,
            "url": format!("https://api.github.com/repos/derektraini/loom/releases/assets/{id}")
        }));
    }
    let release_json = serde_json::json!({
        "tag_name": format!("v{version}"),
        "html_url": format!("https://github.com/derektraini/loom/releases/tag/v{version}"),
        "assets": assets
    });
    std::fs::write(path, serde_json::to_string(&release_json).expect("serialize release")).expect("write release.json");
}

fn write_hdiutil_shim(shims: &std::path::Path, dmg_contents: &std::path::Path) {
    write_shim(
        shims,
        "hdiutil",
        &format!(
            "if [ \"$1\" = 'attach' ]; then\n\
               mnt=''\n\
               while [ $# -gt 0 ]; do\n\
                 if [ \"$1\" = '-mountpoint' ]; then mnt=\"$2\"; shift 2; else shift; fi\n\
               done\n\
               /usr/bin/ditto '{}' \"$mnt/Loom.app\"\n\
             fi\n\
             exit 0",
            dmg_contents.display()
        ),
    );
}

fn write_gh_release_shim(shims: &std::path::Path, rel_file: &std::path::Path, sha_id: u64, expected_sha: &str, dmg_name: &str) {
    write_shim(
        shims,
        "gh",
        &format!(
            "case \"$*\" in\n\
               *'auth token'*) echo fake-token ;;\n\
               *'/releases/assets/{sha_id}'*) echo '{expected_sha}  {dmg_name}' ;;\n\
               *) cat '{}' ;;\n\
             esac",
            rel_file.display()
        ),
    );
}

#[test]
fn update_check_and_up_to_date_skip_download() {
    let fx = Fx::new("update-check");
    let shims = fx.dir.join("shims");
    std::fs::create_dir_all(&shims).unwrap();
    let rel_file = fx.dir.join("release.json");
    write_release_json(&rel_file, "0.9.0", 4001, Some(4002), 1024);
    write_shim(&shims, "gh", &format!("cat '{}'", rel_file.display()));
    write_shim(&shims, "curl", "echo 'curl should not be called' >&2; exit 99");

    let path_env = format!("{}:/usr/bin:/bin", shims.display());
    let app = fx.dir.join("Loom.app");
    write_test_bundle(&app, "dev.loom.app", "0.8.0");

    let out = fx.cmd(&["update", "--check", "--json", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "update_available");
    assert_eq!(v["installed_version"], "0.8.0");
    assert_eq!(v["latest_version"], "0.9.0");
    assert_eq!(v["update_available"], true);

    // When already at 0.9.0, `loomctl update` exits 0 without calling curl.
    write_test_bundle(&app, "dev.loom.app", "0.9.0");
    let up = fx.cmd(&["update", "--json", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(up.status.code(), Some(0), "{}", String::from_utf8_lossy(&up.stderr));
    let v: Value = serde_json::from_slice(&up.stdout).unwrap();
    assert_eq!(v["status"], "up_to_date");

    // Explicit older version without --force refuses to downgrade.
    write_release_json(&rel_file, "0.8.0", 3001, None, 1024);
    let down = fx.cmd(&["update", "0.8.0", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(down.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&down.stderr).contains("Pass --force to downgrade"), "{}", String::from_utf8_lossy(&down.stderr));
}

#[test]
fn update_rejects_bad_checksum_and_foreign_bundle_without_modifying_app() {
    let fx = Fx::new("update-fail");
    let shims = fx.dir.join("shims");
    std::fs::create_dir_all(&shims).unwrap();

    let expected_sha = "1111111111111111111111111111111111111111111111111111111111111111";
    let rel_file = fx.dir.join("release.json");
    write_release_json(&rel_file, "0.9.0", 4001, Some(4002), 19);
    write_gh_release_shim(&shims, &rel_file, 4002, expected_sha, "Loom-0.9.0.dmg");
    write_shim(&shims, "curl", "cat >/dev/null; printf 'corrupted-dmg-bytes'");

    let path_env = format!("{}:/usr/bin:/bin", shims.display());
    let app = fx.dir.join("Loom.app");
    write_test_bundle(&app, "dev.loom.app", "0.8.0");

    let out = fx.cmd(&["update", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("SHA-256 verification failed"), "{stderr}");
    assert!(stderr.contains("was not modified"), "{stderr}");
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("<string>0.8.0</string>"), "{plist}");

    // A foreign bundle must be refused before any network call.
    let conflict = fx.dir.join("Conflict.app");
    write_test_bundle(&conflict, "com.example.other.Loom", "1.0.0");
    let bad = fx.cmd(&["update", "--app", conflict.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unexpected CFBundleIdentifier"), "{}", String::from_utf8_lossy(&bad.stderr));
}

#[test]
fn update_swaps_app_bundle_end_to_end() {
    let fx = Fx::new("update-swap");
    let shims = fx.dir.join("shims");
    std::fs::create_dir_all(&shims).unwrap();

    let payload = b"fake-dmg-payload";
    let expected_sha = sha256_bytes(payload);
    let rel_file = fx.dir.join("release.json");
    write_release_json(&rel_file, "0.9.0", 5001, Some(5002), payload.len());

    let dmg_contents = fx.dir.join("dmg-src/Loom.app");
    write_test_bundle(&dmg_contents, "dev.loom.app", "0.9.0");
    write_gh_release_shim(&shims, &rel_file, 5002, &expected_sha, "Loom-0.9.0.dmg");
    write_shim(&shims, "curl", "cat >/dev/null; printf 'fake-dmg-payload'");
    write_hdiutil_shim(&shims, &dmg_contents);

    let apps_dir = fx.dir.join("Applications");
    std::fs::create_dir_all(&apps_dir).unwrap();
    let app = apps_dir.join("Loom.app");
    write_test_bundle(&app, "dev.loom.app", "0.8.0");

    let path_env = format!("{}:/usr/bin:/bin", shims.display());
    let out = fx.cmd(&["update", "--json", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "updated");
    assert_eq!(v["previous_version"], "0.8.0");
    assert_eq!(v["installed_version"], "0.9.0");
    assert_eq!(v["sha256"], expected_sha);
    assert_eq!(v["was_running"], false);
    assert_eq!(v["relaunched"], false);

    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("<string>0.9.0</string>"), "{plist}");
    let entries: Vec<String> = std::fs::read_dir(&apps_dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(entries, vec!["Loom.app"]);
}

#[cfg(test)]
fn write_test_bundle_with_channel(
    app_path: &std::path::Path,
    bundle_id: &str,
    version: &str,
    channel: &str,
    sha: &str,
) {
    let contents = app_path.join("Contents");
    std::fs::create_dir_all(&contents).expect("create tot test bundle Contents dir");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{bundle_id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>LOOM_BUILD_CHANNEL</key><string>{channel}</string>
  <key>LOOM_BUILD_SHA</key><string>{sha}</string>
  <key>LOOM_BUILD_BRANCH</key><string>main</string>
  <key>LOOM_BUILD_DIRTY</key><false/>
</dict>
</plist>
"#
    );
    std::fs::write(contents.join("Info.plist"), plist).expect("write tot test bundle Info.plist");
}

#[test]
fn update_reverts_same_version_tot_to_release_and_stages_with_sha256() {
    let fx = Fx::new("update-tot-revert");
    let shims = fx.dir.join("shims");
    std::fs::create_dir_all(&shims).unwrap();

    let payload = b"fake-release-0.10.0-dmg-bytes";
    let expected_sha = sha256_bytes(payload);
    let rel_file = fx.dir.join("release.json");
    write_release_json(&rel_file, "0.10.0", 6001, Some(6002), payload.len());

    let dmg_contents = fx.dir.join("dmg-src/Loom.app");
    write_test_bundle_with_channel(&dmg_contents, "dev.loom.app", "0.10.0", "release", "release0");
    write_gh_release_shim(&shims, &rel_file, 6002, &expected_sha, "Loom-0.10.0.dmg");
    write_shim(&shims, "curl", "cat >/dev/null; printf 'fake-release-0.10.0-dmg-bytes'");
    write_hdiutil_shim(&shims, &dmg_contents);

    let apps_dir = fx.dir.join("Applications");
    std::fs::create_dir_all(&apps_dir).unwrap();
    let app = apps_dir.join("Loom.app");
    write_test_bundle_with_channel(&app, "dev.loom.app", "0.10.0", "tot", "3f8a9c1");
    let path_env = format!("{}:/usr/bin:/bin", shims.display());

    // 1. Phase 1 `--stage-to` bypasses version-equal skip, verifies SHA-256, and leaves installed Loom.app untouched.
    let staged = apps_dir.join(".Loom.app.staging.test");
    let stage_out = fx.cmd(&["update", "--json", "--stage-to", staged.to_str().unwrap(), "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(stage_out.status.code(), Some(0), "{}", String::from_utf8_lossy(&stage_out.stderr));
    let stderr = String::from_utf8_lossy(&stage_out.stderr);
    assert!(stderr.contains("LOOM_STAGE_PROGRESS phase=verified"), "{stderr}");
    let sv: Value = serde_json::from_slice(&stage_out.stdout).unwrap();
    assert_eq!(sv["status"], "staged");
    assert_eq!(sv["sha256"], expected_sha);
    assert_eq!(loom_core::build_identity::BuildIdentity::from_app_bundle(&staged).unwrap().channel, loom_core::build_identity::BuildChannel::Release);
    assert_eq!(loom_core::build_identity::BuildIdentity::from_app_bundle(&app).unwrap().channel, loom_core::build_identity::BuildChannel::Tot);
    // An earlier staged bundle is replaced. Any other folder is refused, and keeps its files.
    let again = fx.cmd(&["update", "--force", "--stage-to", staged.to_str().unwrap(), "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(again.status.code(), Some(0), "{}", String::from_utf8_lossy(&again.stderr));
    let _ = std::fs::remove_dir_all(&staged);
    let papers = fx.dir.join("papers");
    std::fs::create_dir_all(&papers).unwrap();
    std::fs::write(papers.join("thesis.txt"), "three years").unwrap();
    let refused = fx.cmd(&["update", "--force", "--stage-to", papers.to_str().unwrap(), "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_ne!(refused.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Refusing to overwrite"), "{}", String::from_utf8_lossy(&refused.stderr));
    assert_eq!(std::fs::read_to_string(papers.join("thesis.txt")).unwrap(), "three years");

    // 2. Direct `loomctl update` from ToT 0.10.0 -> Release 0.10.0 restores Channel::Release.
    let out = fx.cmd(&["update", "--json", "--app", app.to_str().unwrap()]).env("PATH", &path_env).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "updated");
    assert_eq!(loom_core::build_identity::BuildIdentity::from_app_bundle(&app).unwrap().channel, loom_core::build_identity::BuildChannel::Release);
}

#[test]
fn swap_cli_refuses_a_foreign_bundle_and_rolls_back_on_missing_hub_lock() {
    let fx = Fx::new("swap-cli");
    let (shims, apps, home) = (fx.dir.join("shims"), fx.dir.join("Applications"), fx.dir.join("home"));
    for d in [&shims, &apps, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let open_log = fx.dir.join("open.log");
    write_shim(&shims, "open", &format!("echo \"$*\" >> '{}'\nexit 0", open_log.display()));
    let path_env = format!("{}:/usr/bin:/bin", shims.display());

    // 1. Guard: refuses another app's bundle id without calling `open`.
    let (foreign, staged_ok) = (apps.join("Foreign.app"), apps.join(".Loom.app.staging.ok"));
    write_test_bundle_with_channel(&foreign, "com.example.other.Loom", "1.0.0", "release", "aaaaaaa");
    write_test_bundle_with_channel(&staged_ok, "dev.loom.app", "0.10.0", "tot", "3f8a9c1");
    let guard_out = fx
        .cmd(&["swap", "--wait-pid", "0", "--staged", staged_ok.to_str().unwrap(), "--app", foreign.to_str().unwrap(), "--home", home.to_str().unwrap()])
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert_eq!(guard_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&guard_out.stderr).contains("com.example.other.Loom"), "{}", String::from_utf8_lossy(&guard_out.stderr));
    assert!(!open_log.exists(), "open must never run when bundle-ID guard refuses");

    // 2. Crash auto-rollback: shim `open` exits 0 without acquiring hub.lock -> rolls back to previous Release bundle.
    let target = apps.join("Loom.app");
    write_test_bundle_with_channel(&target, "dev.loom.app", "0.10.0", "release", "1111111");
    let rb_out = fx
        .cmd(&[
            "swap", "--wait-pid", "0", "--staged", staged_ok.to_str().unwrap(), "--app", target.to_str().unwrap(),
            "--home", home.to_str().unwrap(), "--health-timeout-secs", "1", "--settle-ms", "50", "--json",
        ])
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert_eq!(rb_out.status.code(), Some(1), "{}", String::from_utf8_lossy(&rb_out.stderr));
    let v: Value = serde_json::from_slice(&rb_out.stdout).unwrap();
    assert_eq!(v["outcome"], "rolled_back");
    let restored = loom_core::build_identity::BuildIdentity::from_app_bundle(&target).unwrap();
    assert_eq!(restored.channel, loom_core::build_identity::BuildChannel::Release);
    assert_eq!(restored.sha.as_deref(), Some("1111111"));
    let opens = std::fs::read_to_string(&open_log).unwrap();
    assert_eq!(opens.lines().count(), 2, "expected initial launch + rollback relaunch: {opens}");
    let receipt = loom_core::build_identity::take_swap_result(&home).expect("receipt");
    assert_eq!(receipt.outcome, loom_core::build_identity::SwapOutcome::RolledBack);
}

#[test]
fn inspect_prompts_thread_and_snapshot_are_read_only_and_report_buckets() {
    let fx = Fx::new("inspect-prompts");
    let home = fx.dir.join("loom-home");
    let store = loom_core::store::Store::new(&home);
    let p: loom_core::model::Project = serde_json::from_value(serde_json::json!({
        "id": "loom", "slug": "loom", "name": "Loom", "created": 0, "goal": "Inspect prompt buckets.",
        "prompt_snapshots": true
    }))
    .unwrap();
    store.save_project(&p).unwrap();
    store.save_instructions("loom", "Keep responses short.").unwrap();
    let t = loom_core::model::ThreadMeta { id: "t-0001".into(), title: "Audit buckets".into(), ..loom_core::model::ThreadMeta::default() };
    store.save_thread("loom", &t).unwrap();
    let brief = "You are a worker thread.\n\n## Reply style\n\nShort.\n\n## Workspace\n\nWorktree.\n\n## Safeguards\n\nNone.\n\n## Other threads\n\nNone.\n";
    store.write_atomic(&store.thread_dir("loom", "t-0001").join("brief.md"), brief.as_bytes()).unwrap();

    let bd = loom_core::coordinator::prompt::worker_brief_breakdown(brief);
    let snap = loom_core::coordinator::prompt::PromptSnapshot {
        ts: 1234,
        role: "worker".into(),
        turn: Some(1),
        model: "opus".into(),
        effort: "high".into(),
        system_prompt: None,
        prompt: None,
        brief_path: Some("/tmp/brief.md".into()),
        brief_hash: Some("deadbeef".into()),
        message_body: Some("<loom_status/>\nhello worker".into()),
        breakdown: bd,
    };
    loom_core::coordinator::prompt::write_prompt_snapshot(&store, &store.thread_dir("loom", "t-0001").join("snapshots"), 1, &snap).unwrap();

    let before = tree(&home);
    let run = |args: &[&str]| {
        let mut all = vec!["inspect"];
        all.extend_from_slice(args);
        let out = fx.cmd(&all).env("LOOM_HOME", &home).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };

    // --json always includes compact prompt_buckets; --prompts adds thread_prompts; --thread + --snapshot loads worker snapshot.
    let (code, stdout, stderr) = run(&["loom", "--prompts", "--thread", "t-0001", "--snapshot", "--json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert!(v["prompt_buckets"]["total_bytes"].as_u64().unwrap_or(0) > 0, "{v}");
    let names: Vec<&str> = v["prompt_buckets"]["buckets"].as_array().unwrap().iter().filter_map(|b| b["name"].as_str()).collect();
    assert_eq!(names, vec!["system", "openui", "instructions", "preferences", "library", "plan", "memory_index", "recent_conversation", "thread_table", "event"]);
    assert_eq!(v["thread_prompts"].as_array().unwrap().len(), 1);
    assert_eq!(v["thread_prompts"][0]["tid"], "t-0001");
    assert_eq!(v["thread_prompts"][0]["brief_present"], true);
    assert_eq!(v["thread_prompts"][0]["breakdown"]["total_bytes"], brief.len() as u64);
    assert_eq!(v["snapshot"]["role"], "worker");
    assert_eq!(v["snapshot"]["brief_hash"], "deadbeef");
    assert_eq!(v["snapshot"]["message_body"], "<loom_status/>\nhello worker");

    // Text mode prints bucket table, thread brief buckets, and snapshot body.
    let (code, txt, stderr) = run(&["loom", "--prompts", "--thread", "t-0001", "--snapshot"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(txt.contains("prompt buckets (coordinator dry-run)"), "{txt}");
    assert!(txt.contains("thread prompt buckets (t-0001 · Audit buckets)"), "{txt}");
    assert!(txt.contains("snapshot (worker · turn 1 · opus · high)"), "{txt}");
    assert!(txt.contains("hello worker"), "{txt}");

    // Unknown thread exits 1 cleanly.
    let (code, _, stderr) = run(&["loom", "--thread", "t-9999"]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("no thread `t-9999`"), "{stderr}");

    // Strictly read-only: zero file mutations, zero hub lock.
    assert_eq!(tree(&home), before);
    assert!(!home.join("hub.lock").exists());
}
