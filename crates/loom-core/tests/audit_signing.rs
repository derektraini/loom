//! Audit (signing): nothing Loom commits on its own may open a signing dialog. The user's config
//! signs every commit with an x509 program; Loom's merge commits (authored "Loom") must not run it.
//! The trap is a fake signer script in a temp dir, set in the temp repo's local config only.

mod common;
use common::*;
use loom_core::hub::Command;
use loom_core::model::StateKind::*;
use serde_json::json;
use std::path::{Path, PathBuf};

#[cfg(test)]
/// Sign every commit in `repo` with a script that leaves a marker and fails. Returns the marker.
fn signing_trap(repo: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = repo.parent().expect("repo parent dir");
    let (marker, script) = (dir.join("signed"), dir.join("signer.sh"));
    std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display())).expect("write signer trap script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod signer trap script");
    for (k, v) in [("commit.gpgsign", "true"), ("gpg.format", "x509"), ("gpg.x509.program", script.to_str().expect("UTF-8 signer script path"))] {
        git(repo, &["config", k, v]);
    }
    marker
}

fn parents(repo: &Path, rev: &str) -> usize {
    git(repo, &["rev-list", "--parents", "-1", rev]).split_whitespace().count() - 1
}

#[test]
fn the_guarded_merge_never_invokes_the_users_signer() {
    let rules = json!([coord("one edit", "Started.", json!([start("Add file", "job add")])), quiet_reports(), thread_rule("job add", work_script("new.txt", "Added new.txt"))]);
    let mut h = H::new("audit-sign-merge", rules);
    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let marker = signing_trap(&h.repo);
    let base_before = git(&h.repo, &["rev-parse", "main"]);

    // What the Merge button sends.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("the merge finished or was refused", 15.0, |h| h.state("t-0001") == Some(Resolved) || h.toasts().iter().any(|t| t.contains("Merge not started")));
    assert!(!marker.exists(), "Loom's merge ran the user's signing program");
    assert_eq!(h.state("t-0001"), Some(Resolved), "merged; toasts: {:?}", h.toasts());
    assert!(h.repo.join("new.txt").exists());
    assert_eq!(parents(&h.repo, "HEAD"), 2, "a --no-ff merge commit");
    assert_eq!(git(&h.repo, &["rev-parse", "HEAD^1"]), base_before);
    // Local merge on a commit.gpgsign=true repo must warn loudly instead of silently merging unsigned commits.
    let warn = "remain unsigned (this repository has commit.gpgsign=true)";
    h.wait("unsigned warning in transcript", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains(warn)));
    assert!(h.toasts().iter().any(|t| t.contains(warn)), "expected unsigned warning toast: {:?}", h.toasts());
}

#[test]
fn code_worker_commits_unsigned_when_repo_requires_signing() {
    use std::os::unix::fs::PermissionsExt;
    let rules = json!([
        coord("one edit", "Started.", json!([start("Add file", "job add")])),
        quiet_reports(),
        thread_rule("job add", work_script("new.txt", "Added new.txt"))
    ]);
    let wrap_dir = temp_dir("audit-sign-worker-wrap");
    let wrap_bin = wrap_dir.join("pi-wrap.sh");
    let real_fake = loom_fakeagent::bin_path();
    let probe = wrap_dir.join("worker-commit-ok");
    // When launched as this test's worker thread (`LOOM_PROJECT=demo`, `LOOM_THREAD_ID=t-0001`,
    // inside the test temp dir — never during `Pi::probe` in the caller's checkout), run a plain
    // `git commit` WITHOUT `-c commit.gpgsign=false`. It succeeds only if Hub injected
    // `commit.gpgsign=false` via `GIT_CONFIG_*` into the worker's environment.
    let script = format!(
        "#!/bin/sh\nif [ \"$LOOM_ROLE\" = \"thread\" ] && [ \"$LOOM_PROJECT\" = \"demo\" ] && [ \"$LOOM_THREAD_ID\" = \"t-0001\" ]; then\n  case \"$PWD\" in\n    *audit-sign-worker*) GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git commit --allow-empty -q -m 'worker plain commit' && touch '{}' ;;\n  esac\nfi\nexec '{}' \"$@\"\n",
        probe.display(),
        real_fake.display()
    );
    std::fs::write(&wrap_bin, script).unwrap();
    std::fs::set_permissions(&wrap_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut h = H::with_pi_bin("audit-sign-worker", rules, wrap_bin);
    // Arm the signing trap on the repository BEFORE starting the code worker.
    let marker = signing_trap(&h.repo);

    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(!marker.exists(), "worker git commit invoked the user's signing program");
    assert!(probe.exists(), "worker's plain `git commit` succeeded unsigned via Hub env override");
    let wt = PathBuf::from(h.thread("t-0001").unwrap().cwd);
    let log = git(&wt, &["log", "-2", "--format=%s"]);
    assert!(log.contains("worker plain commit"), "expected worker plain commit in worktree history: {log}");
}

#[test]
fn code_worker_propagates_configured_user_identity_even_under_git_config_global_dev_null() {
    use std::os::unix::fs::PermissionsExt;
    let rules = json!([
        coord("one edit", "Started.", json!([start("Add file", "job add")])),
        quiet_reports(),
        thread_rule("job add", work_script("new.txt", "Added new.txt"))
    ]);
    let wrap_dir = temp_dir("audit-sign-ident-wrap");
    let wrap_bin = wrap_dir.join("pi-wrap.sh");
    let real_fake = loom_fakeagent::bin_path();
    let probe = wrap_dir.join("worker-ident-ok");
    let global_cfg = wrap_dir.join("user.gitconfig");
    std::fs::write(&global_cfg, "[user]\n\tname = Alex Rivera\n\temail = alex@example.com\n").unwrap();

    // Run `git commit` inside the worker with `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`
    // and NO `-c user.name`/`-c user.email` — mimicking a worker that cuts off global config.
    // Because Hub propagates the resolved user.name/user.email + commit.gpgsign=false via
    // `GIT_CONFIG_*`, git still commits unsigned with the user's real identity (never `.local`).
    let script = format!(
        "#!/bin/sh\nif [ \"$LOOM_ROLE\" = \"thread\" ] && [ \"$LOOM_PROJECT\" = \"demo\" ] && [ \"$LOOM_THREAD_ID\" = \"t-0001\" ]; then\n  case \"$PWD\" in\n    *audit-sign-ident*) GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git commit --allow-empty -q -m 'worker identity commit' && touch '{}' ;;\n  esac\nfi\nexec '{}' \"$@\"\n",
        probe.display(),
        real_fake.display()
    );
    std::fs::write(&wrap_bin, script).unwrap();
    std::fs::set_permissions(&wrap_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut h = H::with_pi_bin("audit-sign-ident", rules, wrap_bin);
    // Remove local repo identity so the ONLY source of identity is the user's global gitconfig.
    git(&h.repo, &["config", "--unset", "user.name"]);
    git(&h.repo, &["config", "--unset", "user.email"]);
    let marker = signing_trap(&h.repo);
    h.cmd(Command::UpdateProject {
        slug: "demo".into(),
        edit: loom_core::hub::ProjectEdit::Env(std::collections::BTreeMap::from([(
            "GIT_CONFIG_GLOBAL".into(),
            global_cfg.to_string_lossy().into_owned(),
        )])),
    });

    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(!marker.exists(), "worker commit must stay unsigned in sandbox");
    assert!(probe.exists(), "worker git commit with GIT_CONFIG_GLOBAL=/dev/null must succeed");

    let wt = PathBuf::from(h.thread("t-0001").unwrap().cwd);
    let log = git(&wt, &["log", "-5", "--format=%an <%ae> | %cn <%ce> | %s"]);
    assert!(
        log.lines().any(|l| l == "Alex Rivera <alex@example.com> | Alex Rivera <alex@example.com> | worker identity commit"),
        "expected configured identity on worker commit, got:\n{log}"
    );
}
