#!/usr/bin/env python3
"""Repeatable upstream Rune ingestion workflow for Loom.

Subcommands:
  status       Check Loom's Rune pins, Cargo.lock, rust-toolchain, and upstream delta.
  audit        Fetch upstream Rune and summarize Cargo/API/behavior/tooling risks in a range.
  bump         Update Cargo.toml, scripts/rune-Cargo.toml, and Cargo.lock to a Rune commit.
  baseline     Render all fixture scenes (light + dark PNG and element tree JSON) to a folder.
  diff-scenes  Diff two baseline directories (element trees + pure-stdlib RGBA PNG pixel diffs).
  verify       Run the self-contained Rune compatibility gate (pins, lints, build, tests, scenes).

Pure Python 3.11+ standard library only; no third-party dependencies.
"""
from __future__ import annotations

import os
import shutil
import sys

if sys.version_info < (3, 11):
    for _cand in ("/opt/homebrew/bin/python3", "python3.13", "python3.12", "python3.11"):
        _exe = _cand if os.path.isabs(_cand) else shutil.which(_cand)
        if _exe and os.path.realpath(_exe) != os.path.realpath(sys.executable):
            os.execv(_exe, [_exe, *sys.argv])
    print("error: Python 3.11+ is required (for tomllib)", file=sys.stderr)
    sys.exit(2)

import argparse
import json
import re
import shlex
import struct
import subprocess
import time
import tomllib
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "scripts"
sys.path.insert(0, str(SCRIPTS))
import check_rune_pins  # noqa: E402
import scene_assert  # noqa: E402
import verify as verify_mod  # noqa: E402

DEFAULT_RUNE_URL = "https://github.com/anomalyco/rune"
DEFAULT_BRANCH = "dev"
PIN_SNAPSHOT = SCRIPTS / "rune-Cargo.toml"

# Categories for classifying upstream Rune commits and changelog entries against Loom's surface.
RISK_RULES: list[tuple[str, re.Pattern[str], re.Pattern[str]]] = [
    (
        "Patch / Toolchain / Build",
        re.compile(r"^(Cargo\.(toml|lock)|rust-toolchain\.toml|scripts/vendor-)"),
        re.compile(r"\[patch\.crates-io\]|vendor/|rust-toolchain|opt-level|winit|naga|wgpu-hal|accesskit|parley|sctk"),
    ),
    (
        "Headless Tooling & Runtime",
        re.compile(r"^(crates/rune/src/(tooling|playground)|crates/rune/src/runtime/(api|testing))"),
        re.compile(r"--(snap|tree|tree-at|scene|script|settle|strip|theme)|headless_runtime|set_tree_hook|help_tooltip|file_dialog|Runtime::"),
    ),
    (
        "Public API & Exports",
        re.compile(r"^crates/(rune|rune-kit|rune-notify|rune-core|rune-edit)/src/(lib|el|app|cx|tx)\.rs"),
        re.compile(r"pub (struct|enum|fn|type)|breaking|build break|exhaustive|LoopKind|AppSpec|PaletteSeed|TextStyle|ScrollSpec|MenuItem|Dialog::|Toast::|SegmentedControl::|Select::|Markdown::|DiffView::"),
    ),
    (
        "Opt-ins, Focus, A11y, Kit & Layout",
        re.compile(r"^crates/(rune-kit/src|rune/src/(a11y|runtime/(input|focus|selection|layout|paint|scroll)|el/))"),
        re.compile(r"opt-in|default|AccessKit|role\(|El::checked|El::help|HelpLook|Popover|SegmentedControl|Dialog|Toast|Menu|Select|Markdown|DiffView|TextInput|TextArea|stick_bottom|loop_step|arm_loop|caret_blink|live_rect|pixel_snap"),
    ),
    (
        "Loom Workaround / Gap Candidates",
        re.compile(r"^crates/(rune-notify|rune-kit)/"),
        re.compile(r"rune-notify|permission\(\)|request_permission|Dialog::close_button|dialog.*title|tooltip|Toast"),
    ),
]


def load_env(skip_rust_install: bool = False) -> dict[str, str]:
    """Load Loom's build environment via scripts/env.sh so target/toolchain resolution agrees."""
    env = dict(os.environ)
    if skip_rust_install:
        env["LOOM_NO_RUST_INSTALL"] = "1"
    # Never let host git commit.gpgsign leak into test harnesses run through ingest_rune.
    py = shlex.quote(sys.executable)
    cmd = f'. scripts/env.sh && {py} -c "import os, json; print(json.dumps(dict(os.environ)))"'
    p = subprocess.run(["bash", "-c", cmd], cwd=ROOT, env=env, capture_output=True, text=True, timeout=30)
    if p.returncode != 0:
        raise RuntimeError(f"scripts/env.sh failed (exit {p.returncode}): {p.stderr.strip()}")
    loaded = json.loads(p.stdout)
    # Keep LOOM_NO_RUST_INSTALL unset in child processes unless the caller set it.
    if skip_rust_install and "LOOM_NO_RUST_INSTALL" not in os.environ:
        loaded.pop("LOOM_NO_RUST_INSTALL", None)
    return loaded


def resolve_paths(env: dict[str, str]) -> tuple[Path, Path, Path]:
    build_root = Path(env.get("LOOM_BUILD_ROOT") or (ROOT / "target"))
    own = ROOT / ".loom-target"
    if env.get("CARGO_TARGET_DIR"):
        target = Path(env["CARGO_TARGET_DIR"])
    elif own.is_file():
        target = Path(own.read_text().strip())
    elif build_root != ROOT / "target":
        target = build_root / "target"
    else:
        target = ROOT / "target"
    cache = Path(env["LOOM_RUNE_CACHE"]) if env.get("LOOM_RUNE_CACHE") else (build_root / "rune-upstream.git")
    return build_root, target, cache


def current_pin_info() -> dict:
    with open(ROOT / "Cargo.toml", "rb") as f:
        app = tomllib.load(f)
    members = check_rune_pins.load_workspace_members(ROOT / "Cargo.toml", app)
    lines = list(check_rune_pins.git_lines(app))
    for label, member in members.items():
        lines.extend(check_rune_pins.git_lines(member, f"{label}:"))
    urls = {url for _, name, url, _ in lines if check_rune_pins.is_rune_crate(name)}
    rune_lines = [
        line for line in lines
        if check_rune_pins.is_rune_crate(line[1]) or line[2] in urls
    ]
    url = sorted(urls)[0] if urls else DEFAULT_RUNE_URL
    revs = sorted({rev for _, _, _, rev in rune_lines if rev})
    patched = sorted({
        spec.get("package", key)
        for key, spec in app.get("patch", {}).get("crates-io", {}).items()
        if isinstance(spec, dict)
    })
    with open(ROOT / "rust-toolchain.toml", "rb") as f:
        toolchain = tomllib.load(f).get("toolchain", {})
    cheatsheet_rev = None
    cs = ROOT / "docs" / "rune-cheatsheet.md"
    if cs.is_file():
        first = cs.read_text().splitlines()[0] if cs.read_text().splitlines() else ""
        m = re.search(r"\brev\s+([0-9a-f]{7,40})", first)
        if m:
            cheatsheet_rev = m.group(1)
    return {
        "url": url,
        "rev": revs[0] if len(revs) == 1 else revs,
        "revs": revs,
        "patched": patched,
        "toolchain": toolchain,
        "cheatsheet_rev": cheatsheet_rev,
    }


def find_cargo_rune_dbs(env: dict[str, str]) -> list[Path]:
    roots = []
    if env.get("CARGO_HOME"):
        roots.append(Path(env["CARGO_HOME"]) / "git" / "db")
    roots.append(Path.home() / ".cargo" / "git" / "db")
    dbs = []
    seen = set()
    for r in roots:
        if not r.is_dir():
            continue
        for p in sorted(r.glob("rune-*")):
            rp = p.resolve()
            if rp.is_dir() and rp not in seen:
                seen.add(rp)
                dbs.append(rp)
    return dbs


def git_has_commit(repo: Path, rev: str) -> bool:
    if not repo.is_dir():
        return False
    p = subprocess.run(
        ["git", "-C", str(repo), "cat-file", "-e", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
    )
    return p.returncode == 0


def git_rev_parse(repo: Path, ref: str) -> str | None:
    # The fetched branch first: a bare clone also makes `refs/heads/dev`, which no later fetch moves.
    for candidate in (f"refs/remotes/origin/{ref}", ref):
        p = subprocess.run(
            ["git", "-C", str(repo), "rev-parse", "--verify", "--quiet", f"{candidate}^{{commit}}"],
            capture_output=True,
            text=True,
        )
        if p.returncode == 0:
            return p.stdout.strip()
    return None


def ensure_rune_repo(url: str, cache: Path, env: dict[str, str], offline: bool, needed_revs: list[str] | None = None) -> Path:
    needed = [r for r in (needed_revs or []) if r]
    if offline:
        if cache.is_dir() and all(git_has_commit(cache, r) for r in needed if re.fullmatch(r"[0-9a-fA-F]{7,40}", r)):
            return cache
        for db in find_cargo_rune_dbs(env):
            if not needed or all(git_rev_parse(db, r) for r in needed):
                return db
        if cache.is_dir():
            return cache
        raise RuntimeError(
            f"offline mode: no cached Rune git repo has {needed or 'requested rev'} "
            f"(checked {cache} and Cargo git db). Re-run without --offline to fetch."
        )

    cache.parent.mkdir(parents=True, exist_ok=True)
    if not (cache / "HEAD").exists():
        dbs = find_cargo_rune_dbs(env)
        cmd = ["git", "clone", "--bare"]
        if dbs:
            cmd += ["--reference-if-able", str(dbs[0]), "--dissociate"]
        cmd += [url, str(cache)]
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=180)
        if p.returncode != 0:
            raise RuntimeError(f"failed to clone {url} into {cache}: {p.stderr.strip()}")
    # Fetch dev + HEAD (avoids pulling hundreds of upstream bot/issue-* branches or assuming main exists).
    p = subprocess.run(
        [
            "git", "-C", str(cache), "fetch", "--prune", "origin",
            "+refs/heads/dev:refs/remotes/origin/dev",
            "+HEAD:refs/remotes/origin/HEAD",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    if p.returncode != 0:
        raise RuntimeError(f"failed to fetch {url} in {cache}: {p.stderr.strip()}")
    for rev in needed:
        # A branch other than dev: fetch it too. It fails for a commit or a tag, which is fine.
        if not re.fullmatch(r"[0-9a-fA-F]{7,40}", rev):
            subprocess.run(["git", "-C", str(cache), "fetch", "origin", f"+refs/heads/{rev}:refs/remotes/origin/{rev}"], capture_output=True, text=True, timeout=120)
        if not git_rev_parse(cache, rev):
            p2 = subprocess.run(["git", "-C", str(cache), "fetch", "origin", rev], capture_output=True, text=True, timeout=120)
            if p2.returncode != 0 and not git_rev_parse(cache, rev):
                raise RuntimeError(f"rev {rev!r} not found in upstream {url}: {p2.stderr.strip()}")
    return cache


def git_show(repo: Path, rev: str, path: str) -> str:
    p = subprocess.run(["git", "-C", str(repo), "show", f"{rev}:{path}"], capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"git show {rev}:{path} failed: {p.stderr.strip()}")
    return p.stdout


def extract_patch_snapshot(rune_toml_text: str, rev: str, url: str) -> str:
    parsed = tomllib.loads(rune_toml_text)
    patches = parsed.get("patch", {}).get("crates-io", {})
    lines = [
        f"# Snapshot of {url.removeprefix('https://')} root Cargo.toml at rev {rev}",
        "# Used by scripts/check_rune_pins.py to verify [patch.crates-io] parity offline.",
        "[patch.crates-io]",
    ]
    for key, spec in patches.items():
        if isinstance(spec, dict):
            parts = []
            if "package" in spec:
                parts.append(f'package = "{spec["package"]}"')
            parts.append(f'path = "{spec.get("path", f"vendor/{key}")}"')
            lines.append(f"{key} = {{ {', '.join(parts)} }}")
    return "\n".join(lines) + "\n"


def run_pin_check(rune_manifest: Path) -> tuple[bool, str]:
    p = subprocess.run(
        [sys.executable, str(SCRIPTS / "check_rune_pins.py"), "--rune-manifest", str(rune_manifest)],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    msg = (p.stdout + p.stderr).strip()
    return p.returncode == 0, msg


def cmd_status(args: argparse.Namespace) -> int:
    env = load_env(skip_rust_install=True)
    _, _, cache = resolve_paths(env)
    info = current_pin_info()
    ok_pins, pin_msg = run_pin_check(PIN_SNAPSHOT) if PIN_SNAPSHOT.is_file() else (False, f"missing {PIN_SNAPSHOT.relative_to(ROOT)}")

    print(f"Loom Rune URL:       {info['url']}")
    print(f"Pinned rev:          {info['rev']}")
    print(f"Patched crates ({len(info['patched']):2d}): {', '.join(info['patched'])}")
    print(f"rust-toolchain.toml: {info['toolchain'].get('channel', 'unset')}")
    print(f"Cheatsheet rev:      {info['cheatsheet_rev'] or 'unknown'}")
    print(f"Pin check:           {'PASS' if ok_pins else 'FAIL'} ({pin_msg})")

    if args.fetch or cache.is_dir() or find_cargo_rune_dbs(env):
        try:
            repo = ensure_rune_repo(info["url"], cache, env, offline=not args.fetch, needed_revs=info["revs"])
            cur = info["revs"][0] if len(info["revs"]) == 1 else None
            head_dev = git_rev_parse(repo, DEFAULT_BRANCH)
            if cur and head_dev:
                cnt = subprocess.run(
                    ["git", "-C", str(repo), "rev-list", "--count", f"{cur}..{head_dev}"],
                    capture_output=True,
                    text=True,
                )
                behind = cnt.stdout.strip() if cnt.returncode == 0 else "?"
                print(f"Upstream {DEFAULT_BRANCH}:        {head_dev} ({behind} commits ahead of {cur[:8]})")
        except Exception as exc:
            print(f"Upstream check:      unavailable ({exc})")
    return 0 if ok_pins else 1


def parse_git_log_records(log_raw: str) -> list[list[str]]:
    """Parse `git log --format=%H%x1f%h%x1f%s%x1e` output without splitting on CR/LF/tabs in subjects."""
    commits: list[list[str]] = []
    for rec in log_raw.split("\x1e"):
        rec = rec.lstrip("\r\n")
        if not rec.strip():
            continue
        parts = rec.split("\x1f", 2)
        if len(parts) == 3:
            commits.append([parts[0], parts[1], parts[2].replace("\r", " ").replace("\n", " ").strip()])
    return commits


def classify_text(files: list[str], title: str, body: str = "") -> list[str]:
    hits = []
    blob = f"{title}\n{body}"
    for cat, path_rx, text_rx in RISK_RULES:
        if any(path_rx.search(f) for f in files) or text_rx.search(blob):
            hits.append(cat)
    return hits or ["Other"]


def cmd_audit(args: argparse.Namespace) -> int:
    env = load_env(skip_rust_install=True)
    _, _, cache = resolve_paths(env)
    info = current_pin_info()
    if len(info["revs"]) != 1:
        print(f"error: Loom has inconsistent Rune revs: {info['revs']}", file=sys.stderr)
        return 1
    cur = info["revs"][0]
    target_ref = args.rev or DEFAULT_BRANCH
    repo = ensure_rune_repo(info["url"], cache, env, offline=args.offline, needed_revs=[cur, target_ref])
    cur_sha = git_rev_parse(repo, cur) or cur
    target_sha = git_rev_parse(repo, target_ref)
    if not target_sha:
        print(f"error: cannot resolve target rev {target_ref!r} in {repo}", file=sys.stderr)
        return 1

    # Compare manifests & toolchains
    cur_rune = tomllib.loads(git_show(repo, cur_sha, "Cargo.toml"))
    tgt_rune = tomllib.loads(git_show(repo, target_sha, "Cargo.toml"))
    cur_patches = {
        spec.get("package", k) if isinstance(spec, dict) else k
        for k, spec in cur_rune.get("patch", {}).get("crates-io", {}).items()
    }
    tgt_patches = {
        spec.get("package", k) if isinstance(spec, dict) else k
        for k, spec in tgt_rune.get("patch", {}).get("crates-io", {}).items()
    }
    added_patches = sorted(tgt_patches - cur_patches)
    removed_patches = sorted(cur_patches - tgt_patches)

    cur_tc = tomllib.loads(git_show(repo, cur_sha, "rust-toolchain.toml")).get("toolchain", {})
    tgt_tc = tomllib.loads(git_show(repo, target_sha, "rust-toolchain.toml")).get("toolchain", {})

    # Commit list — use ASCII unit/record separators so raw CR/LF/tabs in commit subjects never split rows.
    log_raw = subprocess.check_output(
        ["git", "-C", str(repo), "log", "--format=%H%x1f%h%x1f%s%x1e", f"{cur_sha}..{target_sha}"],
    ).decode("utf-8", errors="replace")
    commits = parse_git_log_records(log_raw)

    # Inspect files touched per commit in one fast git log --name-only call
    name_raw = subprocess.check_output(
        ["git", "-C", str(repo), "log", "--format=__COMMIT__%H", "--name-only", f"{cur_sha}..{target_sha}"],
        text=True,
    )
    files_by_sha: dict[str, list[str]] = {}
    cur_c = None
    for line in name_raw.splitlines():
        if line.startswith("__COMMIT__"):
            cur_c = line[len("__COMMIT__"):]
            files_by_sha[cur_c] = []
        elif cur_c and line.strip():
            files_by_sha[cur_c].append(line.strip())

    # Unreleased changelog notes added/modified in range
    diff_cl = subprocess.check_output(
        ["git", "-C", str(repo), "diff", "--name-only", "--diff-filter=AM", f"{cur_sha}..{target_sha}", "--", "changelog/unreleased/"],
        text=True,
    ).splitlines()
    changelog_notes: list[dict] = []
    for rel in sorted(diff_cl):
        body = git_show(repo, target_sha, rel).strip()
        cats = classify_text([rel], rel, body)
        changelog_notes.append({"file": rel, "categories": cats, "text": body})

    # Categorize commits touching crates Loom depends on or tooling/manifests
    by_cat: dict[str, list[dict]] = {}
    for full, short, subj in commits:
        cfiles = files_by_sha.get(full, [])
        cats = classify_text(cfiles, subj)
        for cat in cats:
            by_cat.setdefault(cat, []).append({"sha": short, "subject": subj, "files": cfiles[:8]})

    # Direct diffs of Cargo.toml / crate manifests / pub lib.rs
    manifest_diff = subprocess.check_output(
        ["git", "-C", str(repo), "diff", f"{cur_sha}..{target_sha}", "--",
         "Cargo.toml", "rust-toolchain.toml", "crates/rune/Cargo.toml", "crates/rune-kit/Cargo.toml", "crates/rune-notify/Cargo.toml"],
        text=True,
    )
    lib_diff = subprocess.check_output(
        ["git", "-C", str(repo), "diff", f"{cur_sha}..{target_sha}", "--",
         "crates/rune/src/lib.rs", "crates/rune-kit/src/lib.rs", "crates/rune-notify/src/lib.rs"],
        text=True,
    )

    report = {
        "from_rev": cur_sha,
        "to_ref": target_ref,
        "to_rev": target_sha,
        "commit_count": len(commits),
        "patches": {"added": added_patches, "removed": removed_patches, "target_total": sorted(tgt_patches)},
        "toolchain": {"current": cur_tc, "target": tgt_tc, "loom": current_pin_info()["toolchain"]},
        "commits_by_category": {k: len(v) for k, v in by_cat.items()},
        "high_risk_commits": {k: v for k, v in by_cat.items() if k != "Other"},
        "changelog_notes": changelog_notes,
        "lib_rs_diff_lines": len(lib_diff.splitlines()),
        "manifest_diff_lines": len(manifest_diff.splitlines()),
    }

    if args.json:
        text = json.dumps(report, indent=2) + "\n"
    else:
        lines = [
            f"# Upstream Rune Audit: {cur_sha[:8]} -> {target_sha[:8]} ({target_ref})",
            "",
            f"- Commits in range: **{len(commits)}**",
            f"- `[patch.crates-io]` added: {added_patches or 'none'}",
            f"- `[patch.crates-io]` removed: {removed_patches or 'none'}",
            f"- Rune toolchain: `{cur_tc.get('channel')}` -> `{tgt_tc.get('channel')}` (Loom has `{report['toolchain']['loom'].get('channel')}`)",
            f"- `lib.rs` exports diff lines: {report['lib_rs_diff_lines']}",
            "",
            "## Commits by Risk Area",
        ]
        for cat, items in by_cat.items():
            if cat == "Other":
                lines.append(f"- **Other**: {len(items)} commits")
                continue
            lines.append(f"\n### {cat} ({len(items)})")
            for it in items[:25]:
                lines.append(f"- `{it['sha']}` {it['subject']}")
            if len(items) > 25:
                lines.append(f"- ... and {len(items) - 25} more")
        if changelog_notes:
            lines += ["", f"## New/Updated Unreleased Changelog Notes ({len(changelog_notes)})"]
            for note in changelog_notes:
                first_line = note["text"].splitlines()[0] if note["text"] else note["file"]
                lines.append(f"- `{Path(note['file']).name}` [{', '.join(note['categories'])}]: {first_line}")
        if lib_diff.strip():
            lines += ["", "## Public `lib.rs` Diff (rune / rune-kit / rune-notify)", "```diff", *lib_diff.splitlines()[:120]]
            if len(lib_diff.splitlines()) > 120:
                lines.append(f"... ({len(lib_diff.splitlines()) - 120} more lines)")
            lines.append("```")
        text = "\n".join(lines) + "\n"

    if args.out:
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(text)
    print(text, end="")
    return 0


def rewrite_root_cargo_toml(cargo_text: str, url: str, new_rev: str, upstream_patches: dict) -> str:
    """Update Rune git dependency revs and replace [patch.crates-io] Rune entries."""
    lines = cargo_text.splitlines(keepends=True)
    out: list[str] = []
    section = ""
    i = 0
    norm_target = check_rune_pins.norm_url(url)

    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        if stripped.startswith("[") and not stripped.startswith("[["):
            section = stripped.strip("[]").strip()

        if section == "patch.crates-io":
            out.append(line)
            i += 1
            # Consume old [patch.crates-io] body until next section header.
            preserved_comments_or_other: list[str] = []
            while i < len(lines):
                s2 = lines[i].strip()
                if s2.startswith("[") and not s2.startswith("[["):
                    break
                # Preserve non-Rune patch entries if any ever exist.
                if s2 and not s2.startswith("#") and "=" in s2:
                    key = s2.split("=", 1)[0].strip()
                    if f'"{norm_target}' not in s2 and not check_rune_pins.is_rune_crate(key):
                        preserved_comments_or_other.append(lines[i])
                i += 1
            for key, spec in upstream_patches.items():
                if isinstance(spec, dict) and "package" in spec:
                    out.append(f'{key} = {{ package = "{spec["package"]}", git = "{url}", rev = "{new_rev}" }}\n')
                else:
                    out.append(f'{key} = {{ git = "{url}", rev = "{new_rev}" }}\n')
            for extra in preserved_comments_or_other:
                out.append(extra)
            if i < len(lines):
                out.append("\n")
            continue

        # Update Rune git rev in dependency tables (skip comments).
        if not stripped.startswith("#") and "git =" in line and "rev =" in line:
            # Check if line belongs to Rune URL or a Rune crate.
            key = stripped.split("=", 1)[0].strip() if "=" in stripped else ""
            if norm_target in line or check_rune_pins.is_rune_crate(key):
                line = re.sub(r'rev\s*=\s*"[^"]+"', f'rev = "{new_rev}"', line)
                line = re.sub(r'git\s*=\s*"[^"]+"', f'git = "{url}"', line)
        out.append(line)
        i += 1

    return "".join(out)


def cargo_update_specs(lock_data: dict, rune_url: str, wanted_patches: set[str]) -> list[str]:
    norm_target = check_rune_pins.norm_url(rune_url)
    counts: dict[str, int] = {}
    versions: dict[str, list[str]] = {}
    targets: set[str] = {"rune", "rune-kit", "rune-notify"} | set(wanted_patches)

    for pkg in lock_data.get("package", []):
        name = pkg["name"]
        ver = pkg["version"]
        counts[name] = counts.get(name, 0) + 1
        versions.setdefault(name, []).append(ver)
        src = pkg.get("source", "")
        if src.startswith("git+"):
            u = check_rune_pins.norm_url(src[4:].partition("#")[0].split("?", 1)[0])
            if u == norm_target or check_rune_pins.is_rune_crate(name):
                targets.add(name)

    specs: list[str] = []
    for name in sorted(targets):
        if counts.get(name, 0) > 1:
            for ver in versions[name]:
                specs.append(f"{name}@{ver}")
        elif counts.get(name, 0) == 1:
            specs.append(name)
        else:
            # Newly added crate not yet in old Cargo.lock (or renamed): cargo update -p works if present after edit.
            specs.append(name)
    return specs


def cmd_bump(args: argparse.Namespace) -> int:
    env = load_env(skip_rust_install=args.offline)
    _, _, cache = resolve_paths(env)
    info = current_pin_info()

    if not args.dry_run and not args.allow_dirty:
        st = subprocess.check_output(["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=no"], text=True)
        if st.strip():
            print("error: tracked working tree changes exist; commit/stash first or pass --allow-dirty / --dry-run", file=sys.stderr)
            return 1

    repo = ensure_rune_repo(info["url"], cache, env, offline=args.offline, needed_revs=[args.rev])
    new_rev = git_rev_parse(repo, args.rev)
    if not new_rev:
        print(f"error: cannot resolve {args.rev!r} in {repo}", file=sys.stderr)
        return 1

    upstream_toml_raw = git_show(repo, new_rev, "Cargo.toml")
    upstream_toml = tomllib.loads(upstream_toml_raw)
    upstream_patches = upstream_toml.get("patch", {}).get("crates-io", {})
    upstream_tc = tomllib.loads(git_show(repo, new_rev, "rust-toolchain.toml")).get("toolchain", {})

    old_cargo_text = (ROOT / "Cargo.toml").read_text()
    new_cargo_text = rewrite_root_cargo_toml(old_cargo_text, info["url"], new_rev, upstream_patches)
    new_snapshot_text = extract_patch_snapshot(upstream_toml_raw, new_rev, info["url"])

    # Validate rewritten Cargo.toml in memory before writing.
    new_app = tomllib.loads(new_cargo_text)
    members = check_rune_pins.load_workspace_members(ROOT / "Cargo.toml", new_app)
    problems = check_rune_pins.check(new_app, upstream_toml, lock=None, members=members)
    if problems:
        for pr in problems:
            print(pr, file=sys.stderr)
        return 1

    tc_cur = info["toolchain"].get("channel")
    tc_tgt = upstream_tc.get("channel")
    if tc_cur != tc_tgt:
        print(f"NOTE: rust-toolchain.toml differs: Loom={tc_cur!r}, Rune={tc_tgt!r}")

    if args.dry_run:
        import difflib
        print("".join(difflib.unified_diff(old_cargo_text.splitlines(True), new_cargo_text.splitlines(True), "a/Cargo.toml", "b/Cargo.toml")))
        old_snap = PIN_SNAPSHOT.read_text() if PIN_SNAPSHOT.is_file() else ""
        print("".join(difflib.unified_diff(old_snap.splitlines(True), new_snapshot_text.splitlines(True), "a/scripts/rune-Cargo.toml", "b/scripts/rune-Cargo.toml")))
        print(f"DRY RUN OK: manifest valid for Rune {new_rev}")
        return 0

    with open(ROOT / "Cargo.lock", "rb") as f:
        old_lock = tomllib.load(f)
    wanted = {spec.get("package", k) if isinstance(spec, dict) else k for k, spec in upstream_patches.items()}
    specs = cargo_update_specs(old_lock, info["url"], wanted)

    (ROOT / "Cargo.toml").write_text(new_cargo_text)
    PIN_SNAPSHOT.write_text(new_snapshot_text)
    if args.sync_toolchain and tc_tgt and tc_cur != tc_tgt:
        (ROOT / "rust-toolchain.toml").write_text(f'[toolchain]\nchannel = "{tc_tgt}"\n')

    # Update Cargo.lock for Rune crates and patched crates only.
    cmd = ["cargo", "update"]
    for s in specs:
        cmd += ["-p", s]
    if args.offline:
        cmd.append("--offline")
    p = subprocess.run(cmd, cwd=ROOT, env=env)
    if p.returncode != 0:
        print("error: cargo update failed; check Cargo.toml / Cargo.lock diff", file=sys.stderr)
        return p.returncode

    ok_pins, pin_msg = run_pin_check(PIN_SNAPSHOT)
    print(f"Pin verification: {pin_msg}")
    return 0 if ok_pins else 1


def build_loom_binary(env: dict[str, str], target: Path, release: bool) -> Path:
    cmd = ["cargo", "build", "-p", "loom-app"]
    if release:
        cmd += ["--release", "--features", "tooling"]
    p = subprocess.run(cmd, cwd=ROOT, env=env)
    if p.returncode != 0:
        raise RuntimeError(f"{' '.join(cmd)} failed (exit {p.returncode})")
    return target / ("release" if release else "debug") / "loom"


def list_scenes(loom_bin: Path, env: dict[str, str]) -> list[str]:
    p = subprocess.run([str(loom_bin), "--list-scenes"], cwd=ROOT, env=env, capture_output=True, text=True, check=True)
    return [s for s in p.stdout.split() if s and s != "default"]


def cmd_baseline(args: argparse.Namespace) -> int:
    env = load_env(skip_rust_install=False)
    _, target, _ = resolve_paths(env)
    loom_bin = target / ("release" if args.release else "debug") / "loom"
    if not args.no_build:
        loom_bin = build_loom_binary(env, target, args.release)
    elif not loom_bin.is_file():
        print(f"error: {loom_bin} does not exist; omit --no-build", file=sys.stderr)
        return 1

    out_dir = Path(args.out) if args.out else (target / "rune-ingest" / "baseline")
    out_dir.mkdir(parents=True, exist_ok=True)
    scenes = [s.strip() for s in args.scenes.split(",") if s.strip()] if args.scenes else list_scenes(loom_bin, env)
    themes = [t.strip() for t in args.themes.split(",") if t.strip()]

    failures = []
    rendered = []
    for sc in scenes:
        for theme in themes:
            png = out_dir / f"{sc}-{theme}.png"
            tree = out_dir / f"{sc}-{theme}.json"
            p = subprocess.run(
                [str(loom_bin), "--scene", sc, "--snap", str(png), "--tree", str(tree),
                 "--theme", theme, "--settle", "--size", args.size, "--scale", str(args.scale)],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            if p.returncode != 0 or not png.is_file() or not tree.is_file():
                failures.append(f"{sc}/{theme}: exit {p.returncode} {(p.stdout + p.stderr)[-200:]}")
                continue
            t = json.loads(tree.read_text())
            warns = t.get("warnings") or []
            if warns:
                failures.append(f"{sc}/{theme}: {len(warns)} rune warning(s): {warns[:3]}")
            rendered.append({"scene": sc, "theme": theme, "warnings": len(warns), "elements": len(t.get("elements", []))})

    info = current_pin_info()
    git_head = subprocess.check_output(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"], text=True).strip()
    manifest = {
        "created": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "loom_head": git_head,
        "rune_rev": info["rev"],
        "size": args.size,
        "scale": args.scale,
        "themes": themes,
        "scenes": scenes,
        "rendered": len(rendered),
        "failures": failures,
    }
    (out_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Baseline: {len(rendered)} renders across {len(scenes)} scenes -> {out_dir}")
    if failures:
        for f in failures:
            print(f"  FAIL: {f}", file=sys.stderr)
        return 1
    return 0


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def read_png_rgba(path: Path) -> tuple[int, int, bytes]:
    """Decode an 8-bit non-interlaced RGB/RGBA PNG to raw RGBA bytes using Python stdlib."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    pos = 8
    w = h = depth = color_type = interlace = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            w, h, depth, color_type, _comp, _filt, interlace = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat.extend(body)
        elif kind == b"IEND":
            break
        pos += 12 + length
    if depth != 8 or interlace != 0 or color_type not in (2, 6):
        raise ValueError(f"{path}: unsupported PNG format depth={depth} color_type={color_type} interlace={interlace}")
    bpp = 4 if color_type == 6 else 3
    stride = w * bpp
    raw = memoryview(zlib.decompress(bytes(idat)))
    out = bytearray(h * stride)
    prev = memoryview(bytearray(stride))
    for y in range(h):
        in_off = y * (stride + 1)
        ftype = raw[in_off]
        row_in = raw[in_off + 1:in_off + 1 + stride]
        out_off = y * stride
        if ftype == 0:
            out[out_off:out_off + stride] = row_in
        elif ftype == 1:
            row = bytearray(row_in)
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
            out[out_off:out_off + stride] = row
        elif ftype == 2:
            out[out_off:out_off + stride] = bytes((a + b) & 0xFF for a, b in zip(row_in, prev))
        elif ftype == 3:
            row = bytearray(stride)
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row_in[i] + ((left + prev[i]) >> 1)) & 0xFF
            out[out_off:out_off + stride] = row
        elif ftype == 4:
            row = bytearray(stride)
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                up = prev[i]
                up_left = prev[i - bpp] if i >= bpp else 0
                row[i] = (row_in[i] + _paeth(left, up, up_left)) & 0xFF
            out[out_off:out_off + stride] = row
        else:
            raise ValueError(f"{path}: unsupported PNG filter {ftype}")
        prev = memoryview(out)[out_off:out_off + stride]
    if bpp == 4:
        return w, h, bytes(out)
    rgba = bytearray(w * h * 4)
    rgba[0::4] = out[0::3]
    rgba[1::4] = out[1::3]
    rgba[2::4] = out[2::3]
    rgba[3::4] = b"\xff" * (w * h)
    return w, h, bytes(rgba)


def write_png_rgba(path: Path, w: int, h: int, rgba: bytes) -> None:
    def chunk(kind: bytes, payload: bytes) -> bytes:
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)

    stride = w * 4
    scanlines = bytearray((stride + 1) * h)
    for y in range(h):
        scanlines[y * (stride + 1)] = 0
        scanlines[y * (stride + 1) + 1:(y + 1) * (stride + 1)] = rgba[y * stride:(y + 1) * stride]
    compressed = zlib.compress(bytes(scanlines), level=6)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", compressed) + chunk(b"IEND", b""))


def diff_png_files(before: Path, after: Path, threshold: int, diff_out: Path | None) -> dict:
    # Fast byte-exact short-circuit on raw file bytes.
    b_bytes = before.read_bytes()
    a_bytes = after.read_bytes()
    if b_bytes == a_bytes:
        return {"same_bytes": True, "size_mismatch": False, "changed_pct": 0.0, "mean_delta": 0.0, "max_delta": 0}
    bw, bh, brgba = read_png_rgba(before)
    aw, ah, argba = read_png_rgba(after)
    if (bw, bh) != (aw, ah):
        return {"same_bytes": False, "size_mismatch": True, "before_size": [bw, bh], "after_size": [aw, ah], "changed_pct": 100.0, "mean_delta": 255.0, "max_delta": 255}
    if brgba == argba:
        return {"same_bytes": False, "size_mismatch": False, "changed_pct": 0.0, "mean_delta": 0.0, "max_delta": 0}

    total_px = bw * bh
    changed_px = 0
    sum_delta = 0
    max_delta = 0
    heat = bytearray(len(brgba)) if diff_out else None

    for idx in range(0, len(brgba), 4):
        dr = abs(brgba[idx] - argba[idx])
        dg = abs(brgba[idx + 1] - argba[idx + 1])
        db = abs(brgba[idx + 2] - argba[idx + 2])
        da = abs(brgba[idx + 3] - argba[idx + 3])
        dmax = max(dr, dg, db, da)
        if dmax > 0:
            sum_delta += dr + dg + db + da
            if dmax > max_delta:
                max_delta = dmax
            if dmax > threshold:
                changed_px += 1
        if heat is not None:
            if dmax > threshold:
                heat[idx] = min(255, dmax * 4)
                heat[idx + 1] = 0
                heat[idx + 2] = 0
                heat[idx + 3] = 255
            else:
                gray = (brgba[idx] + brgba[idx + 1] + brgba[idx + 2]) // 12
                heat[idx] = gray
                heat[idx + 1] = gray
                heat[idx + 2] = gray
                heat[idx + 3] = 255

    if diff_out is not None and changed_px > 0:
        write_png_rgba(diff_out, bw, bh, bytes(heat))
    return {
        "same_bytes": False,
        "size_mismatch": False,
        "changed_pct": round(100.0 * changed_px / max(total_px, 1), 3),
        "mean_delta": round(sum_delta / max(total_px * 4, 1), 3),
        "max_delta": max_delta,
    }


def diff_trees(before_json: Path, after_json: Path, rect_threshold: float) -> dict:
    bt = json.loads(before_json.read_text())
    at = json.loads(after_json.read_text())

    def index_elements(tree: dict) -> dict[str, dict]:
        counts: dict[str, int] = {}
        out: dict[str, dict] = {}
        for e in tree.get("elements", []):
            k = e.get("key")
            if not k:
                continue
            idx = counts.get(k, 0)
            counts[k] = idx + 1
            out[k if idx == 0 else f"{k}#{idx}"] = e
        return out

    b_map = index_elements(bt)
    a_map = index_elements(at)
    added = sorted(set(a_map) - set(b_map))
    removed = sorted(set(b_map) - set(a_map))
    moved = []
    prop_changes = []
    for k in sorted(set(b_map) & set(a_map)):
        be, ae = b_map[k], a_map[k]
        br, ar = be.get("rect") or [0, 0, 0, 0], ae.get("rect") or [0, 0, 0, 0]
        delta = max(abs(b - a) for b, a in zip(br, ar))
        if delta > rect_threshold:
            moved.append({"key": k, "max_pt": round(delta, 2), "before": br, "after": ar})
        for field in ("text", "text_cut", "label", "help", "focusable", "role"):
            if be.get(field) != ae.get(field):
                prop_changes.append({"key": k, "field": field, "before": be.get(field), "after": ae.get(field)})
    return {
        "before_warnings": bt.get("warnings") or [],
        "after_warnings": at.get("warnings") or [],
        "added_keys": added,
        "removed_keys": removed,
        "moved_rects": moved,
        "prop_changes": prop_changes,
    }


def cmd_diff_scenes(args: argparse.Namespace) -> int:
    before_dir = Path(args.before)
    after_dir = Path(args.after)
    out_dir = Path(args.out) if args.out else None
    if not before_dir.is_dir() or not after_dir.is_dir():
        print(f"error: both --before ({before_dir}) and --after ({after_dir}) must exist", file=sys.stderr)
        return 2

    b_pngs = {p.name: p for p in sorted(before_dir.glob("*.png"))}
    a_pngs = {p.name: p for p in sorted(after_dir.glob("*.png"))}
    missing_in_after = sorted(set(b_pngs) - set(a_pngs))
    added_in_after = sorted(set(a_pngs) - set(b_pngs))

    rows = []
    for name in sorted(set(b_pngs) & set(a_pngs)):
        stem = name[:-4]
        diff_png = (out_dir / "diffs" / f"{stem}-diff.png") if out_dir else None
        px = diff_png_files(b_pngs[name], a_pngs[name], args.pixel_threshold, diff_png)
        bj, aj = before_dir / f"{stem}.json", after_dir / f"{stem}.json"
        tree = diff_trees(bj, aj, args.rect_threshold) if bj.is_file() and aj.is_file() else None
        rows.append({"render": stem, "pixel": px, "tree": tree})

    rows.sort(key=lambda r: (
        r["pixel"]["changed_pct"],
        len((r["tree"] or {}).get("moved_rects", [])),
        len((r["tree"] or {}).get("prop_changes", [])),
    ), reverse=True)

    changed = [r for r in rows if r["pixel"]["changed_pct"] > 0 or (r["tree"] and (r["tree"]["added_keys"] or r["tree"]["removed_keys"] or r["tree"]["moved_rects"] or r["tree"]["prop_changes"] or r["tree"]["after_warnings"]))]
    md = [
        f"# Scene Diff Report: `{before_dir}` -> `{after_dir}`",
        "",
        f"- Compared renders: {len(rows)} ({len(changed)} changed, {len(missing_in_after)} missing, {len(added_in_after)} added)",
        "",
        "| Render | Changed % | Max Δ | Moved rects | Prop Δ | Key + / - | Warnings |",
        "|---|---:|---:|---:|---:|---|---|",
    ]
    for r in (changed or rows[:15]):
        t = r["tree"] or {}
        md.append(
            f"| `{r['render']}` | {r['pixel']['changed_pct']:.3f}% | {r['pixel']['max_delta']} | "
            f"{len(t.get('moved_rects', []))} | {len(t.get('prop_changes', []))} | "
            f"+{len(t.get('added_keys', []))}/-{len(t.get('removed_keys', []))} | {len(t.get('after_warnings', []))} |"
        )
    summary = "\n".join(md) + "\n"
    if out_dir:
        out_dir.mkdir(parents=True, exist_ok=True)
        (out_dir / "diff-report.json").write_text(json.dumps({"missing": missing_in_after, "added": added_in_after, "renders": rows}, indent=2) + "\n")
        (out_dir / "diff-report.md").write_text(summary)
    print(summary, end="")
    return 1 if missing_in_after or any(r["tree"] and r["tree"]["after_warnings"] for r in rows) else 0


def cmd_verify(args: argparse.Namespace) -> int:
    env = load_env(skip_rust_install=False)
    env["GIT_CONFIG_GLOBAL"] = "/dev/null"
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    _, target, _ = resolve_paths(env)
    out_dir = Path(args.out) if args.out else (target / "rune-ingest" / "verify-latest")
    logs = out_dir / "logs"
    logs.mkdir(parents=True, exist_ok=True)

    # Ensure verify & scene_assert see the resolved target dir.
    env["CARGO_TARGET_DIR"] = str(target)
    results: list[dict] = []

    def record(cid: str, ok: bool, detail: str, secs: float) -> None:
        results.append({"id": cid, "status": "PASS" if ok else "FAIL", "detail": detail, "secs": round(secs, 2)})
        mark = "PASS" if ok else "FAIL"
        print(f"{mark:<6} {cid:<28} {detail}", flush=True)

    def run_cmd(cid: str, cmd: str | list[str]) -> bool:
        t0 = time.time()
        shell = isinstance(cmd, str)
        if shell:
            cmd = re.sub(r"\bpython3\b", shlex.quote(sys.executable), cmd)
        p = subprocess.run(cmd, shell=shell, cwd=ROOT, env=env, capture_output=True, text=True, timeout=1800)
        (logs / f"{cid}.log").write_text(p.stdout + p.stderr)
        ok = p.returncode == 0
        tail = (p.stderr or p.stdout).strip().splitlines()
        detail = "ok" if ok else (tail[-1] if tail else f"exit {p.returncode}")[:240]
        record(cid, ok, detail, time.time() - t0)
        return ok

    # 1. Rune pin & lock parity
    if PIN_SNAPSHOT.is_file():
        run_cmd("pins.check", [sys.executable, str(SCRIPTS / "check_rune_pins.py"), "--rune-manifest", str(PIN_SNAPSHOT)])
    else:
        record("pins.check", False, f"missing {PIN_SNAPSHOT.relative_to(ROOT)}", 0.0)

    # 2. Static lints
    for name, script in [
        ("lint.no-glyph-visuals", "scripts/check_no_glyph_visuals.py"),
        ("lint.truncation", "scripts/check_truncation.py"),
        ("lint.tooltips", "scripts/check_tooltips.py"),
        ("lint.state-names", "scripts/check_state_names.py"),
    ]:
        run_cmd(name, [sys.executable, script])

    # 3. Build workspace (debug + optional release tooling)
    run_cmd("build.workspace", ["cargo", "build", "--workspace", "--locked"])
    if args.release:
        run_cmd("build.release-tooling", ["cargo", "build", "--release", "--locked", "-p", "loom-app", "--features", "tooling", "-p", "loomctl"])

    # 4. Workspace test suites (broken out per crate so Rune-crate loom-app results stay distinct)
    if not args.skip_tests:
        crates = ["loom-app"] if args.app_only else ["loom-app", "loom-engine", "loom-fakeagent", "loomctl", "loom-core"]
        for pkg in crates:
            t0 = time.time()
            p = subprocess.run(
                ["cargo", "test", "-p", pkg, "--locked", "--no-fail-fast"],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=1800,
            )
            out = p.stdout + p.stderr
            (logs / f"test.{pkg}.log").write_text(out)
            passed = sum(int(n) for n in re.findall(r"test result: \w+\. (\d+) passed", out))
            failed = sum(int(n) for n in re.findall(r"(\d+) failed", out))
            ok = p.returncode == 0 and passed > 0 and failed == 0
            detail = f"{passed} passed, {failed} failed" if ok or failed else (out.strip().splitlines()[-1] if out.strip() else f"exit {p.returncode}")[:240]
            record(f"test.{pkg}", ok, detail, time.time() - t0)

    # 5. Headless scenes (SCENE_KEYS) + scene_assert.py checks (R1..R6) + M9.strip
    if not args.skip_scenes:
        verify_mod.TARGET = target
        verify_mod.LOOM = target / "debug" / "loom"
        verify_mod.LOOMCTL = target / "debug" / "loomctl"
        # The scene batch runs with env (especially CARGO_TARGET_DIR & GIT_CONFIG_*).
        saved_env = dict(os.environ)
        os.environ.update(env)
        try:
            checks = [c for c in verify_mod.CHECKS if not args.only or re.search(args.only, c[0])]
            # Every scene renders in one process, then each check reads its own files.
            renders = [(arg, "1280x800", theme) for _, _, _, _, kind, arg in checks if kind == "scene" for theme in ("light", "dark")]
            if renders:
                code, out, _, _, scenes_dir, outcomes = verify_mod.run_scene_batch(renders, set(renders), out_dir, logs / "_scene_batch.log")
                batch_err = (out.strip().splitlines() or [f"exit {code}"])[-1][:200]
            for cid, _ms, _feat, _title, kind, arg in checks:
                if kind == "scene":
                    t0 = time.time()
                    st, det, _ = verify_mod.evaluate_scene_from_batch(arg, scenes_dir, True, code == 0, batch_err, outcomes, logs / f"{cid}.log")
                    record(cid, st == "PASS", det, time.time() - t0)
                elif kind == "cmd" and "scene_assert.py" in arg:
                    run_cmd(cid, arg)
                elif cid == "M9.strip":
                    strip_png = out_dir / "open_thread.png"
                    cmd = [
                        str(target / "debug" / "loom"),
                        "--scene", "conversation",
                        "--script", "fixtures/scripts/open_thread.json",
                        "--frames", "156", "--every", "12", "--cols", "5",
                        "--size", "1280x800", "--scale", "1",
                        "--strip", str(strip_png),
                    ]
                    t0 = time.time()
                    p = subprocess.run(cmd, cwd=ROOT, env=env, capture_output=True, text=True, timeout=120)
                    (logs / "M9.strip.log").write_text(p.stdout + p.stderr)
                    ok = p.returncode == 0 and strip_png.is_file() and strip_png.stat().st_size > 200_000
                    det = f"{strip_png.stat().st_size} bytes" if ok else f"strip failed (exit {p.returncode})"
                    record("M9.strip", ok, det, time.time() - t0)
            if args.release:
                rel_png = out_dir / "release-snap.png"
                run_cmd("release.headless-snap", [
                    str(target / "release" / "loom"),
                    "--scene", "conversation",
                    "--snap", str(rel_png),
                    "--size", "1280x800", "--scale", "1",
                ])
        finally:
            os.environ.clear()
            os.environ.update(saved_env)

    pass_n = sum(1 for r in results if r["status"] == "PASS")
    fail_n = sum(1 for r in results if r["status"] == "FAIL")
    summary = {"run": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "rune_rev": current_pin_info()["rev"], "pass": pass_n, "fail": fail_n, "results": results}
    (out_dir / "verify-rune.json").write_text(json.dumps(summary, indent=2) + "\n")
    md_lines = [f"# Loom Rune Compatibility Verify ({summary['run']})", "", f"Rune rev `{summary['rune_rev']}` · **PASS {pass_n} · FAIL {fail_n}**", "", "| Check | Result | Detail |", "|---|---|---|"]
    for r in results:
        md_lines.append(f"| `{r['id']}` | **{r['status']}** | {r['detail'].replace('|', '/')} |")
    (out_dir / "verify-rune.md").write_text("\n".join(md_lines) + "\n")
    print(f"\nverify-rune: PASS {pass_n}  FAIL {fail_n} -> {out_dir / 'verify-rune.md'}")
    return 1 if fail_n else 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n", 1)[0])
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_st = sub.add_parser("status", help="Inspect current Rune pin parity and upstream distance")
    p_st.add_argument("--fetch", action="store_true", help="Fetch upstream dev before comparing")

    p_au = sub.add_parser("audit", help="Summarize upstream Rune changes between pinned rev and target")
    p_au.add_argument("--rev", default=DEFAULT_BRANCH, help="Target upstream branch or commit (default: dev)")
    p_au.add_argument("--offline", action="store_true", help="Use cached Rune mirror or Cargo git db without fetching")
    p_au.add_argument("--json", action="store_true", help="Output JSON instead of Markdown")
    p_au.add_argument("--out", help="Also write the audit report to this path")

    p_bp = sub.add_parser("bump", help="Bump Cargo.toml, scripts/rune-Cargo.toml, and Cargo.lock to a Rune commit")
    p_bp.add_argument("rev", help="Target upstream branch or commit SHA")
    p_bp.add_argument("--offline", action="store_true", help="Use cached Rune mirror and cargo --offline")
    p_bp.add_argument("--dry-run", action="store_true", help="Print Cargo.toml/snapshot diffs without writing")
    p_bp.add_argument("--allow-dirty", action="store_true", help="Allow tracked uncommitted changes")
    p_bp.add_argument("--sync-toolchain", action="store_true", help="Also update rust-toolchain.toml if upstream changed")

    p_bl = sub.add_parser("baseline", help="Render every fixture scene (light + dark PNG and tree JSON)")
    p_bl.add_argument("--out", help="Output directory (default: $CARGO_TARGET_DIR/rune-ingest/baseline)")
    p_bl.add_argument("--scenes", help="Comma-separated scene list (default: all --list-scenes)")
    p_bl.add_argument("--themes", default="light,dark", help="Comma-separated themes (default: light,dark)")
    p_bl.add_argument("--size", default="1280x800", help="Viewport size WxH (default: 1280x800)")
    p_bl.add_argument("--scale", type=int, default=2, help="Device scale factor (default: 2)")
    p_bl.add_argument("--release", action="store_true", help="Build and run release binary with tooling feature")
    p_bl.add_argument("--no-build", action="store_true", help="Reuse existing loom binary")

    p_df = sub.add_parser("diff-scenes", help="Diff two baseline directories (element trees + PNG pixels)")
    p_df.add_argument("--before", required=True, help="Baseline directory before the Rune bump")
    p_df.add_argument("--after", required=True, help="Baseline directory after the Rune bump")
    p_df.add_argument("--out", help="Directory to write diff-report.{md,json} and diff heatmaps")
    p_df.add_argument("--pixel-threshold", type=int, default=4, help="Max per-channel byte delta ignored as AA noise (default: 4)")
    p_df.add_argument("--rect-threshold", type=float, default=0.5, help="Max element rect delta in pt ignored (default: 0.5)")

    p_vf = sub.add_parser("verify", help="Run the self-contained Rune compatibility verification gate")
    p_vf.add_argument("--release", action="store_true", help="Also build release+tooling binary and test headless snap")
    p_vf.add_argument("--app-only", action="store_true", help="Run only loom-app tests (fast Rune iteration loop)")
    p_vf.add_argument("--skip-tests", action="store_true", help="Skip cargo test suites")
    p_vf.add_argument("--skip-scenes", action="store_true", help="Skip headless scene and scene_assert checks")
    p_vf.add_argument("--only", help="Regex filter on scene/scene_assert check IDs")
    p_vf.add_argument("--out", help="Output directory (default: $CARGO_TARGET_DIR/rune-ingest/verify-latest)")

    args = ap.parse_args(argv)
    handlers = {
        "status": cmd_status,
        "audit": cmd_audit,
        "bump": cmd_bump,
        "baseline": cmd_baseline,
        "diff-scenes": cmd_diff_scenes,
        "verify": cmd_verify,
    }
    return handlers[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
