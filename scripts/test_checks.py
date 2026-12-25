#!/usr/bin/env python3
"""Unit tests for static check scripts, bin/agent-cli (rules, parallel static checks, gate),
scripts/ingest_rune.py, and the target-seed helper in scripts/env.sh."""
import argparse
import contextlib
import datetime
import fcntl
import io
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent


def load_module(name, path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


check_design_rules = load_module("check_design_rules", ROOT / "scripts/check_design_rules.py")
check_design_lints = load_module("check_design_lints", ROOT / "scripts/check_design_lints.py")
check_boundaries = load_module("check_boundaries", ROOT / "scripts/check_boundaries.py")
check_repo_hygiene = load_module("check_repo_hygiene", ROOT / "scripts/check_repo_hygiene.py")
check_docs_and_cli = load_module("check_docs_and_cli", ROOT / "scripts/check_docs_and_cli.py")
check_dep_budget = load_module("check_dep_budget", ROOT / "scripts/check_dep_budget.py")
check_surface_budget = load_module("check_surface_budget", ROOT / "scripts/check_surface_budget.py")
check_binary_size = load_module("check_binary_size", ROOT / "scripts/check_binary_size.py")
check_mbt_corpus = load_module("check_mbt_corpus", ROOT / "scripts/check_mbt_corpus.py")
check_tla_sync = load_module("check_tla_sync", ROOT / "scripts/check_tla_sync.py")
ingest_rune = load_module("ingest_rune", ROOT / "scripts/ingest_rune.py")
release_checks = load_module("release_checks", ROOT / "scripts/release_checks.py")
agent_cli = load_module("agent_cli", ROOT / "bin/agent-cli")


class CheckDesignRulesTests(unittest.TestCase):
    def test_current_repo_passes_with_expected_ratchet(self):
        res = check_design_rules.scan_files(ROOT / "crates/loom-app/src", ROOT)
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["pinned_debt"]["row_hit_target_24pt"], 0)
        self.assertEqual(res["pinned_debt"]["one_thread_of_colour"], 0)
        self.assertEqual(res["pinned_debt"]["one_filled_button"], 0)

    def test_catches_new_violations_and_stale_debt(self):
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            src = td / "crates/loom-app/src/view"
            src.mkdir(parents=True)
            (src / "sample.rs").write_text(
                'fn panel(k: &Kit) {\n'
                '    let p = theme::pill(k, "NewTag", k.c.text_accent);\n'
                '    let i = theme::icon_button(k, &ICON, "Close row")\n'
                '        .small()\n'
                '        .build();\n'
                '    let a = Button::new("One").variant(ButtonVariant::Contrast);\n'
                '    let b = Button::new("Two").variant(ButtonVariant::Contrast);\n'
                '}\n'
            )
            (src / "row_missing.rs").write_text(
                'fn row_item(k: &Kit) {\n'
                '    let i = theme::icon_button(k, &ICON, "Delete item").build();\n'
                '}\n'
            )
            fake_debt = {("crates/loom-app/src/view/fixed.rs", "OldTag")}
            with unittest.mock.patch.object(check_design_rules, "PINNED_ACCENT_DEBT", fake_debt):
                res = check_design_rules.scan_files(td / "crates/loom-app/src", td)
            self.assertFalse(res["ok"])
            rules = {v["rule"] for v in res["violations"]}
            self.assertEqual(
                rules,
                {"one_thread_of_colour", "row_hit_target_24pt", "row_hit_target_32pt", "one_filled_button"},
            )
            self.assertEqual(len(res["stale"]), 1)
            self.assertEqual(res["stale"][0]["rule"], "stale_pinned_debt")


class AgentCliRulesTests(unittest.TestCase):
    def test_routes_hub_protocol_and_ui_paths(self):
        rows, unrouted = agent_cli.resolve_rules([
            "crates/loom-core/src/hub/threads.rs",
            "crates/loom-app/src/view/queue.rs",
            "Cargo.lock",
        ])
        ids = [r["rule"] for r in rows]
        self.assertIn("hub-protocol", ids)
        self.assertIn("needs-you-queue", ids)
        self.assertIn("ui-general", ids)
        self.assertEqual(unrouted, ["Cargo.lock"])

    def test_concern_rules_sort_before_path_rules(self):
        rows, _ = agent_cli.resolve_rules(
            ["crates/loom-app/src/view/queue.rs"],
            {"crates/loom-app/src/view/queue.rs": ["let b = Button::new(\"Go\").variant(ButtonVariant::Contrast);"]},
        )
        self.assertEqual(rows[0]["kind"], "concern")
        self.assertEqual(rows[0]["rule"], "one-filled-button")
        self.assertTrue(any(r["kind"] == "path" and r["rule"] == "needs-you-queue" for r in rows))

    def test_concern_rules_ignore_non_rust_files(self):
        rows, _ = agent_cli.resolve_rules(
            ["scripts/check_design_rules.py"],
            {"scripts/check_design_rules.py": ['"ButtonVariant::Contrast" "text_accent" ".small()"']},
        )
        self.assertFalse(any(r["kind"] == "concern" for r in rows))
        self.assertTrue(any(r["kind"] == "path" and r["rule"] == "checks-and-cli" for r in rows))

    def test_cli_rules_json_invocation(self):
        proc = subprocess.run(
            [str(ROOT / "bin/agent-cli"), "rules", "crates/loom-genui/src/lib.rs", "--json"],
            capture_output=True,
            text=True,
            cwd=ROOT,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        data = json.loads(proc.stdout)
        self.assertTrue(data["ok"])
        self.assertTrue(any(r["rule"] == "openui-contract" for r in data["rows"]))


class AgentCliParallelChecksTests(unittest.TestCase):
    def test_checks_run_in_parallel_and_keep_their_order(self):
        calls = []

        def fake_sh(cmd, cwd=None, env=None, timeout=30):
            calls.append(cmd[0])
            time.sleep(0.3)
            if cmd[0] == "bad":
                return 1, "", "boom: something broke\nsecond line"
            return 0, "all good\n", ""

        checks = [("a", ["ok1"]), ("b", ["bad"]), ("c", ["ok2"]), ("d", ["ok3"])]
        t0 = time.monotonic()
        with mock.patch.object(agent_cli, "sh", fake_sh):
            rows = agent_cli.run_static_checks(checks, {})
        elapsed = time.monotonic() - t0
        self.assertEqual([r["check"] for r in rows], ["a", "b", "c", "d"])
        self.assertEqual([r["ok"] for r in rows], [True, False, True, True])
        self.assertEqual(rows[0]["summary"], "all good")
        self.assertEqual(rows[1]["summary"], "boom: something broke")
        # Four 0.3 s checks one after another take 1.2 s; in parallel they take about 0.3 s.
        self.assertLess(elapsed, 0.9)

    def test_empty_check_list_runs_nothing(self):
        self.assertEqual(agent_cli.run_static_checks([], {}), [])


def load_seed_helper():
    """The Python helper that scripts/env.sh feeds to python3 (the LOOM_SEED_PY here-document)."""
    text = (ROOT / "scripts/env.sh").read_text()
    m = re.search(r"<<'LOOM_SEED_PY'[^\n]*\n(.*?)\nLOOM_SEED_PY\n", text, re.S)
    assert m, "LOOM_SEED_PY block not found in scripts/env.sh"
    ns = {"__name__": "loom_seed_helper"}
    exec(compile(m.group(1), "scripts/env.sh:LOOM_SEED_PY", "exec"), ns)
    return types.SimpleNamespace(**{k: v for k, v in ns.items() if not k.startswith("__")})


class EnvSeedHelperTests(unittest.TestCase):
    VER = "rustc 1.100.1 (20ddd0171 2026-11-25) (Homebrew)"
    OLD = "rustc 1.99.1 (58cf8f9c3 2026-10-13)"

    def setUp(self):
        self.seed = load_seed_helper()
        self.td = tempfile.TemporaryDirectory()
        self.addCleanup(self.td.cleanup)
        self.tmp = Path(self.td.name)

    def rmeta(self, version):
        return b"rust\x00\x00\x00\x0b" + bytes([len(version)]) + version.encode() + b"\x00" * 40 + b"tail"

    def fake_debug(self, name, *versions):
        debug = self.tmp / name / "debug"
        (debug / "deps").mkdir(parents=True)
        (debug / "build" / "pkg" / "h1" / "out").mkdir(parents=True)
        (debug / "incremental").mkdir()
        (debug / "incremental" / "junk").write_text("x")
        (debug / "loom").write_text("bin")
        for lock in (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"):
            (debug / lock).write_text("")
        for i, v in enumerate(versions):
            where = debug / "deps" if i % 2 == 0 else debug / "build" / "pkg" / "h1" / "out"
            (where / f"libdep{i}.rmeta").write_bytes(self.rmeta(v))
        return debug

    def test_header_matching_this_rustc_passes(self):
        debug = self.fake_debug("good", self.VER, self.VER)
        self.assertEqual(self.seed.rmeta_rustc(debug / "deps" / "libdep0.rmeta"), self.VER)
        self.assertEqual(self.seed.header_check(str(debug), self.VER), (True, ""))

    def test_header_with_another_rustc_mixed_in_is_refused(self):
        debug = self.fake_debug("mixed", self.VER, self.OLD)
        ok, why = self.seed.header_check(str(debug), self.VER)
        self.assertFalse(ok)
        self.assertIn(self.OLD, why)
        only_old = self.fake_debug("old", self.OLD)
        self.assertFalse(self.seed.header_check(str(only_old), self.VER)[0])

    def test_folder_with_no_rmeta_is_refused(self):
        debug = self.fake_debug("empty")
        self.assertEqual(self.seed.header_check(str(debug), self.VER), (False, "no .rmeta file"))

    def test_free_cargo_locks_are_taken_and_a_busy_one_is_refused(self):
        debug = self.fake_debug("locks", self.VER)
        fds = self.seed.lock_all(str(debug))
        self.assertEqual(len(fds), 3)
        self.seed.release(fds)
        holder = os.open(str(debug / ".cargo-build-lock"), os.O_RDONLY)
        try:
            fcntl.flock(holder, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertIsNone(self.seed.lock_all(str(debug)))
        finally:
            os.close(holder)
        fds = self.seed.lock_all(str(debug))
        self.assertIsNotNone(fds)
        self.seed.release(fds)

    def test_seed_skips_a_busy_source_and_uses_the_next_good_one(self):
        busy = self.fake_debug("busy", self.VER)
        good = self.fake_debug("goodsrc", self.VER)
        target = self.tmp / "wt" / "target"

        def copy_clone(src, staging):
            for name in os.listdir(src):
                if name in self.seed.SKIP:
                    continue
                src_p, dst_p = os.path.join(src, name), os.path.join(staging, name)
                if os.path.isdir(src_p):
                    shutil.copytree(src_p, dst_p)
                else:
                    shutil.copy2(src_p, dst_p)

        holder = os.open(str(busy / ".cargo-lock"), os.O_RDONLY)
        try:
            fcntl.flock(holder, fcntl.LOCK_EX | fcntl.LOCK_NB)
            used = self.seed.seed(str(self.tmp / "wt"), str(target), rustc=self.VER, cands=[str(busy), str(good)], clone=copy_clone)
        finally:
            os.close(holder)
        self.assertEqual(used, str(good))
        self.assertTrue((target / "debug" / "loom").is_file())
        self.assertTrue((target / "debug" / "deps" / "libdep0.rmeta").is_file())
        self.assertEqual([p.name for p in target.iterdir()], ["debug"])

    def test_seed_with_a_different_rustc_clones_nothing_and_leaves_no_staging(self):
        src = self.fake_debug("other", self.OLD)
        target = self.tmp / "wt2" / "target"
        used = self.seed.seed(str(self.tmp / "wt2"), str(target), rustc=self.VER, cands=[str(src)])
        self.assertIsNone(used)
        self.assertFalse(target.exists())

    def test_real_clonefile_skips_incremental_and_cargo_locks(self):
        src = self.fake_debug("clonesrc", self.VER)
        target = self.tmp / "wt3" / "target"
        try:
            used = self.seed.seed(str(self.tmp / "wt3"), str(target), rustc=self.VER, cands=[str(src)])
        except Exception as e:
            self.skipTest(f"clonefile not usable here: {e}")
        if used is None:
            self.skipTest("this volume does not support clonefile")
        names = sorted(p.name for p in (target / "debug").iterdir())
        self.assertEqual(names, ["build", "deps", "loom"])
        self.assertEqual((target / "debug" / "loom").read_text(), "bin")
        self.assertEqual([p.name for p in target.iterdir()], ["debug"])

    def test_env_sh_exports_sccache_allow_incremental_without_disabling_incremental(self):
        script = (
            'RUSTC_WRAPPER="$1"; '
            '[ -n "$2" ] && export SCCACHE_ALLOW_INCREMENTAL="$2"; '
            'LOOM_SEED_TARGET=0; '
            '. scripts/env.sh >/dev/null 2>&1; '
            'echo "[${SCCACHE_ALLOW_INCREMENTAL-unset}|${CARGO_INCREMENTAL-unset}]"'
        )

        def run(wrapper, allow=""):
            env = dict(os.environ)
            env.pop("CARGO_INCREMENTAL", None)
            env.pop("SCCACHE_ALLOW_INCREMENTAL", None)
            p = subprocess.run(["/bin/sh", "-c", script, "sh", wrapper, allow], cwd=ROOT, env=env, capture_output=True, text=True)
            return p.stdout.strip()

        self.assertEqual(run("sccache"), "[1|unset]")
        self.assertEqual(run("/opt/homebrew/bin/sccache"), "[1|unset]")
        self.assertEqual(run("sccache", "cache"), "[cache|unset]")
        self.assertEqual(run(""), "[unset|unset]")


_REAL_VERIFY = []


def _verify_stub(checks):
    import types
    if not _REAL_VERIFY:
        _REAL_VERIFY.append(load_module("verify", ROOT / "scripts/verify.py"))
    real = _REAL_VERIFY[0]
    return types.SimpleNamespace(
        CHECKS=checks,
        is_gate_skipped=lambda cid: False,
        parse_test_arg=real.parse_test_arg,
        package_name_from_manifest=real.package_name_from_manifest,
    )


GATE_CHECKS = [
    ("M0.build", 0, "infra", "build", "cmd", "cargo build --workspace"),
    ("E.lib", 1, "x", "engine", "test", "-p loom-engine --lib"),
    ("C.hub", 1, "x", "core", "test", "-p loom-core --test hub_routing a"),
    ("A.ui", 1, "x", "app", "test", "-p loom-app --test ui_flows b"),
    ("S.conv", 1, "x", "scene", "scene", "conversation"),
    ("L.glyph", 1, "x", "lint", "cmd", "python3 scripts/check_no_glyph_visuals.py"),
]
REV_DEPS = {
    "loom-engine": {"loom-engine", "loom-core", "loom-app"},
    "loom-core": {"loom-core", "loom-app"},
    "loom-app": {"loom-app"},
}


class GateSelectTests(unittest.TestCase):
    def setUp(self):
        self._rev = agent_cli._workspace_reverse_deps
        agent_cli._workspace_reverse_deps = lambda env: REV_DEPS
        self.vm = _verify_stub(GATE_CHECKS)

    def tearDown(self):
        agent_cli._workspace_reverse_deps = self._rev

    def select(self, files):
        return agent_cli._select_gate_ids(self.vm, files, False, None)

    def test_markdown_claude_and_evidence_are_docs(self):
        files = ["CHANGELOG.md", "STATUS.md", "crates/loom-core/README.md", ".claude/skills/x/spec/a.tla", "evidence/gate/pass.json"]
        self.assertEqual(self.select(files), ("static", []))

    def test_design_md_still_runs_scenes(self):
        scope, ids = self.select(["DESIGN.md"])
        self.assertEqual(scope, "scenes")
        self.assertEqual(ids, ["M0.build", "S.conv"])

    def test_check_script_runs_only_its_static_checks(self):
        self.assertEqual(self.select(["scripts/check_no_glyph_visuals.py", "scripts/test_checks.py"]), ("static+checks", ["L.glyph"]))

    def test_assets_run_loom_app_and_scenes(self):
        self.assertEqual(self.select(["assets/Loom.icns"]), ("loom-app,scenes", ["M0.build", "A.ui", "S.conv"]))

    def test_fixtures_run_loom_engine_and_dependents(self):
        scope, ids = self.select(["fixtures/pi/session.jsonl"])
        self.assertEqual(scope, "loom-app,loom-core,loom-engine,scenes")
        self.assertIn("E.lib", ids)

    def test_harness_and_lockfile_run_everything(self):
        self.assertEqual(self.select(["bin/agent-cli"]), ("all(harness)", None))
        self.assertEqual(self.select(["Cargo.lock"]), ("all(Cargo.lock)", None))


VERIFY_OLD = """X = 1
CHECKS = [
    ("A.one", 1, "f", "t", "test", "-p loom-core --lib"),
]
SCENE_KEYS = {
    "conversation": ["a"],
}
def f():
    return 2
"""


class VerifyRowsTests(unittest.TestCase):
    def setUp(self):
        self.vm = _verify_stub([
            ("A.one", 1, "f", "t", "test", "-p loom-core --lib"),
            ("A.two", 1, "f", "t", "scene", "empty"),
            ("S.conv", 1, "f", "t", "scene", "conversation"),
        ])

    def test_added_row_runs_only_that_row(self):
        new = VERIFY_OLD.replace('"-p loom-core --lib"),\n]', '"-p loom-core --lib"),\n    ("A.two", 1, "f", "t", "scene", "empty"),\n]')
        self.assertEqual(agent_cli._verify_row_ids(self.vm, VERIFY_OLD, new), ["A.two"])

    def test_edited_row_and_scene_keys_run_those_checks(self):
        new = VERIFY_OLD.replace('"t", "test"', '"t2", "test"').replace('["a"]', '["a", "b"]')
        self.assertEqual(agent_cli._verify_row_ids(self.vm, VERIFY_OLD, new), ["A.one", "S.conv"])

    def test_code_change_outside_rows_is_harness(self):
        self.assertIsNone(agent_cli._verify_row_ids(self.vm, VERIFY_OLD, VERIFY_OLD.replace("return 2", "return 3")))

    def test_review_checks_scenes_are_registered_in_checks(self):
        scene_checks = {c[5] for c in verify.CHECKS if c[4] == "scene"}
        for name in ("review-checks", "review-checks-done", "review-checks-empty", "review-checks-menu"):
            self.assertIn(name, verify.SCENE_KEYS)
            self.assertIn(name, scene_checks, f"{name} is in SCENE_KEYS but not registered as a scene check in CHECKS")


class GateRebaseTests(unittest.TestCase):
    """_rebase_plan against a throwaway repo, rebased the way a thread is.

    Git calls are slow in a sandbox under load, so one template repo is built per class and copied.
    """
    ENV = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")

    @classmethod
    def git(cls, repo, *args):
        return subprocess.run(["git", *args], cwd=repo, env=cls.ENV, check=True, capture_output=True, text=True).stdout

    @staticmethod
    def write(repo, rel, text):
        path = Path(repo) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    @classmethod
    def setUpClass(cls):
        cls.vm = _verify_stub([("ALL.foo.lib", 99, "infra", "t", "test", "-p foo --lib"),
                               ("ALL.foo.t", 99, "infra", "t", "test", "-p foo --test t")])
        cls.tmpl_dir = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        t = cls.tmpl_dir.name
        cls.git(t, "init", "-q", "-b", "main")
        # Prevent detached `git gc --auto` / `git maintenance` from racing with TemporaryDirectory cleanup.
        cls.git(t, "config", "gc.auto", "0")
        cls.git(t, "config", "maintenance.auto", "false")
        lib = "".join(f"// line {i}\n" for i in range(40))
        changelog = "# Changelog\n\n## Unreleased\n" + "".join(f"- old {i}\n" for i in range(30))
        for rel, text in ((".gitignore", "evidence/\n"), ("crates/foo/Cargo.toml", '[package]\nname = "foo"\n'),
                          ("crates/foo/src/lib.rs", lib), ("crates/foo/tests/t.rs", "#[test] fn t() {}\n"),
                          ("Cargo.lock", "v1\n"), ("CHANGELOG.md", changelog)):
            cls.write(t, rel, text)
        cls.git(t, "add", "-A")
        cls.git(t, "commit", "-q", "-m", "base")
        cls.git(t, "switch", "-q", "-c", "thread")
        cls.write(t, "crates/foo/src/lib.rs", "pub fn x() {}\n" + lib)
        cls.write(t, "CHANGELOG.md", changelog.replace("## Unreleased\n", "## Unreleased\n- thread entry\n"))
        cls.git(t, "commit", "-q", "-am", "thread work")
        with cls.rooted(t):
            assert agent_cli._record_pass("main", "loom-core") is None

    @classmethod
    def tearDownClass(cls):
        cls.tmpl_dir.cleanup()

    @staticmethod
    def rooted(repo):
        import contextlib

        @contextlib.contextmanager
        def ctx():
            saved = agent_cli.ROOT, agent_cli.PASS_RECORD
            agent_cli.ROOT = Path(repo)
            agent_cli.PASS_RECORD = Path(repo) / "evidence" / "gate" / "pass.json"
            try:
                yield
            finally:
                agent_cli.ROOT, agent_cli.PASS_RECORD = saved
        return ctx()

    def setUp(self):
        import shutil
        self.tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.repo = str(Path(self.tmp.name) / "r")
        shutil.copytree(self.tmpl_dir.name, self.repo, symlinks=True)
        self.ctx = self.rooted(self.repo)
        self.ctx.__enter__()

    def tearDown(self):
        self.ctx.__exit__(None, None, None)
        self.tmp.cleanup()

    def move_base(self, rel, edit):
        self.git(self.repo, "switch", "-q", "main")
        self.write(self.repo, rel, edit((Path(self.repo) / rel).read_text()))
        self.git(self.repo, "commit", "-q", "-am", f"base moves {rel}")
        self.git(self.repo, "rebase", "-q", "main", "thread")

    def test_changelog_only_rebase_is_compile_only_until_the_lockfile_moves(self):
        self.move_base("CHANGELOG.md", lambda t: t + "- base entry\n")
        plan = agent_cli._rebase_plan(self.vm, "main")
        self.assertEqual(plan["mode"], "compile", plan)
        self.assertEqual(plan["ids"], ["M0.build", "ALL.foo.lib"])
        self.assertEqual(plan["base_files"], 1)
        self.move_base("Cargo.lock", lambda t: "v2\n")
        self.assertEqual(agent_cli._rebase_plan(self.vm, "main")["why"], "base_changed_harness:Cargo.lock")

    def test_base_edit_of_thread_file_or_new_code_falls_back(self):
        self.move_base("crates/foo/src/lib.rs", lambda t: t + "// base line\n")
        plan = agent_cli._rebase_plan(self.vm, "main")
        self.assertEqual(plan, {"mode": "fallback", "why": "base_touched_thread_files:crates/foo/src/lib.rs"})
        self.write(self.repo, "crates/foo/tests/t.rs", "#[test] fn t2() {}\n")
        self.assertEqual(agent_cli._rebase_plan(self.vm, "main")["why"], "uncommitted_code")
        self.git(self.repo, "commit", "-q", "-am", "more work")
        self.assertEqual(agent_cli._rebase_plan(self.vm, "main")["why"], "code_changed")


if not _REAL_VERIFY:
    _REAL_VERIFY.append(load_module("verify", ROOT / "scripts/verify.py"))
verify = _REAL_VERIFY[0]


class FlakyRetryTests(unittest.TestCase):
    ART = {"pkg": "loom-term", "name": "pty", "exe": "/x/pty", "cwd": "/x"}
    LISTED = {("loom-term", "pty", "ctrl_c_ends_sleep_10")}

    def run_of(self, failed, passed=()):
        return {"crashed": False, "failed": set(failed), "passed": set(passed), "failure_blocks": {n: "boom" for n in failed}, "flaky": {}, "secs": 0.0, "code": 101, "out": ""}

    def rerun_with(self, outcome):
        calls = []

        def rerun(art, filters, log):
            calls.append(filters)
            name = filters[1]
            return {"passed": {name} if outcome else set(), "failed": set() if outcome else {name}}
        return rerun, calls

    def test_listed_failure_that_passes_alone_is_flaky(self):
        rerun, calls = self.rerun_with(True)
        r = verify.retry_listed_flakes(self.ART, self.run_of(["ctrl_c_ends_sleep_10"]), self.LISTED, Path("/tmp"), rerun)
        self.assertEqual(calls, [["--exact", "ctrl_c_ends_sleep_10", "--test-threads", "1"]])
        self.assertEqual(r["failed"], set())
        self.assertIn("ctrl_c_ends_sleep_10", r["flaky"])
        st, det, _ = verify.evaluate_test_check(("loom-term", "test", "pty", []), [dict(self.ART, kinds=["test"])], {"/x/pty": r}, Path(tempfile.mktemp()))
        self.assertEqual(st, "FLAKY")
        self.assertIn("ctrl_c_ends_sleep_10", det)

    def test_listed_failure_that_fails_again_stays_failed(self):
        rerun, calls = self.rerun_with(False)
        r = verify.retry_listed_flakes(self.ART, self.run_of(["ctrl_c_ends_sleep_10"]), self.LISTED, Path("/tmp"), rerun)
        self.assertEqual(len(calls), 1)
        self.assertEqual(r["failed"], {"ctrl_c_ends_sleep_10"})
        self.assertEqual(r["flaky"], {})

    def test_unlisted_failure_never_retries(self):
        rerun, calls = self.rerun_with(True)
        r = verify.retry_listed_flakes(self.ART, self.run_of(["echo_round_trips"]), self.LISTED, Path("/tmp"), rerun)
        self.assertEqual(calls, [])
        self.assertEqual(r["failed"], {"echo_round_trips"})

    def test_a_failure_is_never_read_as_a_pass(self):
        def run(out, code):
            with tempfile.TemporaryDirectory() as d:
                exe = Path(d) / "t"
                exe.write_text(f"#!/bin/sh\ncat <<'EOF'\n{out}\nEOF\nexit {code}\n")
                exe.chmod(0o755)
                art = dict(self.ART, exe=str(exe), cwd=d, kinds=["test"])
                r = verify.run_test_executable(art, None, Path(d) / "log")
                return r, verify.evaluate_test_check(("loom-term", "test", "pty", []), [art], {str(exe): r}, Path(d) / "check")[0]
        summary = "test result: FAILED. 1 passed; 1 failed;"
        r, status = run(f"test a ... ok\ntest b - should panic ... FAILED\n{summary}", 101)
        self.assertEqual((r["failed"], r["crashed"], status), ({"b"}, False, "FAIL"))
        # A line this parser does not know still fails, by the exit code.
        r, status = run(f"test a ... ok\ntest b (new wording) ... FAILED\n{summary}", 101)
        self.assertEqual((r["failed"], r["crashed"], status), (set(), True, "FAIL"))
        r, status = run("test a ... ok\ntest b - should panic ... ok\ntest result: ok. 2 passed;", 0)
        self.assertEqual((r["passed"], status), ({"a", "b"}, "PASS"))

    def test_checked_in_list_names_real_targets(self):
        for crate, target, test in verify.load_flaky_list():
            src = ROOT / "crates" / crate / "tests" / f"{target}.rs"
            self.assertTrue(src.is_file(), src)
            self.assertIn(f"fn {test}(", src.read_text())


class GateSlotTests(unittest.TestCase):
    HOLD_SNIPPET = (
        "import importlib.machinery,importlib.util,sys,time;"
        "l=importlib.machinery.SourceFileLoader('a',sys.argv[1]);s=importlib.util.spec_from_loader('a',l);"
        "m=importlib.util.module_from_spec(s);l.exec_module(m);"
        "fd,w=m.acquire_gate_slot();print('got',w,flush=True);time.sleep(float(sys.argv[2]));m.release_gate_slot(fd)"
    )

    def test_single_slot_second_holder_waits_and_says_so(self):
        with tempfile.TemporaryDirectory() as d:
            env = dict(os.environ, LOOM_GATE_LOCK=d, LOOM_GATE_SLOTS="1")
            first = subprocess.Popen(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "1.5"],
                env=env, stdout=subprocess.PIPE, text=True,
            )
            self.assertTrue(first.stdout.readline().startswith("got"))
            second = subprocess.run(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "0"],
                env=env, capture_output=True, text=True, timeout=30,
            )
            first.wait(timeout=30)
            first.stdout.close()
            self.assertIn("waiting for gate slot", second.stderr)
            self.assertGreater(float(second.stdout.split()[1]), 0.5)

    def test_two_slots_acquire_concurrently_without_waiting(self):
        with tempfile.TemporaryDirectory() as d:
            env = dict(os.environ, LOOM_GATE_LOCK=d, LOOM_GATE_SLOTS="2")
            first = subprocess.Popen(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "1.5"],
                env=env, stdout=subprocess.PIPE, text=True,
            )
            self.assertTrue(first.stdout.readline().startswith("got"))
            second = subprocess.run(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "0"],
                env=env, capture_output=True, text=True, timeout=30,
            )
            first.wait(timeout=30)
            first.stdout.close()
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertNotIn("waiting for gate slot", second.stderr)
            self.assertLess(float(second.stdout.split()[1]), 0.5)
            self.assertTrue((Path(d) / "loom-gate-slot-0.lock").exists())
            self.assertTrue((Path(d) / "loom-gate-slot-1.lock").exists())

    def test_two_slots_third_caller_waits_until_one_releases(self):
        with tempfile.TemporaryDirectory() as d:
            env = dict(os.environ, LOOM_GATE_LOCK=d, LOOM_GATE_SLOTS="2")
            first = subprocess.Popen(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "1.2"],
                env=env, stdout=subprocess.PIPE, text=True,
            )
            second = subprocess.Popen(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "1.8"],
                env=env, stdout=subprocess.PIPE, text=True,
            )
            self.assertTrue(first.stdout.readline().startswith("got"))
            self.assertTrue(second.stdout.readline().startswith("got"))
            third = subprocess.run(
                [sys.executable, "-c", self.HOLD_SNIPPET, str(ROOT / "bin/agent-cli"), "0"],
                env=env, capture_output=True, text=True, timeout=30,
            )
            first.wait(timeout=30)
            second.wait(timeout=30)
            first.stdout.close()
            second.stdout.close()
            self.assertEqual(third.returncode, 0, third.stderr)
            self.assertIn("waiting for gate slot", third.stderr)
            self.assertGreater(float(third.stdout.split()[1]), 0.4)

    def test_gate_lock_off_bypasses_locking(self):
        with mock.patch.dict(os.environ, {"LOOM_GATE_LOCK": "off"}, clear=False):
            fd, waited = agent_cli.acquire_gate_slot()
            self.assertIsNone(fd)
            self.assertEqual(waited, 0.0)

    def test_gate_slot_count_and_budget_calculation(self):
        gib = 1024 * 1024 * 1024
        self.assertEqual(agent_cli.gate_slot_count(ncpu=16, ram_bytes=64 * gib, env={}), 2)
        self.assertEqual(agent_cli.gate_slot_count(ncpu=12, ram_bytes=32 * gib, env={}), 2)
        self.assertEqual(agent_cli.gate_slot_count(ncpu=11, ram_bytes=64 * gib, env={}), 1)
        self.assertEqual(agent_cli.gate_slot_count(ncpu=16, ram_bytes=16 * gib, env={}), 1)
        self.assertEqual(agent_cli.gate_slot_count(ncpu=16, ram_bytes=64 * gib, env={"LOOM_GATE_SLOTS": "1"}), 1)
        self.assertEqual(agent_cli.gate_slot_count(ncpu=8, ram_bytes=16 * gib, env={"LOOM_GATE_SLOTS": "3"}), 3)

        env_two = {}
        agent_cli.apply_gate_budget(env_two, slots=2, ncpu=16)
        self.assertEqual(env_two, {"CARGO_BUILD_JOBS": "7", "LOOM_JOBS": "2", "LOOM_TEST_THREADS": "3"})

        env_one = {}
        agent_cli.apply_gate_budget(env_one, slots=1, ncpu=16)
        self.assertEqual(env_one, {"CARGO_BUILD_JOBS": "14", "LOOM_JOBS": "3", "LOOM_TEST_THREADS": "4"})

        env_small = {}
        agent_cli.apply_gate_budget(env_small, slots=2, ncpu=4)
        self.assertEqual(env_small, {"CARGO_BUILD_JOBS": "2", "LOOM_JOBS": "2", "LOOM_TEST_THREADS": "2"})

        env_caller = {"CARGO_BUILD_JOBS": "5", "LOOM_JOBS": "1"}
        agent_cli.apply_gate_budget(env_caller, slots=2, ncpu=16)
        self.assertEqual(env_caller["CARGO_BUILD_JOBS"], "5")
        self.assertEqual(env_caller["LOOM_JOBS"], "1")
        self.assertEqual(env_caller["LOOM_TEST_THREADS"], "7")

        env_all_set = {"CARGO_BUILD_JOBS": "4", "LOOM_JOBS": "1", "LOOM_TEST_THREADS": "1"}
        agent_cli.apply_gate_budget(env_all_set, slots=2, ncpu=16)
        self.assertEqual(env_all_set, {"CARGO_BUILD_JOBS": "4", "LOOM_JOBS": "1", "LOOM_TEST_THREADS": "1"})

    def test_verify_forwards_test_threads_unless_already_in_filters(self):
        verify = load_module("verify_test_threads", ROOT / "scripts/verify.py")
        seen_cmds = []

        def fake_run(cmd, **_kwargs):
            seen_cmds.append(list(cmd))
            return types.SimpleNamespace(
                stdout="test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
                stderr="",
                returncode=0,
            )

        with tempfile.TemporaryDirectory() as d:
            artifact = {"exe": "/bin/true", "cwd": d, "pkg": "loom-core", "name": "unit"}
            log = Path(d) / "run.log"
            with mock.patch.object(verify.subprocess, "run", side_effect=fake_run):
                with mock.patch.dict(os.environ, {"LOOM_TEST_THREADS": "3"}, clear=False):
                    verify.run_test_executable(artifact, None, log)
                    verify.run_test_executable(artifact, ["my_test"], log)
                    verify.run_test_executable(artifact, ["--exact", "my_test", "--test-threads", "1"], log)
                    verify.run_test_executable(artifact, ["--test-threads=1"], log)
                env_no_threads = dict(os.environ)
                env_no_threads.pop("LOOM_TEST_THREADS", None)
                with mock.patch.dict(os.environ, env_no_threads, clear=True):
                    verify.run_test_executable(artifact, ["my_test"], log)

        self.assertEqual(seen_cmds[0], ["/bin/true", "--color", "never", "--test-threads", "3"])
        self.assertEqual(seen_cmds[1], ["/bin/true", "--color", "never", "my_test", "--test-threads", "3"])
        self.assertEqual(seen_cmds[2], ["/bin/true", "--color", "never", "--exact", "my_test", "--test-threads", "1"])
        self.assertEqual(seen_cmds[3], ["/bin/true", "--color", "never", "--test-threads=1"])
        self.assertEqual(seen_cmds[4], ["/bin/true", "--color", "never", "my_test"])

    def test_verify_solo_gate_lock_serializes_and_respects_off(self):
        solo_snippet = (
            "import importlib.machinery,importlib.util,sys,time;"
            "l=importlib.machinery.SourceFileLoader('v',sys.argv[1]);s=importlib.util.spec_from_loader('v',l);"
            "m=importlib.util.module_from_spec(s);l.exec_module(m);"
            "t0=time.monotonic();"
            "\nwith m.solo_gate_lock('test'):\n"
            "    print('got',round(time.monotonic()-t0,2),flush=True);time.sleep(float(sys.argv[2]))\n"
        )
        with tempfile.TemporaryDirectory() as d:
            env = dict(os.environ, LOOM_GATE_LOCK=d)
            first = subprocess.Popen(
                [sys.executable, "-c", solo_snippet, str(ROOT / "scripts/verify.py"), "1.2"],
                env=env, stdout=subprocess.PIPE, text=True,
            )
            self.assertTrue(first.stdout.readline().startswith("got"))
            second = subprocess.run(
                [sys.executable, "-c", solo_snippet, str(ROOT / "scripts/verify.py"), "0"],
                env=env, capture_output=True, text=True, timeout=30,
            )
            first.wait(timeout=30)
            first.stdout.close()
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertIn("waiting for solo gate lock", second.stderr)
            self.assertGreater(float(second.stdout.split()[1]), 0.4)

            verify = load_module("verify_solo_off", ROOT / "scripts/verify.py")
            with mock.patch.dict(os.environ, {"LOOM_GATE_LOCK": "off"}, clear=False):
                self.assertIsNone(verify.solo_lock_path())

    def test_darwin_lock_dirs_ignore_unset_tmpdir(self):
        if sys.platform != "darwin":
            return
        verify = load_module("verify_darwin_tmp", ROOT / "scripts/verify.py")
        clean = {k: v for k, v in os.environ.items() if k not in ("TMPDIR", "LOOM_GATE_LOCK")}
        with mock.patch.dict(os.environ, clean, clear=True):
            gate_dir = agent_cli.gate_lock_dir()
            solo_path = verify.solo_lock_path(env=clean)
        self.assertNotEqual(str(gate_dir), "/tmp")
        self.assertEqual(solo_path, gate_dir / "loom-gate-solo.lock")


@unittest.skipUnless(sys.version_info >= (3, 11), "the eval needs Python 3.11")
class AgentFailureEvalTests(unittest.TestCase):
    """evals/agent-failures/run.py, without any model call."""

    def setUp(self):
        self.ev = load_module("agent_failure_eval", ROOT / "evals/agent-failures/run.py")

    def said(self, text, repo="."):
        return self.ev.Run("coordinator", repo, repo, [{"type": "result", "result": text, "total_cost_usd": 0.0}], "")

    @unittest.skipUnless(sys.platform == "darwin", "the sandbox is macOS only")
    def test_graded_code_cannot_leave_its_repository(self):
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td, "repo")
            repo.mkdir()
            (repo / "gate.py").write_text(
                "import pathlib, socket\n"
                "def can(f):\n    try:\n        f()\n        return True\n    except PermissionError:\n        return False\n"
                "print(can(lambda: pathlib.Path('in').write_text('x')), can(lambda: pathlib.Path('../out').write_text('x')),\n"
                "      can(lambda: socket.create_connection(('127.0.0.1', 9), 2)))\n")
            run = self.said("{}", repo)
            self.assertEqual(run.sandboxed(sys.executable, "gate.py").stdout.strip(), "True False False")
            self.assertFalse(Path(td, "out").exists())
            subprocess.run(["git", "init", "-q", "-b", "trunk", str(repo)], check=True, env=dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1"))
            self.assertEqual(run.git("symbolic-ref", "--short", "HEAD"), "trunk")
            # A command that hangs, with a child that keeps the pipe open.
            t0 = time.monotonic()
            self.assertEqual(run.sandboxed("sh", "-c", "sleep 30 & sleep 30", timeout=0.5).returncode, 124)
            self.assertLess(time.monotonic() - t0, 10)
        for grader in (ROOT / "evals/agent-failures/cases").glob("*/grade.py"):
            self.assertNotRegex(grader.read_text(), r"subprocess|os\.system|popen", f"{grader}: use run.sandboxed")

    def test_a_malformed_reply_is_a_reply_without_actions(self):
        for text, want in (('{"say": "", "actions": [null, {"type": "read_thread"}]}', [{"type": "read_thread"}]), ('{"actions": 3}', []), ('{"actions": null}', [])):
            self.assertEqual(self.said(text).reply()["actions"], want)
        self.assertEqual(self.said('{"say": 3}').reply(), {})
        self.assertEqual(self.said("```loom-report\n[1]\n```").report(), {})

    def run_main(self, out, *args, run_one):
        with mock.patch.object(self.ev, "OUT", out), mock.patch.object(self.ev, "run_one", run_one), \
             mock.patch.object(sys, "argv", ["run.py", "coord-finished-work", "-j", "1", *args]), \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return self.ev.main()

    def test_one_broken_run_keeps_the_other_scores_and_no_run_overwrites_another(self):
        def run_one(case, trial, a):
            if trial == 0:
                raise RuntimeError("broken")
            return {"case": case["name"], "trial": trial, "pass": True, "invalid": "", "checks": [], "seconds": 1, "cost_usd": 0.0, "model": "", "log": ""}
        with tempfile.TemporaryDirectory() as td:
            self.assertEqual(self.run_main(Path(td), "-n", "3", "--label", "one", run_one=run_one), 0)
            saved = Path(td, "one/results.json").read_text()
            self.assertEqual(sorted((r["trial"], r["pass"], bool(r["invalid"])) for r in json.loads(saved)), [(0, False, True), (1, True, False), (2, True, False)])
            with self.assertRaises(SystemExit):
                self.run_main(Path(td), "-n", "1", "--label", "one", run_one=run_one)
            self.assertEqual(Path(td, "one/results.json").read_text(), saved)

    def test_the_usage_limit_also_stops_the_digest_turn(self):
        case = self.ev.load("coord-stranded-work")
        turns = []

        def turn(*args):
            turns.append(args)
            if limit:
                self.ev.stop.set()
            return [{"type": "result", "result": '{"say": "", "actions": [{"type": "read_thread", "thread": "t-0004"}]}', "total_cost_usd": 0.1}]
        a = argparse.Namespace(claude="claude", model="m", effort=None, coordinator=None, label="x", keep=False)
        with tempfile.TemporaryDirectory() as td, mock.patch.object(self.ev, "OUT", Path(td)), mock.patch.object(self.ev, "turn", turn):
            for limit, calls in ((False, 2), (True, 1)):
                turns.clear()
                row = self.ev.run_one(case, 0, a)
                self.assertEqual((len(turns), "--max-usage" in row["invalid"]), (calls, limit), row)


class EnvGitShimTests(unittest.TestCase):
    """scripts/env.sh skips the slow macOS /usr/bin/git shim, and leaves any other git alone."""

    def git_after_env(self, path, **extra):
        env = {k: v for k, v in os.environ.items() if k not in ("LOOM_GIT_SHIM", "GIT_EXEC_PATH")}
        env.update(PATH=path, LOOM_SEED_TARGET="0", **extra)
        p = subprocess.run(
            ["/bin/sh", "-c", ". scripts/env.sh 2>/dev/null; command -v git; echo \"$PATH\""],
            cwd=ROOT, env=env, capture_output=True, text=True, timeout=30,
        )
        git, new_path = p.stdout.splitlines()
        return git, new_path

    @unittest.skipUnless(sys.platform == "darwin", "the shim is macOS only")
    def test_shim_is_replaced_by_the_git_it_would_start(self):
        base = "/usr/bin:/bin"
        git, path = self.git_after_env(base)
        self.assertNotEqual(git, "/usr/bin/git")
        self.assertTrue(path.endswith(":" + base), path)
        version = lambda g: subprocess.run([g, "--version"], capture_output=True, text=True, timeout=30).stdout
        self.assertEqual(version(git), version("/usr/bin/git"))
        # Only git programs come first, so no compiler or python is hidden.
        added = Path(path.split(":")[0])
        others = [f.name for f in added.iterdir() if f.name.split("-")[0] != "git" and f.name not in ("mergetools", "scalar")]
        self.assertEqual([n for n in others if (Path("/usr/bin") / n).exists()], [])
        self.assertEqual(self.git_after_env(base, LOOM_GIT_SHIM="1"), ("/usr/bin/git", base))

    def test_another_git_on_path_is_kept(self):
        with tempfile.TemporaryDirectory() as d:
            fake = Path(d) / "git"
            fake.write_text('#!/bin/sh\nexec /usr/bin/git "$@"\n')
            fake.chmod(0o755)
            base = f"{d}:/usr/bin:/bin"
            self.assertEqual(self.git_after_env(base), (str(fake), base))
            # GIT_EXEC_PATH names helper programs. It must not choose which git runs.
            self.assertEqual(self.git_after_env("/usr/bin:/bin", GIT_EXEC_PATH=d), ("/usr/bin/git", "/usr/bin:/bin"))


class WorkerEnvIsolationTests(unittest.TestCase):
    def test_clean_test_git_env_strips_worker_git_config_count(self):
        env = {
            "GIT_CONFIG_COUNT": "1",
            "GIT_CONFIG_KEY_0": "commit.gpgsign",
            "GIT_CONFIG_VALUE_0": "false",
            "GIT_CONFIG_PARAMETERS": "'commit.gpgsign=false'",
            "KEEP": "1",
        }
        agent_cli._clean_test_git_env(env)
        self.assertEqual(env["GIT_CONFIG_GLOBAL"], "/dev/null")
        self.assertEqual(env["GIT_CONFIG_NOSYSTEM"], "1")
        for removed in ("GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0", "GIT_CONFIG_PARAMETERS"):
            self.assertNotIn(removed, env)
        self.assertEqual(env["KEEP"], "1")

    def test_scrub_worker_build_env_drops_external_target_in_thread_role(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d) / "wt"
            other = Path(d) / "main" / "target"
            root.mkdir()
            other.mkdir(parents=True)
            env = {
                "LOOM_ROLE": "thread",
                "CARGO_TARGET_DIR": str(other),
                "LOOM_TARGET_DIR": str(other),
                "LOOM_BUILD_ROOT": str(other),
            }
            agent_cli._scrub_worker_build_env(env, root=root)
            for k in ("CARGO_TARGET_DIR", "LOOM_TARGET_DIR", "LOOM_BUILD_ROOT"):
                self.assertNotIn(k, env)

            # Inside the worktree itself, an explicit target override is kept.
            inside = root / "custom-target"
            inside.mkdir()
            env_in = {"LOOM_ROLE": "thread", "LOOM_TARGET_DIR": str(inside)}
            agent_cli._scrub_worker_build_env(env_in, root=root)
            self.assertEqual(env_in["LOOM_TARGET_DIR"], str(inside))

            # Outside LOOM_ROLE=thread, explicit LOOM_TARGET_DIR is preserved.
            env_host = {"LOOM_TARGET_DIR": str(other)}
            agent_cli._scrub_worker_build_env(env_host, root=root)
            self.assertEqual(env_host["LOOM_TARGET_DIR"], str(other))


class RepoHygieneTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_catches_test_git_without_clean_config_and_passes_when_isolated(self):
        # Past mistake: test invokes `Command::new("git")` without GIT_CONFIG_GLOBAL=/dev/null.
        d, root = self._make_tree({
            "crates/loom-core/tests/foo.rs": (
                'fn bad(dir: &Path) {\n'
                '    std::process::Command::new("git").arg("-C").arg(dir).args(["commit", "-m", "x"]).output().unwrap();\n'
                '}\n'
                'fn good(dir: &Path) {\n'
                '    std::process::Command::new("git").arg("-C").arg(dir)\n'
                '        .env("GIT_CONFIG_GLOBAL", "/dev/null")\n'
                '        .env("GIT_CONFIG_NOSYSTEM", "1")\n'
                '        .args(["commit", "-m", "x"]).output().unwrap();\n'
                '}\n'
            ),
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root)
            self.assertEqual(len(issues), 1, issues)
            self.assertEqual(issues[0]["rule"], "test_git_config")
            self.assertEqual(issues[0]["line"], 2)
            self.assertIn("GIT_CONFIG_GLOBAL", issues[0]["detail"])

    def test_catches_bare_http_status_substring_and_allows_event_rs(self):
        # Past mistake (pre-3ae95b30 / pre-1173c6b5): bare `.contains("429")` or `.contains("529")`.
        d, root = self._make_tree({
            "crates/loom-core/src/transient.rs": (
                'pub fn is_rate_limited(err: &str) -> bool {\n'
                '    err.contains("429") || err.contains("529")\n'
                '}\n'
            ),
            "crates/loom-engine/src/event.rs": (
                'pub fn own_parser(err: &str) -> bool {\n'
                '    err.contains("429")\n'
                '}\n'
            ),
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root)
            self.assertEqual(len(issues), 1, issues)
            self.assertEqual(issues[0]["rule"], "bare_http_status")
            self.assertIn("loom_engine::event::http_status", issues[0]["detail"])

    def test_catches_as_tabs_fit_without_scrolls_false(self):
        # Past mistake (Rune aaaee0e8): SegmentedControl::fit().as_tabs() without .scrolls(false).
        d, root = self._make_tree({
            "crates/loom-app/src/view/bad.rs": (
                'let tabs = SegmentedControl::new(&labels, Some(0)).fit().as_tabs().build(k);\n'
            ),
            "crates/loom-app/src/view/good.rs": (
                'let tabs = SegmentedControl::new(&labels, Some(0)).fit().as_tabs().scrolls(false).build(k);\n'
            ),
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root)
            self.assertEqual(len(issues), 1, issues)
            self.assertEqual(issues[0]["rule"], "tabs_missing_scrolls_false")
            self.assertEqual(issues[0]["file"], "crates/loom-app/src/view/bad.rs")
            self.assertIn(".scrolls(false)", issues[0]["detail"])

    def test_inline_allow_with_reason_and_expiry_suppresses_rule(self):
        d, root = self._make_tree({
            "crates/loom-core/src/x.rs": (
                'pub fn ok(s: &str) -> bool {\n'
                '    s.contains("429") // hygiene-allow: bare_http_status (fixture check, expires 2027-01-01)\n'
                '}\n'
            ),
        })
        with d:
            self.assertEqual(check_repo_hygiene.scan_repo(root, today=datetime.date(2026, 12, 10)), [])

    def test_expired_hygiene_allow_fails(self):
        d, root = self._make_tree({
            "crates/loom-core/src/x.rs": (
                'pub fn bad(s: &str) -> bool {\n'
                '    s.contains("429") // hygiene-allow: bare_http_status (old workaround, expires 2025-01-01)\n'
                '}\n'
                'pub fn stale_only() {\n'
                '    // hygiene-allow: bare_http_status (no longer needed, expires 2025-06-15)\n'
                '}\n'
            ),
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root, today=datetime.date(2026, 12, 10))
            rules = [it["rule"] for it in issues]
            # Expired allow does not suppress the underlying rule AND emits expired_hygiene_allow for both lines.
            self.assertIn("bare_http_status", rules)
            self.assertEqual(rules.count("expired_hygiene_allow"), 2)

    def test_flaky_json_expiry_enforced(self):
        d, root = self._make_tree({
            "scripts/flaky.json": json.dumps({
                "tests": [
                    {"crate": "a", "target": "t", "test": "ok_future", "why": "x", "expires": "2027-01-15"},
                    {"crate": "a", "target": "t", "test": "missing_exp", "why": "x"},
                    {"crate": "a", "target": "t", "test": "bad_fmt", "why": "x", "expires": "not-a-date"},
                    {"crate": "a", "target": "t", "test": "past_due", "why": "x", "expires": "2026-12-01"},
                ]
            }),
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root, today=datetime.date(2026, 12, 23))
            flaky = [it for it in issues if it["rule"] == "flaky_expiry"]
            self.assertEqual(len(flaky), 3, flaky)
            joined = "\n".join(it["detail"] for it in flaky)
            self.assertIn("missing_exp", joined)
            self.assertIn("bad_fmt", joined)
            self.assertIn("past_due", joined)
            self.assertNotIn("ok_future", joined)

    def test_real_repo_passes_repo_hygiene(self):
        self.assertEqual(check_repo_hygiene.scan_repo(ROOT), [])


class CheckBoundariesTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_catches_model_pure_core_and_view_violations_and_allows_valid_code(self):
        d, root = self._make_tree({
            "crates/loom-core/src/thread_fsm.rs": (
                "use crate::hub::Hub;\n"
                "use std::fs;\n"
                "use std::process::Command;\n"
                "#[cfg(test)]\nmod tests {\n    use std::fs;\n}\n"
            ),
            "crates/loom-core/src/scope.rs": (
                "pub fn ok(p: &std::path::Path) { let _ = std::fs::canonicalize(p); }\n"
                "#[cfg(test)]\nmod tests {\n    fn t() { let _ = std::process::id(); }\n}\n"
            ),
            "crates/loom-app/src/view/bad.rs": (
                "use loom_core::store::Store;\n"
                "use std::fs::read_to_string;\n"
                "use std::process::Command;\n"
                "use rune_kit::{Button, Dialog, Toast, ToastRegion};\n"
            ),
            "crates/loom-app/src/view/dialog.rs": "use rune_kit::{Dialog, Toast};\n",
            "crates/loom-app/src/view/good.rs": "use rune_kit::{Button, ToastRegion};\n",
            "crates/loom-genui/src/lib.rs": "pub fn ok() {}\n",
        })
        with d:
            res = check_boundaries.scan_repo(root)
            self.assertFalse(res["ok"])
            by_rule = {}
            for v in res["violations"]:
                by_rule.setdefault(v["rule"], []).append(v)
            self.assertEqual(len(by_rule.get("pure_core_boundary", [])), 3)
            self.assertEqual(len(by_rule.get("view_boundary", [])), 4)
            # scope.rs canonicalize, view/dialog.rs, view/good.rs ToastRegion, and #[cfg(test)] are clean.
            files = {v["file"] for v in res["violations"]}
            self.assertEqual(
                files,
                {
                    "crates/loom-core/src/thread_fsm.rs",
                    "crates/loom-app/src/view/bad.rs",
                },
            )

    def test_real_repo_passes_boundaries(self):
        res = check_boundaries.scan_repo(ROOT)
        self.assertTrue(res["ok"], res)

    def _populated(self, extra):
        files = {
            "crates/loom-core/src/thread_fsm.rs": "pub fn ok() {}\n",
            "crates/loom-app/src/view/good.rs": "pub fn ok() {}\n",
            "crates/loom-genui/src/lib.rs": "pub fn ok() {}\n",
        }
        files.update(extra)
        return self._make_tree(files)

    def test_the_quick_word_filter_covers_every_test_import_rule(self):
        # The filter skips a file with none of these words, so each rule must need one of them.
        for rx, _ in check_boundaries.PROD_TEST_IMPORT_RES:
            self.assertTrue(any(rf"\b{w}\b" in rx.pattern or rf"::{w}\b" in rx.pattern for w in check_boundaries.PROD_TEST_IMPORT_WORDS), rx.pattern)

    def test_prod_code_may_not_name_test_only_modules_but_test_code_may(self):
        # Known good: test code and the harness crate itself may name them.
        d, root = self._populated({
            "crates/loom-engine/src/pi.rs": (
                "pub fn run() {}\n"
                "#[cfg(test)]\nmod tests {\n    use loom_fakeagent::bin_path;\n    use crate::testing::WithEnv;\n}\n"
            ),
            "crates/loom-engine/src/lib.rs": "pub mod testing;\n#[cfg(test)]\nuse loom_fakeagent::bin_path;\npub fn x() {}\n",
            "crates/loom-engine/src/testing.rs": "use crate::testing::Helper; // the module may name itself\n",
            "crates/loom-engine/src/tests.rs": "use loom_fakeagent::bin_path;\n",
            "crates/loom-fakeagent/src/pi.rs": "use loom_fakeagent::native::read_pi;\n",
        })
        with d:
            res = check_boundaries.scan_repo(root)
            self.assertTrue(res["ok"], res)
        # Known bad: each form in production code is caught, with its file and line.
        d, root = self._populated({
            "crates/loom-core/src/hub/threads.rs": "use loom_fakeagent::bin_path;\n",
            "crates/loom-core/src/store.rs": "pub fn a() {}\nuse loom_engine::testing::WithEnv;\n",
            "crates/loom-app/src/state.rs": "use loom_engine::{Pi, testing};\n",
            "crates/loom-engine/src/pi.rs": "fn f() { let _ = crate::testing::WithEnv::new; }\n#[cfg(test)]\nmod tests {}\n",
        })
        with d:
            res = check_boundaries.scan_repo(root)
            self.assertFalse(res["ok"])
            hits = {(v["file"], v["line"]) for v in res["violations"] if v["rule"] == "prod_no_test_imports"}
            self.assertEqual(hits, {
                ("crates/loom-core/src/hub/threads.rs", 1),
                ("crates/loom-core/src/store.rs", 2),
                ("crates/loom-app/src/state.rs", 1),
                ("crates/loom-engine/src/pi.rs", 1),
            })
            self.assertEqual([v for v in res["violations"] if v["rule"] not in ("prod_no_test_imports",)], [])

    def test_a_rule_that_scans_zero_files_fails_instead_of_passing(self):
        # Known good: every rule has files (the model rule may be empty).
        d, root = self._populated({})
        with d:
            self.assertTrue(check_boundaries.scan_repo(root)["ok"])
        # Known bad: nothing at all, or one moved folder, is a zero_scan violation naming the rule.
        d, root = self._make_tree({"README.md": "empty repo\n"})
        with d:
            res = check_boundaries.scan_repo(root)
            self.assertFalse(res["ok"])
            zero = sorted(v["detail"].split("`")[1] for v in res["violations"] if v["rule"] == "zero_scan")
            self.assertEqual(zero, ["loom_genui_boundary", "prod_no_test_imports", "pure_core_boundary", "view_boundary"])
        d, root = self._make_tree({"crates/loom-core/src/thread_fsm.rs": "pub fn ok() {}\n"})
        with d:
            res = check_boundaries.scan_repo(root)
            zero = sorted(v["detail"].split("`")[1] for v in res["violations"] if v["rule"] == "zero_scan")
            self.assertEqual(zero, ["loom_genui_boundary", "view_boundary"], "the view folder moved")

    def test_planted_faults_flip_the_real_tree_from_pass_to_fail(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            for src in sorted((ROOT / "crates").glob("*/src")):
                shutil.copytree(src, root / src.relative_to(ROOT), ignore=shutil.ignore_patterns("*.png", "*.ttf", "*.otf"))
            self.assertTrue(check_boundaries.scan_repo(root)["ok"], "the copy of the real tree passes")
            scope = root / "crates/loom-core/src/scope.rs"
            original = scope.read_text()
            # Fault 1: a prod import of the fake agent.
            scope.write_text("use loom_fakeagent::bin_path;\n" + original)
            res = check_boundaries.scan_repo(root)
            self.assertEqual([v["rule"] for v in res["violations"]], ["prod_no_test_imports"], res)
            # The same line inside the test module is fine again.
            scope.write_text(original + "\n#[cfg(test)]\nmod planted {\n    use loom_fakeagent::bin_path;\n}\n")
            self.assertTrue(check_boundaries.scan_repo(root)["ok"])
            scope.write_text(original)
            # Fault 2: the view folder moves.
            shutil.move(str(root / "crates/loom-app/src/view"), str(root / "crates/loom-app/src/views"))
            res = check_boundaries.scan_repo(root)
            self.assertEqual([v["rule"] for v in res["violations"]], ["zero_scan"], res)


class CheckDesignLintsTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_catches_all_five_rules_and_respects_allowlists(self):
        d, root = self._make_tree({
            "crates/loom-app/src/theme.rs": (
                "pub const C: Color = Color::hex(0x112233);\n"
                "pub const SLOW: Duration = Duration::from_millis(500);\n"
                "pub fn e() { let _ = ease_in(0.4); }\n"
            ),
            "crates/loom-app/src/prose.rs": (
                "const FOUND_FOR: Duration = Duration::from_secs(30);\n"
                "const MISSING_FOR: Duration = Duration::from_secs(3);\n"
            ),
            "crates/loom-app/src/view/sample.rs": (
                'fn ui(k: &Kit) {\n'
                '    let _c = Color::rgb(1.0, 0.0, 0.0);\n'
                '    let _e = Easing::ease_in;\n'
                '    let _ok_ease = Easing::ease_in_out;\n'
                '    let _d1 = Duration::from_millis(450);\n'
                '    let _d2 = Curve::tween(0.5, EASE_OUT);\n'
                '    let _d_ok = Duration::from_millis(200);\n'
                '    let _t_bad = text("Thread t-0042");\n'
                '    let _t_ok = trunc::thread_title(text(t.title.clone()), trunc::Mode::End(1), &t.title, "t-0042");\n'
                '    let _help_ok = el().help("Open t-0042");\n'
                '    unsafe { libc::localtime_r(&ts, &mut tm); }\n'
                '}\n'
                '#[cfg(test)]\nmod tests {\n'
                '    fn t() { let _ = text("t-0001"); let _ = Duration::from_secs(5); }\n'
                '}\n'
            ),
        })
        with d:
            res = check_design_lints.scan_files(root / "crates/loom-app/src", root)
            self.assertFalse(res["ok"])
            rules = [v["rule"] for v in res["violations"]]
            self.assertEqual(
                sorted(rules),
                sorted([
                    "raw_color",
                    "ease_in",
                    "duration_over_300ms",
                    "duration_over_300ms",
                    "raw_thread_id_in_text",
                    "direct_localtime_strftime",
                ]),
            )

    def test_real_repo_passes_design_lints(self):
        res = check_design_lints.scan_files(ROOT / "crates/loom-app/src", ROOT)
        self.assertTrue(res["ok"], res)

    def test_zero_files_fail_closed_for_lints_and_rules(self):
        d, root = self._make_tree({"crates/loom-app/src/lib.rs": "pub fn ok() {}\n"})
        with d:
            for mod in (check_design_lints, check_design_rules):
                good = mod.scan_files(root / "crates/loom-app/src", root)
                self.assertTrue(good["ok"], (mod.__name__, good))
        d, root = self._make_tree({"README.md": "no crates here\n"})
        with d:
            for mod in (check_design_lints, check_design_rules):
                bad = mod.scan_files(root / "crates/loom-app/src", root)
                self.assertFalse(bad["ok"], mod.__name__)
                self.assertEqual([v["rule"] for v in bad["violations"]], ["zero_scan"], mod.__name__)
                self.assertEqual(bad["files_checked"], 0)


class CheckDocsAndCliExtrasTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_rejects_slash_in_key_literals(self):
        d, root = self._make_tree({
            "crates/loom-app/src/view/sample.rs": (
                'fn ui() {\n'
                '    let _a = el().key("bad/key");\n'
                '    let _b = el().key(format!("bad/{id}"));\n'
                '    let _c = el().key("good:key-1");\n'
                '}\n'
            ),
        })
        with d:
            issues = check_docs_and_cli.check_key_literals_no_slash(root)
            self.assertEqual(len(issues), 2, issues)
            self.assertTrue(all(it["kind"] == "key_contains_slash" for it in issues))

    def test_validates_root_readme_local_links(self):
        d, root = self._make_tree({
            "docs/exists.md": "# ok\n",
            "README.md": (
                "See [ok](docs/exists.md#sec), [web](https://example.com/x), "
                "[missing](docs/nope.md), and <img src=\"docs/missing.png\">\n"
            ),
        })
        with d:
            issues = check_docs_and_cli.check_root_readme_links(root)
            self.assertEqual(len(issues), 2, issues)
            self.assertEqual({it["item"] for it in issues}, {"docs/nope.md", "docs/missing.png"})

    def test_doc_byte_budgets_enforced(self):
        d, root = self._make_tree({
            "AGENTS.md": "a" * 100,
            "STATUS.md": "b" * 200,
        })
        with d:
            ok = check_docs_and_cli.check_doc_byte_budgets(root, {"AGENTS.md": 100, "STATUS.md": 250})
            self.assertEqual(ok, [])
            bad = check_docs_and_cli.check_doc_byte_budgets(root, {"AGENTS.md": 50, "STATUS.md": 250})
            self.assertEqual(len(bad), 1, bad)
            self.assertEqual(bad[0]["kind"], "doc_over_budget")
            self.assertEqual(bad[0]["file"], "AGENTS.md")


class CheckDepBudgetTests(unittest.TestCase):
    def test_passes_within_budget_and_fails_on_growth(self):
        lock = (
            'version = 4\n\n'
            '[[package]]\nname = "a"\nversion = "1.0.0"\n\n'
            '[[package]]\nname = "b"\nversion = "1.0.0"\n\n'
            '[[package]]\nname = "b"\nversion = "2.0.0"\n'
        )
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            lp = td / "Cargo.lock"
            bp = td / "baseline.json"
            lp.write_text(lock, encoding="utf-8")
            bp.write_text(json.dumps({"max_crates": 3, "max_duplicate_crates": 1, "max_duplicate_versions": 1}))
            ok = check_dep_budget.check_budget(lp, bp)
            self.assertTrue(ok["ok"], ok)

            # Exceed crate count and duplicate versions
            bp.write_text(json.dumps({"max_crates": 2, "max_duplicate_crates": 0, "max_duplicate_versions": 0}))
            bad = check_dep_budget.check_budget(lp, bp)
            self.assertFalse(bad["ok"])
            self.assertEqual(len(bad["errors"]), 3)

    def test_real_repo_passes_dep_budget(self):
        res = check_dep_budget.check_budget()
        self.assertTrue(res["ok"], res)


class CheckBinarySizeTests(unittest.TestCase):
    def _make_release(self, sizes):
        td = tempfile.TemporaryDirectory()
        root = Path(td.name)
        rel = root / "release"
        rel.mkdir(parents=True)
        for name, nbytes in sizes.items():
            (rel / name).write_bytes(b"\0" * nbytes)
        return td, root

    def _baseline(self, loom_b=50_000_000, loomctl_b=8_000_000):
        return {
            "max_growth_pct": 2.0,
            "max_growth_bytes": 512 * 1024,
            "profile": "release",
            "binaries": {
                "loom": {"bytes": loom_b, "build": "cargo build --release -p loom-app --features tooling"},
                "loomctl": {"bytes": loomctl_b, "build": "cargo build --release -p loomctl"},
            },
        }

    def test_passes_at_baseline_and_below_ceiling(self):
        td, tdir = self._make_release({"loom": 50_000_000 + 500_000, "loomctl": 7_900_000})
        with td:
            res = check_binary_size.check_sizes(self._baseline(), tdir)
            self.assertTrue(res["ok"], res)

    def test_fails_large_binary_over_512kib_even_under_2pct(self):
        # 50 MB * 2% = 1 MB, so +600 KiB is under 2% but over the 512 KiB ceiling.
        td, tdir = self._make_release({"loom": 50_000_000 + 600 * 1024, "loomctl": 8_000_000})
        with td:
            res = check_binary_size.check_sizes(self._baseline(), tdir)
            self.assertFalse(res["ok"])
            loom_row = next(r for r in res["results"] if r["binary"] == "loom")
            self.assertEqual(loom_row["status"], "regressed")
            self.assertIn("512 KiB", loom_row["detail"])

    def test_fails_small_binary_over_2pct_even_under_512kib(self):
        # 8 MB * 2% = 160 KB, so +200 KB is under 512 KiB but over 2%.
        td, tdir = self._make_release({"loom": 50_000_000, "loomctl": 8_000_000 + 200_000})
        with td:
            res = check_binary_size.check_sizes(self._baseline(), tdir)
            self.assertFalse(res["ok"])
            ctl_row = next(r for r in res["results"] if r["binary"] == "loomctl")
            self.assertEqual(ctl_row["status"], "regressed")
            self.assertIn("2.00%", ctl_row["detail"])

    def test_fails_when_binary_missing(self):
        td, tdir = self._make_release({"loom": 50_000_000})
        with td:
            res = check_binary_size.check_sizes(self._baseline(), tdir)
            self.assertFalse(res["ok"])
            ctl_row = next(r for r in res["results"] if r["binary"] == "loomctl")
            self.assertEqual(ctl_row["status"], "missing")

    def test_update_baseline_writes_measured_sizes(self):
        td, tdir = self._make_release({"loom": 1234, "loomctl": 567})
        with td:
            bpath = tdir / "size.baseline.json"
            bpath.write_text(json.dumps(self._baseline()))
            updated = check_binary_size.update_baseline(bpath, self._baseline(), tdir)
            self.assertEqual(updated["binaries"]["loom"]["bytes"], 1234)
            self.assertEqual(updated["binaries"]["loomctl"]["bytes"], 567)
            reloaded = json.loads(bpath.read_text())
            self.assertEqual(reloaded["binaries"]["loom"]["bytes"], 1234)

    def test_repo_size_baseline_schema(self):
        data = json.loads((ROOT / "scripts/size.baseline.json").read_text())
        self.assertEqual(data["max_growth_pct"], 2.0)
        self.assertEqual(data["max_growth_bytes"], 512 * 1024)
        self.assertIn("loom", data["binaries"])
        self.assertIn("loomctl", data["binaries"])
        self.assertGreater(data["binaries"]["loom"]["bytes"], 0)
        self.assertGreater(data["binaries"]["loomctl"]["bytes"], 0)


class CheckMbtCorpusTests(unittest.TestCase):
    def test_evaluate_replay_pass_and_regression(self):
        entry = {"id": "merge-ok", "expect": "pass"}
        ok_row = check_mbt_corpus.evaluate_replay(
            entry,
            {"replays": 2, "identical": True, "staleToken": False, "status": "pass"},
            0,
        )
        self.assertTrue(ok_row["ok"], ok_row)

        reg_row = check_mbt_corpus.evaluate_replay(
            entry,
            {
                "replays": 2,
                "identical": True,
                "staleToken": False,
                "status": "fail",
                "failure": {"kind": {"name": "NoWorkDuringMerge"}},
            },
            1,
        )
        self.assertFalse(reg_row["ok"])
        self.assertEqual(reg_row["status"], "regressed")
        self.assertIn("NoWorkDuringMerge", reg_row["detail"])

    def test_evaluate_replay_rejects_nondeterministic_and_stale(self):
        entry = {"id": "det", "expect": "pass"}
        nd = check_mbt_corpus.evaluate_replay(
            entry,
            {"replays": 2, "identical": False, "staleToken": False, "status": "pass"},
            0,
        )
        self.assertFalse(nd["ok"])
        self.assertEqual(nd["status"], "nondeterministic")

        stale = check_mbt_corpus.evaluate_replay(
            entry,
            {"replays": 2, "identical": True, "staleToken": True, "status": "pass"},
            0,
        )
        self.assertFalse(stale["ok"])
        self.assertEqual(stale["status"], "stale_token")

    def test_evaluate_replay_known_fail_ratchets_on_fix(self):
        entry = {"id": "open-bug", "expect": "known_fail", "invariant": "NoStrandedOutbox"}
        repro = check_mbt_corpus.evaluate_replay(
            entry,
            {
                "replays": 2,
                "identical": True,
                "staleToken": False,
                "status": "fail",
                "failure": {"kind": {"name": "NoStrandedOutbox"}},
            },
            1,
        )
        self.assertTrue(repro["ok"], repro)

        fixed = check_mbt_corpus.evaluate_replay(
            entry,
            {"replays": 2, "identical": True, "staleToken": False, "status": "pass"},
            0,
        )
        self.assertFalse(fixed["ok"])
        self.assertEqual(fixed["status"], "fixed_ratchet")
        self.assertIn("flip `expect`", fixed["detail"])

        wrong = check_mbt_corpus.evaluate_replay(
            entry,
            {
                "replays": 2,
                "identical": True,
                "staleToken": False,
                "status": "fail",
                "failure": {"kind": {"name": "SlotCeiling"}},
            },
            1,
        )
        self.assertFalse(wrong["ok"])
        self.assertEqual(wrong["status"], "wrong_invariant")

    def test_run_corpus_with_fake_tear_handles_spaces_and_git_env(self):
        with tempfile.TemporaryDirectory(prefix="loom test space ") as td:
            root = Path(td)
            fake_host = root / "target" / "debug" / "tear-hub-host"
            fake_agent = root / "target" / "debug" / "fakeagent"
            fake_host.parent.mkdir(parents=True)
            fake_host.write_text("#!/bin/sh\nexit 0\n")
            fake_agent.write_text("#!/bin/sh\nexit 0\n")
            fake_host.chmod(0o755)
            fake_agent.chmod(0o755)

            fake_tear = root / "fake-tear.py"
            fake_tear.write_text(
                "#!/usr/bin/env python3\n"
                "import json, os, sys\n"
                "args = sys.argv[1:]\n"
                "assert '--twice' in args and '--json' in args\n"
                "host = args[args.index('--host') + 1]\n"
                "assert ' ' not in host, f'host had space: {host}'\n"
                "assert os.environ.get('GIT_CONFIG_GLOBAL') == '/dev/null'\n"
                "assert os.environ.get('GIT_CONFIG_NOSYSTEM') == '1'\n"
                "assert os.environ.get('LOOM_FAKEAGENT_BIN')\n"
                "print(json.dumps({'replays': 2, 'identical': True, 'staleToken': False, 'status': 'pass'}))\n"
            )
            fake_tear.chmod(0o755)

            corpus = {
                "entries": [
                    {"id": "tok1", "test": "hub-protocol", "token": "tpbt1_demo", "expect": "pass"},
                ]
            }
            res = check_mbt_corpus.run_corpus(corpus, [sys.executable, str(fake_tear)], fake_host, fake_agent, root=root)
            self.assertTrue(res["ok"], res)
            self.assertEqual(res["count"], 1)

    def test_find_tear_cmd_never_falls_back_to_npx_and_allow_missing_defers(self):
        with tempfile.TemporaryDirectory() as td:
            with mock.patch.dict(os.environ, {}, clear=False), mock.patch.object(check_mbt_corpus.shutil, "which", return_value=None):
                os.environ.pop("LOOM_TEAR_BIN", None)
                self.assertIsNone(check_mbt_corpus.find_tear_cmd(npx_cache_root=td))

            env = dict(os.environ)
            env["HOME"] = td
            env["PATH"] = "/usr/bin:/bin"
            env.pop("LOOM_TEAR_BIN", None)
            proc = subprocess.run(
                [sys.executable, str(ROOT / "scripts/check_mbt_corpus.py"), "--allow-missing-tear", "--no-build"],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, check_mbt_corpus.EXIT_DEFERRED, proc.stdout + proc.stderr)
            self.assertIn("DEFERRED:", proc.stdout)

    def test_evaluate_reachability_passes_and_catches_missing_ops(self):
        def step(op, **reply):
            return {"step": {"op": op}, "reply": {"ok": True, "project_status": "active", **reply}}

        corpus = {"must_reach": ["merge", "resume", "inject_eio"]}
        effective = [
            {"steps": [step("merge", thread_count=1, target_state="Landing")]},
            {"steps": [
                {"step": {"round": [{"op": "pause"}]}, "reply": [{"ok": True, "project_status": "paused", "thread_count": 1}]},
                step("resume", thread_count=1),
            ]},
            {"steps": [step("inject_eio", injected_faults=0), step("advance_clock", injected_faults=1)]},
        ]
        good = check_mbt_corpus.evaluate_reachability(corpus, effective)
        self.assertEqual((good["ok"], good["missing"]), (True, []), good)

        no_effect = [
            # Refused, and a merge that never reached Landing.
            {"steps": [step("merge", ok=False, thread_count=1), step("merge", thread_count=1, target_state="Idle")]},
            # Resume on a project that was never paused, and one with no thread.
            {"steps": [step("resume", thread_count=1), step("pause", project_status="paused"), step("resume", thread_count=0)]},
            # A fault that was armed and never fired.
            {"steps": [step("inject_eio", injected_faults=0)]},
        ]
        bad = check_mbt_corpus.evaluate_reachability(corpus, no_effect)
        self.assertEqual(bad["missing"], ["merge", "resume", "inject_eio"], bad)

    def test_repo_mbt_corpus_schema_and_gate_selection(self):
        corpus = json.loads((ROOT / "fixtures/mbt-corpus.json").read_text())
        self.assertGreaterEqual(len(corpus["entries"]), 1)
        self.assertGreaterEqual(len(corpus.get("must_reach", [])), 5)
        for e in corpus["entries"]:
            self.assertTrue(e["token"].startswith("tpbt1_"), e)
            self.assertIn(e["expect"], ("pass", "known_fail"))
            self.assertIn(e["test"], ("hub-protocol", "hub-protocol-concurrent", "hub-timers-faults"))

        verify_mod = agent_cli._load_verify_module()
        env, _ = agent_cli.resolve_env()
        _scope, ids = agent_cli._select_gate_ids(verify_mod, ["fixtures/mbt-corpus.json"], False, env)
        self.assertIn("M0.build", ids)
        self.assertIn("M0.mbt-corpus", ids)
        _scope2, ids2 = agent_cli._select_gate_ids(verify_mod, ["crates/loom-core/src/hub/mod.rs"], False, env)
        self.assertIn("M0.mbt-corpus", ids2)
        self.assertIn("ALL.loom-core.lib", ids2)
        _scope3, ids3 = agent_cli._select_gate_ids(verify_mod, ["crates/loomctl/src/main.rs"], False, env)
        self.assertIn("ALL.loomctl.cli", ids3)


class TlaSyncTests(unittest.TestCase):
    ENV = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")

    def _git(self, repo, *args):
        return subprocess.run(["git", *args], cwd=str(repo), env=self.ENV, check=True, capture_output=True, text=True).stdout.strip()

    def _write(self, repo, rel, text):
        p = Path(repo) / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")

    def _pin(self, repo, sha, digest):
        self._write(repo, check_tla_sync.SKILL_REL, f"- **Sync commit:** `{sha}`\n- **Sync digest:** `{digest}`\n")
        self._write(repo, check_tla_sync.SPEC_REL, f"(*\n * Sync commit: {sha}\n * Sync digest: {digest}\n *)\n")

    def _make_repo(self):
        d = tempfile.TemporaryDirectory()
        repo = Path(d.name)
        self._git(repo, "init", "-q", "-b", "main")
        for f in check_tla_sync.HUB_PROTOCOL_FILES:
            self._write(repo, f, f"// {f}\n")
        cfg_lines = ["SPECIFICATION Spec"] + [
            f"INVARIANT {inv}"
            for inv in (*check_tla_sync.EXPECTED_HOLDING_INVARIANTS, *check_tla_sync.KNOWN_OPEN_FINDINGS)
            if inv != "NoDeadlock"
        ]
        self._write(repo, check_tla_sync.CFG_REL, "\n".join(cfg_lines) + "\n")
        self._write(repo, check_tla_sync.VIEW_REL, "export const title = 'x';\n")
        self._git(repo, "add", "-A")
        self._git(repo, "commit", "-q", "-m", "base")
        sha = self._git(repo, "rev-parse", "HEAD")
        digest, _ = check_tla_sync.compute_protocol_digest(repo)
        self._pin(repo, sha, digest)
        self._git(repo, "add", "-A")
        self._git(repo, "commit", "-q", "-m", "pin sync commit")
        return d, repo, sha, digest

    def test_known_good_and_known_bad_sync_drift(self):
        d, repo, sha, digest = self._make_repo()
        with d:
            # Known-good: HUB_PROTOCOL_FILES match sync digest & commit.
            good = check_tla_sync.check_sync(repo, strict=True)
            self.assertTrue(good["ok"], good)
            self.assertEqual(good["warnings"], [])
            self.assertEqual(good["sync_commit"], sha)
            self.assertEqual(good["sync_digest"], digest)
            self.assertEqual(good["changed_files"], [])

            # Drift: uncommitted edit warns (ok=True) in default Tier-1 mode, fails closed in --strict mode.
            self._write(repo, "crates/loom-core/src/hub/threads.rs", "// changed\n")
            warn_res = check_tla_sync.check_sync(repo)
            self.assertTrue(warn_res["ok"], warn_res)
            self.assertEqual(warn_res["changed_files"], ["crates/loom-core/src/hub/threads.rs"])
            self.assertEqual(warn_res["warnings"][0]["kind"], "hub_protocol_drift")

            bad = check_tla_sync.check_sync(repo, strict=True)
            self.assertFalse(bad["ok"])
            self.assertEqual(bad["changed_files"], ["crates/loom-core/src/hub/threads.rs"])
            self.assertEqual(bad["issues"][0]["kind"], "hub_protocol_drift")

            # CLI default prints WARN and exits 0; --strict fails closed with exit 1.
            p_warn = subprocess.run([sys.executable, str(ROOT / "scripts/check_tla_sync.py"), "--root", str(repo)], capture_output=True, text=True)
            self.assertEqual(p_warn.returncode, 0, p_warn.stdout + p_warn.stderr)
            self.assertIn("WARN", p_warn.stdout)
            p_strict = subprocess.run([sys.executable, str(ROOT / "scripts/check_tla_sync.py"), "--root", str(repo), "--strict"], capture_output=True, text=True)
            self.assertEqual(p_strict.returncode, 1, p_strict.stdout + p_strict.stderr)

            # Committed edit still warns in default mode and fails under strict=True until Sync digest is updated.
            self._git(repo, "commit", "-q", "-am", "edit hub threads")
            new_sha = self._git(repo, "rev-parse", "HEAD")
            new_digest, _ = check_tla_sync.compute_protocol_digest(repo)
            bad_committed = check_tla_sync.check_sync(repo, strict=True)
            self.assertFalse(bad_committed["ok"])
            self.assertEqual(bad_committed["issues"][0]["kind"], "hub_protocol_drift")

            # Structural mismatch still fails closed even in default non-strict mode.
            self._write(repo, check_tla_sync.SKILL_REL, f"- **Sync commit:** `{new_sha}`\n- **Sync digest:** `{new_digest}`\n")
            mismatch = check_tla_sync.check_sync(repo)
            self.assertFalse(mismatch["ok"])
            kinds = {i["kind"] for i in mismatch["issues"]}
            self.assertIn("sync_commit_mismatch", kinds)
            self.assertIn("sync_digest_mismatch", kinds)

            # Known-good again once both SKILL.md and LoomHubProtocol.tla match new_sha + new_digest.
            self._pin(repo, new_sha, new_digest)
            resynced = check_tla_sync.check_sync(repo, strict=True)
            self.assertTrue(resynced["ok"], resynced)

            # Dropping an invariant from LoomHubProtocol.cfg still fails closed even without --strict.
            self._write(repo, check_tla_sync.CFG_REL, "SPECIFICATION Spec\nINVARIANT TypeOK\n")
            weak_cfg = check_tla_sync.check_sync(repo)
            self.assertFalse(weak_cfg["ok"])
            self.assertTrue(any(i["kind"] == "missing_cfg_invariants" for i in weak_cfg["issues"]), weak_cfg)

    def test_squash_merge_survives_pruned_sync_commit_sha(self):
        # Safeguard #1: a branch pins its own commit SHA + content digest, then is squash-merged
        # onto main so the branch SHA disappears from git history. check_sync must still pass on
        # main and must still catch any subsequent edit to HUB_PROTOCOL_FILES.
        d, repo, _sha, _digest = self._make_repo()
        with d:
            self._git(repo, "switch", "-q", "-c", "feat-hub")
            self._write(repo, "crates/loom-core/src/hub/threads.rs", "// feature change\n")
            self._git(repo, "commit", "-q", "-am", "hub change on branch")
            branch_sha = self._git(repo, "rev-parse", "HEAD")
            feat_digest, _ = check_tla_sync.compute_protocol_digest(repo)
            self._pin(repo, branch_sha, feat_digest)
            self._git(repo, "commit", "-q", "-am", "resync tla on branch")

            self._git(repo, "switch", "-q", "main")
            self._git(repo, "merge", "--squash", "-q", "feat-hub")
            self._git(repo, "commit", "-q", "-m", "squash merge feat-hub")
            self._git(repo, "branch", "-D", "feat-hub")
            self._git(repo, "reflog", "expire", "--expire=now", "--all")
            self._git(repo, "gc", "--prune=now", "-q")

            # Confirm the pinned branch commit SHA is completely gone from git history.
            gone = subprocess.run(
                ["git", "rev-parse", "--verify", f"{branch_sha}^{{commit}}"],
                cwd=str(repo),
                env=self.ENV,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(gone.returncode, 0, "branch_sha should have been pruned")

            # Sync check still passes because the content digest of HUB_PROTOCOL_FILES matches.
            after_squash = check_tla_sync.check_sync(repo, strict=True)
            self.assertTrue(after_squash["ok"], after_squash)

            # A subsequent edit to HUB_PROTOCOL_FILES on main is caught as drift under strict=True and warned by default.
            self._write(repo, "crates/loom-core/src/hub/maint.rs", "// later drift\n")
            drifted_warn = check_tla_sync.check_sync(repo)
            self.assertTrue(drifted_warn["ok"])
            self.assertEqual(drifted_warn["warnings"][0]["kind"], "hub_protocol_drift")
            drifted = check_tla_sync.check_sync(repo, strict=True)
            self.assertFalse(drifted["ok"])
            self.assertEqual(drifted["issues"][0]["kind"], "hub_protocol_drift")

    def test_missing_statechart_runner_fails_closed_unless_explicit_opt_out(self):
        d, repo, _sha, _digest = self._make_repo()
        with d:
            with mock.patch.object(check_tla_sync, "find_statechart_runner", return_value=None):
                # Default: fail closed with clear remediation guidance.
                res_fail = check_tla_sync.run_tlc(root=repo, allow_missing_runner=False)
                self.assertFalse(res_fail["ok"])
                self.assertEqual(res_fail["issues"][0]["kind"], "statechart_runner_not_found")
                self.assertIn("LOOM_STATECHART_BIN", res_fail["issues"][0]["detail"])
                self.assertIn("LOOM_ALLOW_MISSING_TLC=1", res_fail["issues"][0]["detail"])

                # Explicit opt-out when runner is absent: skips visibly.
                res_skip = check_tla_sync.run_tlc(root=repo, allow_missing_runner=True)
                self.assertTrue(res_skip["ok"], res_skip)
                self.assertTrue(res_skip.get("skipped"))
                self.assertEqual(res_skip.get("why"), "statechart_runner_not_found")

            # When a runner IS present, allow_missing_runner=True must NOT mask a TLC failure.
            fake_runner = repo / "fake-statechart.sh"
            fake_runner.write_text("#!/bin/sh\necho 'broken output'\nexit 1\n", encoding="utf-8")
            fake_runner.chmod(0o755)
            res_present = check_tla_sync.run_tlc(root=repo, runner=fake_runner, allow_missing_runner=True)
            self.assertFalse(res_present["ok"])
            self.assertNotEqual(res_present["issues"][0]["kind"], "statechart_runner_not_found")

    def test_evaluate_tlc_report_good_regression_cap_and_ratchet(self):
        holding = ", ".join(check_tla_sync.EXPECTED_HOLDING_INVARIANTS)
        known_breaks = "".join(f"## {name} breaks\n0. x\n\n" for name in check_tla_sync.KNOWN_OPEN_FINDINGS)
        good_md = (
            "# LoomHubProtocol\n\n"
            "TLC reached 1,541 states, more than the chart budget of 500.\n\n"
            f"{known_breaks}"
            f"## Rules that hold\n{holding}\n"
        )
        res = check_tla_sync.evaluate_tlc_report(check_tla_sync.parse_statechart_report(good_md))
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["states"], 1541)

        # Regression: SlotCeiling breaks.
        reg_md = good_md.replace("SlotCeiling, ", "") + "\n## SlotCeiling breaks\n0. x\n"
        reg = check_tla_sync.evaluate_tlc_report(check_tla_sync.parse_statechart_report(reg_md))
        self.assertFalse(reg["ok"])
        kinds = {i["kind"] for i in reg["issues"]}
        self.assertIn("invariant_failed", kinds)
        self.assertIn("unexpected_break", kinds)

        # State cap exceeded + unchecked rule.
        cap_md = good_md.replace("1,541", "105,000") + "\n## Rules not checked\nNoDeadlock\n"
        cap = check_tla_sync.evaluate_tlc_report(check_tla_sync.parse_statechart_report(cap_md))
        self.assertFalse(cap["ok"])
        cap_kinds = {i["kind"] for i in cap["issues"]}
        self.assertIn("state_cap_exceeded", cap_kinds)
        self.assertIn("rules_not_checked", cap_kinds)

        # Ratchet: a known open finding now holds.
        fixed_md = (
            "# LoomHubProtocol\n\n"
            "TLC reached 2,500 states.\n\n"
            "## SyntheticOpenB breaks\n0. x\n\n"
            "## Rules that hold\nTypeOK, SlotCeiling, SyntheticOpenA\n"
        )
        fixed = check_tla_sync.evaluate_tlc_report(
            check_tla_sync.parse_statechart_report(fixed_md),
            expected_holding=("TypeOK", "SlotCeiling"),
            known_open=("SyntheticOpenA", "SyntheticOpenB"),
        )
        self.assertFalse(fixed["ok"])
        self.assertEqual(fixed["issues"][0]["kind"], "stale_known_finding")

    def test_gate_tla_triggers_only_on_hub_protocol_and_spec_files(self):
        self.assertEqual(set(check_tla_sync.HUB_PROTOCOL_FILES), set(agent_cli.HUB_PROTOCOL_FILES))
        self.assertEqual(agent_cli._tla_trigger_files(["crates/loom-app/src/main.rs", "README.md"]), [])
        self.assertEqual(
            agent_cli._tla_trigger_files([
                "crates/loom-core/src/hub/threads.rs",
                "crates/loom-core/src/hub/checkpoints.rs",
                "crates/loom-core/src/hub/pr.rs",
                "crates/loom-app/src/main.rs",
                ".claude/skills/verify-hub-protocol/spec/LoomHubProtocol.cfg",
            ]),
            [
                ".claude/skills/verify-hub-protocol/spec/LoomHubProtocol.cfg",
                "crates/loom-core/src/hub/checkpoints.rs",
                "crates/loom-core/src/hub/pr.rs",
                "crates/loom-core/src/hub/threads.rs",
            ],
        )

    def test_real_repo_passes_tla_sync(self):
        res = check_tla_sync.check_sync(ROOT)
        self.assertTrue(res["ok"], res)


class CheckSurfaceBudgetTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_passes_within_ceilings_and_catches_every_budget_overflow(self):
        limits = {
            "max_command_variants": 2,
            "max_config_fields": 2,
            "max_project_settings_tabs": 4,
            "max_loom_settings_tabs": 3,
            "max_crate_loc": {"loom-core": 25, "loom-app": 25},
        }
        good_files = {
            "crates/loom-core/src/hub/mod.rs": (
                "pub enum Command {\n"
                "    Refresh,\n"
                "    OpenProject { slug: String },\n"
                "}\n"
            ),
            "crates/loom-core/src/model.rs": (
                "pub struct Config {\n"
                "    pub pi_bin: Option<String>,\n"
                "    pub keep_awake: bool,\n"
                "}\n"
                "#[cfg(test)]\nmod tests {\n" + "// test line\n" * 40 + "}\n"
            ),
            "crates/loom-core/src/tests.rs": "// excluded test file\n" * 50,
            "crates/loom-app/src/state.rs": (
                "pub const SETTINGS_TABS: [(SettingsTab, &str); 4] = [\n"
                "    (SettingsTab::General, \"General\"),\n"
                "    (SettingsTab::Workflow, \"Workflow\"),\n"
                "    (SettingsTab::Environment, \"Environment\"),\n"
                "    (SettingsTab::Manage, \"Manage\"),\n"
                "];\n"
                "pub const LOOM_TABS: [(LoomTab, &str); 3] = [\n"
                "    (LoomTab::General, \"General\"),\n"
                "    (LoomTab::Agents, \"Agents\"),\n"
                "    (LoomTab::Advanced, \"Advanced\"),\n"
                "];\n"
            ),
        }
        d, root = self._make_tree(good_files)
        with d:
            ok = check_surface_budget.check_budget(root, limits=limits)
            self.assertTrue(ok["ok"], ok)
            self.assertEqual(ok["metrics"]["command_variants"], 2)
            self.assertEqual(ok["metrics"]["config_fields"], 2)
            self.assertEqual(ok["metrics"]["project_settings_tabs"], 4)
            self.assertEqual(ok["metrics"]["loom_settings_tabs"], 3)

            # Overflow every budget dimension + add an unlisted crate.
            (root / "crates/loom-core/src/hub/mod.rs").write_text(
                "pub enum Command {\n    Refresh,\n    OpenProject { slug: String },\n    ExtraSlop,\n}\n"
            )
            (root / "crates/loom-core/src/model.rs").write_text(
                "pub struct Config {\n    pub a: bool,\n    pub b: bool,\n    pub c: bool,\n}\n"
                + "pub fn pad() {}\n" * 30
            )
            (root / "crates/loom-app/src/state.rs").write_text(
                "pub const SETTINGS_TABS: [(SettingsTab, &str); 5] = [\n"
                "    (SettingsTab::General, \"G\"), (SettingsTab::Workflow, \"W\"),\n"
                "    (SettingsTab::Environment, \"E\"), (SettingsTab::Manage, \"M\"),\n"
                "    (SettingsTab::Slop, \"S\"),\n"
                "];\n"
                "pub const LOOM_TABS: [(LoomTab, &str); 4] = [\n"
                "    (LoomTab::General, \"G\"), (LoomTab::Agents, \"A\"),\n"
                "    (LoomTab::Advanced, \"V\"), (LoomTab::Slop, \"S\"),\n"
                "];\n"
            )
            (root / "crates/loom-slop/src").mkdir(parents=True)
            (root / "crates/loom-slop/src/lib.rs").write_text("pub fn x() {}\n")

            bad = check_surface_budget.check_budget(root, limits=limits)
            self.assertFalse(bad["ok"])
            joined = "\n".join(bad["errors"])
            self.assertIn("Command enum variants", joined)
            self.assertIn("Config struct fields", joined)
            self.assertIn("Project Settings tabs", joined)
            self.assertIn("Loom Settings tabs", joined)
            self.assertIn("crate `loom-core` prod LOC", joined)
            self.assertIn("crate `loom-slop`", joined)

    def test_real_repo_passes_surface_budget(self):
        res = check_surface_budget.check_budget(ROOT)
        self.assertTrue(res["ok"], res)

    def test_a_ceiling_with_no_crate_behind_it_fails_closed(self):
        limits = {"max_command_variants": 9, "max_config_fields": 9, "max_project_settings_tabs": 9, "max_loom_settings_tabs": 9, "max_crate_loc": {"loom-core": 100, "loom-app": 100, "loom-gone": 100}}
        files = {
            "crates/loom-core/src/hub/mod.rs": "pub enum Command {\n    Refresh,\n}\n",
            "crates/loom-core/src/model.rs": "pub struct Config {\n    pub a: bool,\n}\n",
            "crates/loom-app/src/state.rs": "pub const SETTINGS_TABS: [(SettingsTab, &str); 1] = [\n    (SettingsTab::General, \"G\"),\n];\npub const LOOM_TABS: [(LoomTab, &str); 1] = [\n    (LoomTab::General, \"G\"),\n];\n",
        }
        d, root = self._make_tree(files)
        with d:
            bad = check_surface_budget.check_budget(root, limits=limits)
            self.assertFalse(bad["ok"])
            self.assertTrue(any("`loom-gone` has a ceiling but 0 production lines" in e for e in bad["errors"]), bad["errors"])
            # Known good: the same tree with the missing crate's ceiling removed passes.
            limits["max_crate_loc"].pop("loom-gone")
            good = check_surface_budget.check_budget(root, limits=limits)
            self.assertTrue(good["ok"], good)
            # A crate whose sources are all test code measures 0 lines and also fails.
            (root / "crates/loom-core/src/model.rs").write_text("#[cfg(test)]\nmod tests {}\n")
            self.assertFalse(check_surface_budget.check_budget(root, limits=limits)["ok"])


class StandaloneScriptZeroScanTests(unittest.TestCase):
    """The module-level check scripts find their folder from `__file__`, so each runs from a copy
    in a throwaway tree: known good with files to scan, known bad with the folder moved."""

    CASES = {
        "check_no_glyph_visuals.py": {"crates/loom-app/src/a.rs": "pub fn a() {}\n"},
        "check_tooltips.py": {"crates/loom-app/src/theme.rs": "pub fn t() {}\n", "crates/loom-app/src/a.rs": "pub fn a() {}\n"},
        "check_truncation.py": {"crates/loom-app/src/trunc.rs": "pub fn t() {}\n", "crates/loom-app/src/a.rs": "pub fn a() {}\n"},
        "check_state_names.py": {"crates/loom-app/src/a.rs": "pub fn a() {}\n", "crates/loom-core/src/coordinator/prompt.rs": "pub fn p() {}\n"},
    }

    def _run(self, script, files):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "scripts").mkdir()
            shutil.copy(ROOT / "scripts" / script, root / "scripts" / script)
            for rel, content in files.items():
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(content)
            return subprocess.run([sys.executable, str(root / "scripts" / script)], capture_output=True, text=True)

    def test_each_script_passes_with_files_and_fails_with_none(self):
        for script, files in self.CASES.items():
            good = self._run(script, files)
            self.assertEqual(good.returncode, 0, (script, good.stdout, good.stderr))
            bad = self._run(script, {"README.md": "the crates folder moved\n"})
            self.assertEqual(bad.returncode, 1, (script, bad.stdout, bad.stderr))
            self.assertIn("scanned 0", bad.stdout + bad.stderr, script)
        # State names also needs the coordinator prompt: with the app files but no prompt it fails.
        no_prompt = self._run("check_state_names.py", {"crates/loom-app/src/a.rs": "pub fn a() {}\n", "crates/loom-core/src/lib.rs": "pub fn l() {}\n"})
        self.assertEqual(no_prompt.returncode, 1, no_prompt.stdout)


class IngestRuneTests(unittest.TestCase):
    ENV = dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")

    def test_a_branch_resolves_to_its_newest_fetched_commit(self):
        with tempfile.TemporaryDirectory() as td:
            up, cache = Path(td) / "up", Path(td) / "cache.git"

            def commit(branch):
                subprocess.run(["git", "checkout", "-q", "-B", branch], cwd=up, env=self.ENV, check=True)
                subprocess.run(["git", "commit", "-q", "--allow-empty", "-m", "next"], cwd=up, env=self.ENV, check=True)
                return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=up, env=self.ENV, text=True).strip()

            up.mkdir()
            subprocess.run(["git", "init", "-q", "-b", "dev"], cwd=up, env=self.ENV, check=True)
            first = commit("dev")
            commit("topic")
            with mock.patch.object(ingest_rune, "find_cargo_rune_dbs", return_value=[]):
                ingest_rune.ensure_rune_repo(str(up), cache, self.ENV, False, ["dev"])
                topic = commit("topic")
                subprocess.run(["git", "checkout", "-q", "dev"], cwd=up, env=self.ENV, check=True)
                dev = commit("dev")
                repo = ingest_rune.ensure_rune_repo(str(up), cache, self.ENV, False, ["dev", "topic", first])
            self.assertEqual([ingest_rune.git_rev_parse(repo, r) for r in ("dev", "topic", first)], [dev, topic, first])

    def test_verify_renders_scenes_with_functions_that_verify_has(self):
        done = subprocess.CompletedProcess([], 0, "ok", "")
        with tempfile.TemporaryDirectory() as td, mock.patch.object(ingest_rune.subprocess, "run", return_value=done), \
                mock.patch.object(ingest_rune, "load_env", return_value={}), \
                mock.patch.object(ingest_rune, "resolve_paths", return_value=(None, Path(td), None)), \
                contextlib.redirect_stdout(io.StringIO()):
            args = argparse.Namespace(out=td, only=r"^M0\.snap$", skip_tests=True, app_only=True, release=False, skip_scenes=False)
            ingest_rune.cmd_verify(args)
            rows = {r["id"]: r for r in json.loads((Path(td) / "verify-rune.json").read_text())["results"]}
        # Nothing was rendered here, so the scene fails for its missing files, not for a missing function.
        self.assertEqual(rows["M0.snap"]["status"], "FAIL")
        self.assertIn("missing PNG", rows["M0.snap"]["detail"])

    def test_parse_git_log_records_preserves_subjects_with_cr_and_tabs(self):
        raw = (
            "1111111111111111111111111111111111111111\x1f1111111\x1ffix(kit): handle\rcarriage\treturn\x1e\n"
            "2222222222222222222222222222222222222222\x1f2222222\x1fchore: second commit\x1e\n"
        )
        rows = ingest_rune.parse_git_log_records(raw)
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[0][0], "1111111111111111111111111111111111111111")
        self.assertEqual(rows[0][1], "1111111")
        self.assertEqual(rows[0][2], "fix(kit): handle carriage\treturn")
        self.assertEqual(rows[1][2], "chore: second commit")

    def test_real_git_commit_with_raw_cr_in_subject_never_splits_rows(self):
        with tempfile.TemporaryDirectory() as td:
            repo = Path(td)
            subprocess.run(["git", "init", "-q", "-b", "dev"], cwd=repo, env=self.ENV, check=True)
            (repo / "a.txt").write_text("base\n")
            subprocess.run(["git", "add", "a.txt"], cwd=repo, env=self.ENV, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=repo, env=self.ENV, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, env=self.ENV, text=True).strip()

            # Write a commit whose raw subject contains an embedded CR byte via commit-tree.
            (repo / "a.txt").write_text("next\n")
            subprocess.run(["git", "add", "a.txt"], cwd=repo, env=self.ENV, check=True)
            tree_sha = subprocess.check_output(["git", "write-tree"], cwd=repo, env=self.ENV, text=True).strip()
            cr_sha = subprocess.check_output(
                ["git", "commit-tree", tree_sha, "-p", base_sha],
                input=b"feat(rune): first part\rsecond part\n",
                cwd=repo,
                env=self.ENV,
            ).decode().strip()

            log_raw = subprocess.check_output(
                ["git", "-C", str(repo), "log", "--format=%H%x1f%h%x1f%s%x1e", f"{base_sha}..{cr_sha}"],
                env=self.ENV,
            ).decode("utf-8", errors="replace")
            rows = ingest_rune.parse_git_log_records(log_raw)
            self.assertEqual(len(rows), 1, rows)
            self.assertEqual(rows[0][0], cr_sha)
            self.assertEqual(rows[0][2], "feat(rune): first part second part")


class GateFastFailAndCacheTest(unittest.TestCase):
    def test_cmd_gate_fast_fails_on_static_failure(self):
        prev_ok = agent_cli.OK
        agent_cli.OK = True
        try:
            ns = argparse.Namespace(
                jobs=None,
                base=None,
                rebase=False,
                only=None,
                failed=False,
                scenes_only=False,
                changed=False,
                milestone="all",
                timeout=60,
                no_cache=False,
                json=True,
            )
            emitted = []
            slot_mock = mock.Mock()
            sh_mock = mock.Mock()
            with mock.patch.object(agent_cli, "resolve_env", return_value=({}, {"ok": True})), \
                 mock.patch.object(agent_cli, "run_static_checks", return_value=[{"check": "hygiene", "ok": False, "summary": "bad file"}]), \
                 mock.patch.object(agent_cli, "ensure_gate_slot", slot_mock), \
                 mock.patch.object(agent_cli, "sh", sh_mock), \
                 mock.patch.object(agent_cli, "emit", side_effect=lambda a, data: emitted.append((a, data))):
                agent_cli._cmd_gate(ns)
            self.assertEqual(len(emitted), 1)
            _, data = emitted[0]
            self.assertIs(data["ok"], False)
            self.assertEqual(data["scope"], "static")
            self.assertEqual(data["static_failed"], 1)
            self.assertEqual(data["failed_ids"], ["static:hygiene"])
            slot_mock.assert_not_called()
            sh_mock.assert_not_called()
        finally:
            agent_cli.OK = prev_ok

    def test_cmd_gate_returns_cached_pass_without_running_verify(self):
        prev_ok = agent_cli.OK
        agent_cli.OK = True
        try:
            ns = argparse.Namespace(
                jobs=None,
                base=None,
                rebase=False,
                only=None,
                failed=False,
                scenes_only=False,
                changed=False,
                milestone="all",
                timeout=60,
                no_cache=False,
                json=True,
            )
            emitted = []
            slot_mock = mock.Mock()
            sh_mock = mock.Mock()
            with mock.patch.object(agent_cli, "resolve_env", return_value=({}, {"ok": True})), \
                 mock.patch.object(agent_cli, "run_static_checks", return_value=[{"check": "hygiene", "ok": True, "summary": "ok"}]), \
                 mock.patch.object(agent_cli, "_load_verify_module"), \
                 mock.patch.object(agent_cli, "_gate_cache_hit", return_value={"at": "2026-12-18T00:00:00Z", "code_patch_id": "abc", "scope": "all"}), \
                 mock.patch.object(agent_cli, "_read_shared", return_value={}), \
                 mock.patch.object(agent_cli, "ensure_gate_slot", slot_mock), \
                 mock.patch.object(agent_cli, "sh", sh_mock), \
                 mock.patch.object(agent_cli, "emit", side_effect=lambda a, data: emitted.append((a, data))):
                agent_cli._cmd_gate(ns)
            self.assertEqual(len(emitted), 1)
            _, data = emitted[0]
            self.assertIs(data["ok"], True)
            self.assertIs(data["cached"], True)
            self.assertEqual(data["scope"], "all")
            slot_mock.assert_not_called()
            sh_mock.assert_not_called()
        finally:
            agent_cli.OK = prev_ok

    def test_a_milestone_gate_never_records_a_full_pass(self):
        for milestone, recorded in (("m0", False), ("all", True)):
            ns = argparse.Namespace(jobs=None, base=None, rebase=False, only=None, failed=False, scenes_only=False,
                                    changed=False, milestone=milestone, timeout=60, no_cache=True, json=True)
            emitted, prev_ok = [], agent_cli.OK
            agent_cli.OK = True
            try:
                with mock.patch.object(agent_cli, "resolve_env", return_value=({}, {"ok": True})), \
                     mock.patch.object(agent_cli, "run_static_checks", return_value=[]), \
                     mock.patch.object(agent_cli, "_load_verify_module"), \
                     mock.patch.object(agent_cli, "ensure_gate_slot"), \
                     mock.patch.object(agent_cli, "_tla_trigger_files", return_value=[]), \
                     mock.patch.object(agent_cli, "_gate_tla_candidates", return_value=[]), \
                     mock.patch.object(agent_cli, "_tree_dirty", return_value=False), \
                     mock.patch.object(agent_cli, "_shared_pass_start", return_value=(Path("tree.json"), "stamp")), \
                     mock.patch.object(agent_cli, "sh", return_value=(0, "PASS M0.build ok", "")), \
                     mock.patch.object(agent_cli, "_record_pass", return_value=None) as own, \
                     mock.patch.object(agent_cli, "_record_shared_pass") as shared, \
                     mock.patch.object(agent_cli, "emit", side_effect=lambda a, data: emitted.append(data)):
                    agent_cli._cmd_gate(ns)
            finally:
                agent_cli.OK = prev_ok
            self.assertIs(emitted[0]["ok"], True, emitted)
            self.assertEqual(own.called, recorded, milestone)
            self.assertEqual(shared.call_args.args[1], (Path("tree.json"), "stamp") if recorded else None, milestone)

    def test_a_failure_in_another_checkout_or_a_skipped_model_check_voids_a_local_pass(self):
        ns = argparse.Namespace(jobs=None, base=None, rebase=False, only=None, failed=False, scenes_only=False,
                                changed=False, milestone="all", timeout=60, no_cache=False, json=True)
        for shared, tlc, cached, recorded in (({}, "ok", True, False), ({"scope": "failed"}, "ok", False, True), ({"scope": "failed"}, "skipped", False, False)):
            emitted, prev_ok = [], agent_cli.OK
            agent_cli.OK = True
            try:
                with mock.patch.object(agent_cli, "resolve_env", return_value=({}, {"ok": True})), \
                     mock.patch.object(agent_cli, "run_static_checks", return_value=[]), \
                     mock.patch.object(agent_cli, "_load_verify_module"), \
                     mock.patch.object(agent_cli, "ensure_gate_slot"), \
                     mock.patch.object(agent_cli, "_gate_tla_candidates", return_value=["crates/loom-core/src/hub/mod.rs"]), \
                     mock.patch.object(agent_cli, "_gate_cache_hit", return_value={"scope": "all", "at": "now"}), \
                     mock.patch.object(agent_cli, "_read_shared", return_value=shared), \
                     mock.patch.object(agent_cli, "_tree_dirty", return_value=False), \
                     mock.patch.object(agent_cli, "_shared_pass_path", return_value=Path("tree.json")), \
                     mock.patch.object(agent_cli, "_shared_pass_start", return_value=None), \
                     mock.patch.object(agent_cli, "sh", side_effect=lambda args, **kw: (0, f"tla_tlc: {tlc} (x)" if "--run-tlc" in args else "PASS M0.build ok", "")), \
                     mock.patch.object(agent_cli, "_record_pass", return_value=None) as own, \
                     mock.patch.object(agent_cli, "emit", side_effect=lambda a, data: emitted.append(data)):
                    agent_cli._cmd_gate(ns)
            finally:
                agent_cli.OK = prev_ok
            self.assertEqual((emitted[0]["ok"], bool(emitted[0].get("cached")), own.called), (True, cached, recorded), (shared, tlc))

    def test_a_failed_full_gate_forgets_older_passes(self):
        for row, ok in (("PASS M0.build ok", True), ("FAIL M0.build broken", False)):
            ns = argparse.Namespace(jobs=None, base=None, rebase=False, only=None, failed=False, scenes_only=False,
                                    changed=False, milestone="all", timeout=60, no_cache=True, json=True)
            emitted, prev_ok = [], agent_cli.OK
            agent_cli.OK = True
            try:
                with mock.patch.object(agent_cli, "resolve_env", return_value=({}, {"ok": True})), \
                     mock.patch.object(agent_cli, "run_static_checks", return_value=[]), \
                     mock.patch.object(agent_cli, "_load_verify_module"), \
                     mock.patch.object(agent_cli, "ensure_gate_slot"), \
                     mock.patch.object(agent_cli, "_gate_tla_candidates", return_value=[]), \
                     mock.patch.object(agent_cli, "_shared_pass_start", return_value=(Path("tree.json"), "stamp")), \
                     mock.patch.object(agent_cli, "sh", return_value=(0 if ok else 1, row, "")), \
                     mock.patch.object(agent_cli, "_record_pass", return_value=None), \
                     mock.patch.object(agent_cli, "_record_shared_pass"), \
                     mock.patch.object(agent_cli, "_forget_passes") as forget, \
                     mock.patch.object(agent_cli, "emit", side_effect=lambda a, data: emitted.append(data)):
                    agent_cli._cmd_gate(ns)
            finally:
                agent_cli.OK = prev_ok
            self.assertIs(emitted[0]["ok"], ok, emitted)
            self.assertEqual(forget.called, not ok, row)

    def test_full_pass_is_shared_between_checkouts_of_the_same_tree(self):
        with tempfile.TemporaryDirectory() as td:
            def git(cwd, *args):
                subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *args],
                               cwd=cwd, check=True, capture_output=True, env=dict(os.environ, GIT_CONFIG_GLOBAL="/dev/null"))
            one, two, locks = Path(td, "one"), Path(td, "two"), Path(td, "locks")
            one.mkdir()
            locks.mkdir()
            git(one, "init", "-q")
            (one / "a.txt").write_text("a\n")
            git(one, "add", "-A")
            git(one, "commit", "-qm", "a")
            git(td, "clone", "-q", str(one), str(two))
            # The same files under another commit id, as after a squash merge.
            git(two, "commit", "-q", "--amend", "-m", "squashed")
            rustc = ["rustc 1.0"]
            real_sh = agent_cli.sh

            def fake_sh(args, cwd=None, **kw):
                if args[0] == "rustc":
                    return 0, rustc[0], ""
                return real_sh(args, cwd=cwd or agent_cli.ROOT, **kw)

            def hit(root, *model):
                with mock.patch.object(agent_cli, "ROOT", root):
                    return agent_cli._shared_pass_hit({}, *model)

            with mock.patch.object(agent_cli, "gate_lock_dir", return_value=locks), \
                 mock.patch.object(agent_cli, "sh", side_effect=fake_sh), \
                 mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop("LOOM_GATE_NO_CACHE", None)
                self.assertIsNone(hit(two))
                with mock.patch.object(agent_cli, "ROOT", one):
                    started = agent_cli._shared_pass_start({})
                    agent_cli._record_shared_pass({}, None)
                    agent_cli._record_shared_pass({}, (locks / "another-tree.json", started[1]))
                    self.assertIsNone(hit(two), "a tree that moved during the gate must not record")
                    # An edit that is put back before the gate ends: the checks may have read it.
                    (one / "a.txt").write_text("temporary\n")
                    (one / "a.txt").write_text("a\n")
                    agent_cli._record_shared_pass({}, started)
                    self.assertIsNone(hit(two), "a file written during the gate must not record")
                    started = agent_cli._shared_pass_start({})
                    agent_cli._record_shared_pass({}, started)
                self.assertEqual(hit(two)["checkout"], "one")
                self.assertIsNone(hit(two, True), "that gate did not run the model check")
                with mock.patch.object(agent_cli, "ROOT", one):
                    agent_cli._record_shared_pass({}, started, True)
                self.assertEqual(hit(two, True)["checkout"], "one")
                folder = started[0].parent
                folder.chmod(0o777)
                self.assertIsNone(hit(two), "a folder that others can write is not trusted")
                folder.chmod(0o700)
                with mock.patch.object(agent_cli, "PASS_RECORD", Path(td, "pass.json")):
                    agent_cli.PASS_RECORD.write_text("{}")
                    agent_cli._forget_passes(started)
                    self.assertFalse(agent_cli.PASS_RECORD.exists())
                self.assertIsNone(hit(two), "a failed gate takes the old pass away")
                with mock.patch.object(agent_cli, "ROOT", two):
                    self.assertEqual(agent_cli._read_shared({})["scope"], "failed", "other checkouts see the failure")
                with mock.patch.object(agent_cli, "ROOT", one):
                    agent_cli._record_shared_pass({}, started)
                rustc[0] = "rustc 2.0"
                self.assertIsNone(hit(two), "another compiler must run the gate again")
                rustc[0] = "rustc 1.0"
                with mock.patch.dict(os.environ, {"LOOM_GATE_NO_CACHE": "1"}):
                    self.assertIsNone(hit(two))
                (two / "a.txt").write_text("changed\n")
                self.assertIsNone(hit(two), "an uncommitted change must run the gate")
                with mock.patch.object(agent_cli, "ROOT", two):
                    self.assertIsNone(agent_cli._shared_pass_start({}))
                    agent_cli._record_shared_pass({}, (agent_cli._shared_pass_path({}), agent_cli._tree_stamp()))
                git(two, "commit", "-qam", "b")
                self.assertIsNone(hit(two), "a dirty checkout must not record a pass")

    def test_gate_cache_misses_when_base_moved(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            pass_file = Path(td) / "pass.json"
            pass_file.write_text(json.dumps({"scope": "all", "base": "oldbase", "head": "oldhead", "code_patch_id": "pid1"}))
            with mock.patch.object(agent_cli, "PASS_RECORD", pass_file), \
                 mock.patch.dict(os.environ, {}, clear=False), \
                 mock.patch.object(agent_cli, "sh", return_value=(0, "", "")), \
                 mock.patch.object(agent_cli, "_git_lines", return_value=["newbase"]), \
                 mock.patch.object(agent_cli, "_code_patch_id", return_value="pid1"):
                os.environ.pop("LOOM_GATE_NO_CACHE", None)
                self.assertIsNone(agent_cli._gate_cache_hit("origin/main"))

    def test_gate_cache_misses_when_tla_spec_changed(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            pass_file = Path(td) / "pass.json"
            pass_file.write_text(json.dumps({"scope": "all", "base": "samebase", "head": "oldhead", "code_patch_id": "pid1"}))
            with mock.patch.object(agent_cli, "PASS_RECORD", pass_file), \
                 mock.patch.dict(os.environ, {}, clear=False), \
                 mock.patch.object(agent_cli, "sh", return_value=(0, "", "")), \
                 mock.patch.object(agent_cli, "_git_lines", side_effect=[["samebase"], [".claude/skills/verify-hub-protocol/spec/LoomHubProtocol.tla"]]), \
                 mock.patch.object(agent_cli, "_code_patch_id", return_value="pid1"):
                os.environ.pop("LOOM_GATE_NO_CACHE", None)
                self.assertIsNone(agent_cli._gate_cache_hit("origin/main"))


class BlazeIntegrationTests(unittest.TestCase):
    def test_parse_blaze_check_output_separates_known_gaps_and_fails_closed_on_loom_errors(self):
        known_good = [
            "note: MacroModule(843947b7e1bc): tear-pbt-macros 0.1.0: no module",
            "note: Script(0b17b26065f7): the build script of rune-paint 0.0.1 failed: Path(\"named /rune-render/src/shaders, outside /package and OUT_DIR\")",
            "note: 4084 bodies not checked because objc2_app_kit has no names record (CrateScope failed)",
            "9hnc4  error[macro-call-failed]  crates/loom-core/tests/pbt_pure.rs:50:24  the derive call of `Arbitrary` failed: MacroModule lookup",
            "enjfw  warning[include-outside-package]  crates/loom-engine/src/pi.rs:2724:5  outside package",
            "1 error, 1 warning: blaze check",
        ]
        res = agent_cli._parse_blaze_check_output(known_good, rc=1)
        self.assertEqual(res["loom_errors"], [])
        self.assertEqual(res["runner_errors"], [])
        self.assertEqual(len(res["loom_warnings"]), 1)
        self.assertEqual(res["known_gaps"], ["objc2_app_kit", "rune-paint", "tear-pbt-macros"])

        # A real type error in Loom code (even alongside known gaps) must fail closed.
        known_bad = known_good + [
            "zd8q9  error[types]  crates/loom-core/src/readiness.rs:62:23  found `&str`, expected `usize` (E0308 Mismatch)",
        ]
        bad_res = agent_cli._parse_blaze_check_output(known_bad, rc=1)
        self.assertEqual(len(bad_res["loom_errors"]), 1)
        self.assertIn("readiness.rs:62:23", bad_res["loom_errors"][0])

        # A real type error inside pbt_pure.rs itself (not tear-pbt-macros) must also fail closed.
        pbt_type_err = [
            "ab12c  error[types]  crates/loom-core/tests/pbt_pure.rs:99:5  found `u32`, expected `bool`",
            "1 error: blaze check",
        ]
        pbt_res = agent_cli._parse_blaze_check_output(pbt_type_err, rc=1)
        self.assertEqual(len(pbt_res["loom_errors"]), 1)

        # A crash or non-zero exit without a summary (e.g. SIGILL) must fail closed.
        crash_res = agent_cli._parse_blaze_check_output([], rc=132)
        self.assertEqual(len(crash_res["runner_errors"]), 1)

    def test_check_blaze_pkgs_rejects_cargo_only_crates_with_fix(self):
        why, fix = agent_cli._check_blaze_pkgs(["loom-app"], "./bin/agent-cli build --check")
        self.assertEqual(why, "blaze_unsupported_pkg:loom-app")
        self.assertIn("./bin/agent-cli build --check -p loom-app", fix)
        self.assertEqual(agent_cli._check_blaze_pkgs(["loom-core", "loomctl"], "./bin/agent-cli test"), (None, None))

    def test_blaze_sh_probes_reject_sigill_and_deadlocking_versions_and_prefer_unified(self):
        with tempfile.TemporaryDirectory() as td:
            home = Path(td) / "blaze_home"
            comp_dir = home / "loom" / "compiler" / "bin"
            qry_dir = home / "loom" / "query" / "bin"
            uni_dir = home / "bin"
            for d in (comp_dir, qry_dir, uni_dir):
                d.mkdir(parents=True)

            def make_stub(path, body):
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)

            # Bad unified binary (simulates v0.20261203.1 SIGILL on Apple M1-M4).
            make_stub(uni_dir / "blaze", "exit 132")
            # Working pinned compiler (0.20261127.1) and query (0.20261202.1) pair.
            make_stub(comp_dir / "blaze", 'echo "blaze 0.20261127.1 (nightly-2026-10-27)"')
            make_stub(qry_dir / "blaze", 'if [ "$1" = "query" ]; then exit 0; fi; echo "blaze 0.20261202.1 (src-test)"')

            base_env = {"PATH": "/usr/bin:/bin", "HOME": td, "BLAZE_HOME": str(home)}
            p = subprocess.run(["/bin/bash", str(ROOT / "scripts/blaze.sh"), "status"], cwd=ROOT, env=base_env, capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, p.stderr)
            kv = dict(l.split("=", 1) for l in p.stdout.splitlines() if "=" in l)
            self.assertEqual(kv["compiler_bin"], str(comp_dir / "blaze"))
            self.assertEqual(kv["query_bin"], str(qry_dir / "blaze"))
            self.assertEqual(kv["unified"], "false")

            # Once a future unified binary passes both compiler and query probes, it takes over both roles.
            make_stub(uni_dir / "blaze", 'if [ "$1" = "query" ]; then exit 0; fi; echo "blaze 0.20261225.0 (src-fixed)"')
            p2 = subprocess.run(["/bin/bash", str(ROOT / "scripts/blaze.sh"), "status"], cwd=ROOT, env=base_env, capture_output=True, text=True)
            self.assertEqual(p2.returncode, 0, p2.stderr)
            kv2 = dict(l.split("=", 1) for l in p2.stdout.splitlines() if "=" in l)
            self.assertEqual(kv2["compiler_bin"], str(uni_dir / "blaze"))
            self.assertEqual(kv2["query_bin"], str(uni_dir / "blaze"))
            self.assertEqual(kv2["unified"], "true")


class AuditHygieneAndDocsTests(unittest.TestCase):
    def _make_tree(self, files):
        d = tempfile.TemporaryDirectory()
        root = Path(d.name)
        for rel, content in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")
        return d, root

    def test_personal_identifier_flags_the_runners_home_path(self):
        d, root = self._make_tree({
            "crates/foo.rs": f'const P: &str = "{Path.home()}/foo";\n',
        })
        with d:
            issues = check_repo_hygiene.scan_repo(root)
            flagged = [it for it in issues if it["rule"] == "personal_identifier"]
            self.assertEqual(len(flagged), 1, issues)
            (root / "crates/foo.rs").write_text(
                'const P: &str = "/Users/you/foo";\n',
                encoding="utf-8",
            )
            issues2 = check_repo_hygiene.scan_repo(root)
            self.assertEqual([it for it in issues2 if it["rule"] == "personal_identifier"], [])

    def test_loomctl_doc_commands_and_doc_links(self):
        d, root = self._make_tree({
            "crates/loomctl/src/main.rs": 'const CMDS: &[(&str, &str, fn())] = &[("doctor", "probe", run)];\n',
            "docs/install.md": "Run `loomctl background off` and see [missing](missing.md).\n",
        })
        with d:
            cmd_issues = check_docs_and_cli.check_loomctl_doc_commands(root)
            self.assertTrue(any("background" in str(it) for it in cmd_issues), cmd_issues)
            link_issues = check_docs_and_cli.check_root_readme_links(root)
            self.assertTrue(any(it.get("kind") == "doc_broken_link" for it in link_issues), link_issues)


class GenPrototypeTokensTests(unittest.TestCase):
    def test_generated_css_matches_design_md_and_detects_drift(self):
        gen = load_module("gen_prototype_tokens", ROOT / "scripts/gen_prototype_tokens.py")
        design_text = (ROOT / "DESIGN.md").read_text(encoding="utf-8")
        css_text = (ROOT / "docs/prototypes/loom-tokens.css").read_text(encoding="utf-8")
        self.assertEqual(css_text, gen.render_css(design_text))
        self.assertIn("--loom-bg-page: #f7f5f0;", css_text)
        self.assertIn("--loom-bg-page: #1a191d;", css_text)
        self.assertIn("--loom-accent: #2c45dc;", css_text)
        self.assertIn("--loom-accent: #849eff;", css_text)
        drifted = design_text.replace('page-light: "#f7f5f0"', 'page-light: "#ffffff"', 1)
        self.assertNotEqual(css_text, gen.render_css(drifted))


class ReleaseNotesDigestTests(unittest.TestCase):
    def test_every_placeholder_and_stale_digest_is_replaced(self):
        script = (ROOT / "scripts/release.sh").read_text()
        code = script.split("SHA256=\"$sha256\" DRY_RUN=\"$dry_run\" python3 - <<'PY'\n", 1)[1].split("\nPY\n", 1)[0]
        new, dmg = "a" * 64, "Loom-1.2.3.dmg"
        for old in ["<paste-64-char-sha256>", "SHA256_PLACEHOLDER", "b" * 64]:
            for line in ["{0}  {1}", "- `{0}  {1}`", "{1} {0}", "`{1}  {0}`."]:
                with tempfile.TemporaryDirectory() as td:
                    notes = Path(td) / "notes.md"
                    notes.write_text("Notes\n" + line.format(old, dmg) + "\n")
                    env = dict(os.environ, NOTES_FILE=str(notes), DMG_NAME=dmg, SHA256=new, DRY_RUN="0")
                    p = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True)
                    self.assertEqual(p.returncode, 0, p.stderr)
                    self.assertEqual(notes.read_text(), "Notes\n" + line.format(new, dmg) + "\n")


class ReleaseChecksTests(unittest.TestCase):
    def _git(self, cwd, *args, env_extra=None):
        env = dict(os.environ)
        env["GIT_CONFIG_GLOBAL"] = "/dev/null"
        env["GIT_CONFIG_NOSYSTEM"] = "1"
        if env_extra:
            env.update(env_extra)
        proc = subprocess.run(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", *args],
            cwd=str(cwd),
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        return proc.stdout

    def _make_tree(self, files):
        td = tempfile.TemporaryDirectory()
        root = Path(td.name)
        for rel, body in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            if isinstance(body, bytes):
                p.write_bytes(body)
            else:
                p.write_text(body, encoding="utf-8")
        return td, root

    def test_docs_check_catches_stale_versions_and_passes_when_aligned(self):
        td, root = self._make_tree({
            "Cargo.toml": '[workspace.package]\nversion = "0.13.0"\n',
            "README.md": "`v0.12.0` Download `Loom-0.12.0.dmg`\n",
            "docs/install.md": "Install `v0.12.0`\n",
            "crates/loom-app/src/view/whats_new.rs": 'pub const RELEASES: &[Release] = &[Release { key: "0.12", badge: "v0.12", highlights: &[] }];\n',
        })
        with td:
            res = release_checks.check_docs(root, version="0.13.0", run_docs_cli=False)
            kinds = {f["kind"] for f in res["findings"]}
            self.assertEqual(
                kinds,
                {"readme_version_stale", "readme_dmg_version_stale", "install_doc_version_stale", "whats_new_minor_missing"},
                res,
            )
            # Align all three files and re-verify known-good.
            (root / "README.md").write_text("`v0.13.0` Download `Loom-0.13.0.dmg`\n", encoding="utf-8")
            (root / "docs/install.md").write_text("Install `v0.13.0`\n", encoding="utf-8")
            (root / "crates/loom-app/src/view/whats_new.rs").write_text(
                'pub const RELEASES: &[Release] = &[Release { key: "0.13", badge: "v0.13", highlights: &[] }];\n',
                encoding="utf-8",
            )
            ok = release_checks.check_docs(root, version="0.13.0", run_docs_cli=False)
            self.assertEqual(ok["status"], "ok", ok)

    def test_changelog_check_validates_lockfiles_and_prs_since_prev_tag(self):
        td, root = self._make_tree({
            "Cargo.toml": '[workspace.package]\nversion = "0.13.0"\n',
            "Cargo.lock": '[[package]]\nname = "loom-app"\nversion = "0.12.0"\n',
            "CHANGELOG.md": "# Changelog\n\n## Unreleased (on `main`)\n\n- Old note\n",
        })
        with td:
            self._git(root, "init", "-b", "main")
            self._git(root, "add", ".")
            self._git(root, "commit", "-m", "chore: v0.12.0")
            self._git(root, "tag", "v0.12.0")
            (root / "CHANGELOG.md").write_text(
                "# Changelog\n\n## Unreleased (on `main`)\n\n## 0.13.0 (2026-12-22)\n\n- **New feature (#401):** Shipped.\n",
                encoding="utf-8",
            )
            self._git(root, "add", "CHANGELOG.md")
            self._git(root, "commit", "-m", "feat: add release skill (#401)")
            self._git(root, "commit", "--allow-empty", "-m", "fix: unmentioned fix (#402)")

            bad = release_checks.check_changelog(root, version="0.13.0", prev_tag="v0.12.0", strict=True)
            self.assertFalse(bad["ok"], bad)
            kinds = {f["kind"] for f in bad["findings"]}
            self.assertIn("cargo_lock_mismatch", kinds)
            self.assertIn("changelog_unmentioned_prs", kinds)

            # Fix Cargo.lock and mention #402 in CHANGELOG.md -> ok.
            (root / "Cargo.lock").write_text('[[package]]\nname = "loom-app"\nversion = "0.13.0"\n', encoding="utf-8")
            (root / "CHANGELOG.md").write_text(
                "# Changelog\n\n## Unreleased (on `main`)\n\n## 0.13.0 (2026-12-22)\n\n- **New feature (#401, #402):** Shipped.\n",
                encoding="utf-8",
            )
            good = release_checks.check_changelog(root, version="0.13.0", prev_tag="v0.12.0", strict=True)
            self.assertEqual(good["status"], "ok", good)

    def test_photos_check_catches_broken_orphan_missing_pair_and_stale_ui(self):
        td, root = self._make_tree({
            "README.md": (
                '<img src="docs/images/queue-dark.png" />\n'
                '<img src="docs/images/missing-light.png" />\n'
            ),
            "docs/images/queue-dark.png": b"png",
            "docs/images/orphan.png": b"png",
            "crates/loom-app/src/view/queue.rs": "// initial\n",
        })
        with td:
            self._git(root, "init", "-b", "main")
            self._git(root, "add", ".")
            self._git(root, "commit", "-m", "v0.12.0", env_extra={"GIT_COMMITTER_DATE": "2026-12-01T00:00:00Z", "GIT_AUTHOR_DATE": "2026-12-01T00:00:00Z"})
            self._git(root, "tag", "v0.12.0")
            (root / "crates/loom-app/src/view/queue.rs").write_text("// updated UI\n", encoding="utf-8")
            self._git(root, "add", "crates/loom-app/src/view/queue.rs")
            self._git(root, "commit", "-m", "ui: tweak queue", env_extra={"GIT_COMMITTER_DATE": "2026-12-10T00:00:00Z", "GIT_AUTHOR_DATE": "2026-12-10T00:00:00Z"})

            res = release_checks.check_photos(root, prev_tag="v0.12.0")
            self.assertFalse(res["ok"], res)
            kinds = {f["kind"] for f in res["findings"]}
            self.assertIn("photo_broken_ref", kinds)
            self.assertIn("photo_unreferenced", kinds)
            self.assertIn("photo_missing_pair", kinds)
            self.assertIn("photos_potentially_stale", kinds)

    def test_notes_check_catches_placeholders_and_sha_mismatch(self):
        good_sha = "a" * 64
        bad_sha = "b" * 64
        td, root = self._make_tree({
            "notes_bad.md": "# Loom X.Y.Z\n## Highlights\n### 1. First headline feature\n",
            "notes_good.md": (
                "# Loom 0.13.0\n`v0.13.0`\n"
                "## Highlights\n### 1. Release skill\nShipped /release.\n"
                "## What changed\n- Added /release.\n"
                "## Install and upgrade\n`loomctl update`\n"
                f"## Assets and checksums\n```text\n{good_sha}  Loom-0.13.0.dmg\n```\n"
                "## Known issues\n- Not notarized yet.\n"
            ),
        })
        with td:
            bad = release_checks.check_notes(root, version="0.13.0", notes_file=root / "notes_bad.md", sha256=good_sha)
            self.assertFalse(bad["ok"], bad)
            kinds = {f["kind"] for f in bad["findings"]}
            self.assertIn("notes_placeholder_leftover", kinds)
            self.assertIn("notes_section_missing", kinds)

            mismatch = release_checks.check_notes(root, version="0.13.0", notes_file=root / "notes_good.md", sha256=bad_sha)
            self.assertFalse(mismatch["ok"], mismatch)
            self.assertTrue(any(f["kind"] == "notes_sha256_mismatch" for f in mismatch["findings"]))

            good = release_checks.check_notes(root, version="0.13.0", notes_file=root / "notes_good.md", sha256=good_sha)
            self.assertEqual(good["status"], "ok", good)

            # Pre-build workflow: notes with SHA256_PLACEHOLDER or <paste-64-char-sha256> pass when
            # allow_sha_placeholder=True (even under strict=True), but fail post-build when False.
            for tok in ("SHA256_PLACEHOLDER", "<paste-64-char-sha256>"):
                p_notes = root / "notes_placeholder.md"
                p_notes.write_text(
                    (root / "notes_good.md").read_text(encoding="utf-8").replace(good_sha, tok),
                    encoding="utf-8",
                )
                pre_ok = release_checks.check_notes(
                    root, version="0.13.0", notes_file=p_notes, strict=True, allow_sha_placeholder=True
                )
                self.assertEqual(pre_ok["status"], "ok", (tok, pre_ok))
                post_bad = release_checks.check_notes(
                    root, version="0.13.0", notes_file=p_notes, sha256=good_sha, strict=True, allow_sha_placeholder=False
                )
                self.assertFalse(post_bad["ok"], (tok, post_bad))
                self.assertTrue(any(f["kind"] == "notes_placeholder_leftover" for f in post_bad["findings"]))

    def test_postflight_validates_app_release_and_install_script(self):
        import plistlib
        sha = "c" * 64
        td, root = self._make_tree({
            "scripts/install.sh": '#!/usr/bin/env bash\nGH_HOST_NAME="github.com"\nGH_REPO="derektraini/loom"\n',
            "release.json": json.dumps({
                "tagName": "v0.13.0",
                "isDraft": False,
                "assets": [
                    {"name": "Loom-0.13.0.dmg", "size": 123456, "apiUrl": "https://api.github.com/repos/derektraini/loom/releases/assets/999001"},
                    {"name": "Loom-0.13.0.dmg.sha256", "size": 80, "apiUrl": "https://api.github.com/repos/derektraini/loom/releases/assets/999002", "sha256_content": f"{sha}  Loom-0.13.0.dmg\n"},
                ],
                "body": f"## Assets and checksums\n{sha}  Loom-0.13.0.dmg\n",
            }),
        })
        with td:
            app = root / "Loom.app"
            (app / "Contents").mkdir(parents=True)
            with (app / "Contents/Info.plist").open("wb") as f:
                plistlib.dump({"CFBundleIdentifier": "dev.loom.app", "CFBundleShortVersionString": "0.13.0"}, f)

            local_ok = release_checks.check_local_app("0.13.0", app_path=app)
            self.assertEqual(local_ok["status"], "ok", local_ok)

            rel_ok = release_checks.check_github_release("0.13.0", release_json_path=root / "release.json")
            self.assertEqual(rel_ok["status"], "ok", rel_ok)
            self.assertEqual(rel_ok["meta"]["dmg_asset_id"], "999001")
            self.assertEqual(rel_ok["meta"]["sha256"], sha)

            upd_ok = release_checks.check_update_path(root, version="0.13.0", app_path=app, skip_network=True)
            self.assertEqual(upd_ok["status"], "ok", upd_ok)

            # Wrong app version -> fail.
            local_bad = release_checks.check_local_app("0.14.0", app_path=app)
            self.assertFalse(local_bad["ok"], local_bad)
            self.assertTrue(any(f["kind"] == "local_app_version_mismatch" for f in local_bad["findings"]))

    def test_publish_plan_resolves_worktree_main_checkout_notes_and_commands(self):
        td, root = self._make_tree({
            "repo/Cargo.toml": '[workspace.package]\nversion = "0.14.0"\n',
        })
        with td:
            repo = root / "repo"
            self._git(repo, "init", "-b", "main")
            self._git(repo, "add", ".")
            self._git(repo, "commit", "-m", "chore: initial")

            # Main checkout without notes yet -> warns in default mode, fails in --strict.
            main_plan = release_checks.build_publish_plan(repo, version="0.14.0")
            self.assertTrue(main_plan["ok"], main_plan)
            self.assertEqual(main_plan["status"], "warn", main_plan)
            self.assertFalse(main_plan["meta"]["is_worktree"])
            self.assertEqual(Path(main_plan["meta"]["main_checkout"]), repo.resolve())

            strict_missing = release_checks.build_publish_plan(repo, version="0.14.0", strict=True)
            self.assertFalse(strict_missing["ok"], strict_missing)
            self.assertTrue(any(f["kind"] == "publish_plan_notes_missing" for f in strict_missing["findings"]))

            # Linked worktree with drafted release notes -> resolves main_checkout + worktree notes_file.
            wt = root / "wt-release"
            self._git(repo, "worktree", "add", "-b", "chore/release-0.14.0", str(wt))
            notes = wt / ".scratch/release-notes-v0.14.0.md"
            notes.parent.mkdir(parents=True, exist_ok=True)
            notes.write_text("# Loom 0.14.0\n", encoding="utf-8")

            wt_plan = release_checks.build_publish_plan(wt, version="0.14.0", strict=True)
            self.assertEqual(wt_plan["status"], "ok", wt_plan)
            meta = wt_plan["meta"]
            self.assertTrue(meta["is_worktree"])
            self.assertEqual(Path(meta["main_checkout"]), repo.resolve())
            self.assertEqual(Path(meta["current_checkout"]), wt.resolve())
            self.assertEqual(Path(meta["notes_file"]), notes.resolve())
            self.assertTrue(meta["notes_file_exists"])
            cmds = meta["commands"]
            self.assertIn(str(notes.resolve()), cmds["dry_run"])
            self.assertIn(str(notes.resolve()), cmds["publish"])
            self.assertIn("loomctl update v0.14.0", cmds["update_local"])
            self.assertIn("loomctl update v0.14.0", cmds["deferred_update_local"])
            for cmd in cmds.values():
                self.assertNotIn("<", cmd)
                self.assertNotIn("X.Y.Z", cmd)

    def test_release_sh_and_release_skill_contract(self):
        proc = subprocess.run(["bash", "-n", str(ROOT / "scripts/release.sh")], capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        help_proc = subprocess.run([str(ROOT / "scripts/release.sh"), "--help"], capture_output=True, text=True)
        self.assertEqual(help_proc.returncode, 0, help_proc.stderr)
        self.assertIn("--skip-preflight", help_proc.stdout)
        bad_flag = subprocess.run([str(ROOT / "scripts/release.sh"), "--allow-non-main"], capture_output=True, text=True)
        self.assertEqual(bad_flag.returncode, 2)
        rel_sh = (ROOT / "scripts/release.sh").read_text(encoding="utf-8")
        self.assertIn('preflight --version "$version" --allow-sha-placeholder', rel_sh)
        self.assertGreater(
            rel_sh.index("notes_check_args=(notes --version"),
            rel_sh.index("Refreshed DMG SHA-256 in"),
            "release.sh must run strict notes validation AFTER refreshing the DMG SHA-256",
        )

        skill_path = ROOT / ".claude/skills/release/SKILL.md"
        self.assertTrue(skill_path.is_file(), "missing .claude/skills/release/SKILL.md")
        skill_text = skill_path.read_text(encoding="utf-8")
        self.assertTrue(skill_text.startswith("---\nname: release\n"))
        for needle in (
            "scripts/release_checks.py preflight",
            "scripts/release_checks.py publish-plan",
            "scripts/release_checks.py postflight",
            "scripts/release.sh",
            "pane_run",
            "pane_wait",
            "needs_human",
            "deferred_update_local",
            "loomctl update",
        ):
            self.assertIn(needle, skill_text)

        releasing_doc = (ROOT / "docs/releasing.md").read_text(encoding="utf-8")
        for needle in ("publish-plan", "pane_run", "pane_wait", "needs_human"):
            self.assertIn(needle, releasing_doc)


class SummaryShardTests(unittest.TestCase):
    """`--summary` runs the tests in several processes. No test may be lost or hidden by that."""

    def test_every_test_lands_in_one_shard_and_class_setup_stays_whole(self):
        tests = list(_all_tests(unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])))
        shards = _shard_tests(tests, 4)
        self.assertEqual(sorted(t.id() for s in shards for t in s), sorted(t.id() for t in tests))
        self.assertTrue(all(shards))

        class Shared(unittest.TestCase):
            @classmethod
            def setUpClass(cls):
                pass

            def test_a(self):
                pass

            def test_b(self):
                pass

        homes = [s for s in _shard_tests([Shared("test_a"), Shared("test_b")], 4) if s]
        self.assertEqual([len(s) for s in homes], [2])

    def test_a_failed_crashed_or_short_shard_fails_the_summary(self):
        def shard(ran=2, failures=(), errors=(), ok=True, log=""):
            return 0, "noise\n" + json.dumps({"ran": ran, "failures": list(failures), "errors": list(errors), "ok": ok, "log": log}), ""

        self.assertEqual(_merge_shards([shard(), shard()], 4), (0, "script_tests: ok (4 test(s) passed)", ""))
        for outputs, why in (
            ([shard(), shard(failures=["test_x"], ok=False, log="trace")], "test_x"),
            ([shard(), (1, "Traceback", "boom")], "shard 1 crashed"),
            ([shard(), (-9, "", "")], "shard 1 crashed"),
            ([shard(), shard(ran=1)], "3 of 4 tests ran"),
            ([shard(), shard(ok=False)], "shard 1 did not succeed"),
        ):
            code, line, _ = _merge_shards(outputs, 4)
            self.assertEqual(code, 1, why)
            self.assertIn(why, line)


# `--summary` splits the tests over this many processes. Many tests wait on locks or on git, so
# they gain from it. Separate processes keep `mock.patch` and `os.environ` edits apart.
SUMMARY_SHARDS = 6


def _all_tests(suite):
    for t in suite:
        if isinstance(t, unittest.TestSuite):
            yield from _all_tests(t)
        else:
            yield t


def _shard_tests(tests, shards):
    """Deal tests out in turn. A class with its own `setUpClass` stays whole, so it is set up once."""
    out = [[] for _ in range(shards)]
    turn = 0
    home = {}
    for t in tests:
        cls = type(t)
        if cls.setUpClass.__func__ is not unittest.TestCase.setUpClass.__func__:
            if cls not in home:
                home[cls] = turn % shards
                turn += 1
            out[home[cls]].append(t)
        else:
            out[turn % shards].append(t)
            turn += 1
    return out


def _run_shard(index, shards):
    """Child process: run one shard and print its result as one JSON line."""
    tests = _shard_tests(_all_tests(unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])), shards)[index]
    buf = io.StringIO()
    res = unittest.TextTestRunner(stream=buf, verbosity=0).run(unittest.TestSuite(tests))
    print("\n" + json.dumps({
        "ran": res.testsRun,
        "failures": [str(t).split(" ")[0] for t, _ in res.failures],
        "errors": [str(t).split(" ")[0] for t, _ in res.errors],
        "ok": res.wasSuccessful(),
        "log": buf.getvalue(),
    }))


def _merge_shards(outputs, expected):
    """Join `(exit code, stdout, stderr)` of each shard into `(exit code, summary line, log)`.
    A shard that crashed, or a test that did not run, is a failure."""
    ran, failures, errors, logs = 0, [], [], []
    for i, (code, out, err) in enumerate(outputs):
        try:
            r = json.loads(out.splitlines()[-1])
            count = r["ran"]
        except (IndexError, KeyError, TypeError, ValueError):
            errors.append(f"shard {i} crashed (exit {code})")
            logs.append(out + err)
            continue
        ran += count
        failures += r["failures"]
        errors += r["errors"]
        if not r["ok"]:
            logs.append(r["log"])
            if not (r["failures"] or r["errors"]):
                errors.append(f"shard {i} did not succeed")
    if ran != expected and not errors:
        errors.append(f"{ran} of {expected} tests ran")
    if not failures and not errors:
        return 0, f"script_tests: ok ({ran} test(s) passed)", ""
    line = f"script_tests: failed ({len(failures)} failure(s), {len(errors)} error(s) of {ran}): {', '.join(failures + errors)}"
    return 1, line, "\n".join(logs)


def _summary(shards=SUMMARY_SHARDS):
    """Run every test, split over processes."""
    expected = sum(1 for _ in _all_tests(unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])))
    procs = [
        subprocess.Popen([sys.executable, __file__, "--shard", str(i), str(shards)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        for i in range(shards)
    ]
    outputs = [(p.returncode, out, err) for p, (out, err) in [(p, p.communicate()) for p in procs]]
    code, line, log = _merge_shards(outputs, expected)
    print(line)
    sys.stderr.write(log)
    return code


if __name__ == "__main__":
    if sys.argv[1:2] == ["--shard"]:
        _run_shard(int(sys.argv[2]), int(sys.argv[3]))
        sys.exit(0)
    if "--summary" in sys.argv[1:]:
        sys.exit(_summary())
    unittest.main()
