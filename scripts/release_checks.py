#!/usr/bin/env python3
"""Deterministic preflight and postflight checks for Loom releases.

Invoked by both `scripts/release.sh` and the `/release` project skill.
Stdlib-only, fast, and supports `--json` for machine-readable output.

Subcommands:
  preflight     Run docs, changelog/version, stale-photos, and release-notes checks.
  notes         Validate a GitHub Release notes file against docs/release-notes-template.md.
  publish-plan  Resolve the main host checkout, release notes path, Homebrew tap, and exact
                host/Rex-pane commands for one-shot publishing.
  postflight    Validate local /Applications/Loom.app, GitHub Release assets + SHA-256,
                Homebrew cask parity, and update path (loomctl update --check + install.sh).
"""
import argparse
import json
import os
import plistlib
import re
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GH_HOST = "github.com"
GH_REPO = "derektraini/loom"
EXPECTED_BUNDLE_ID = "dev.loom.app"
IMAGE_EXTS = {".png", ".jpg", ".jpeg", ".webp", ".gif"}

WORKSPACE_CRATES = (
    "loom-app",
    "loom-core",
    "loom-engine",
    "loom-fakeagent",
    "loom-genui",
    "loom-playground",
    "loom-term",
    "loomctl",
)
TEAR_HOST_CRATES = ("loom-core", "loom-engine", "loom-fakeagent")

REQUIRED_NOTES_HEADINGS = (
    "## Highlights",
    "## What changed",
    "## Install and upgrade",
    "## Assets and checksums",
    "## Known issues",
)

TEMPLATE_PLACEHOLDERS = (
    "First headline feature",
    "Second headline feature",
    "Third headline feature",
    "One-line release theme naming",
    "Short, user-facing description",
    "Short issue name.",
    "Loom X.Y.Z",
    "vX.Y.Z",
    "YYYY-MM-DD",
    "Built after #NNN",
    "vPREV",
    "CHANGELOG_ANCHOR",
)

SHA_PLACEHOLDERS = (
    "<paste-64-char-sha256>",
    "SHA256_PLACEHOLDER",
)

FENCED_CODE_RE = re.compile(r"```.*?```", re.S)
MD_IMAGE_RE = re.compile(r"!\[[^\]]*\]\(([^)\s]+)\)")
MD_LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
HTML_SRC_RE = re.compile(r'(?:src|srcset)="([^"]+)"')
PR_NUM_RE = re.compile(r"\(#(\d+)\)")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


def _run(cmd, cwd=None, env=None, timeout=30):
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd) if cwd else None,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return proc.returncode, proc.stdout, proc.stderr
    except (OSError, subprocess.TimeoutExpired) as exc:
        return 127, "", str(exc)


def read_workspace_version(root=ROOT):
    toml = root / "Cargo.toml"
    if not toml.is_file():
        return None
    text = toml.read_text(encoding="utf-8", errors="ignore")
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.M)
    return m.group(1) if m else None


def detect_prev_tag(root=ROOT, current_tag=None):
    rc, out, _ = _run(["git", "tag", "-l", "v*", "--sort=-version:refname"], cwd=root)
    if rc != 0:
        return None
    for line in out.splitlines():
        tag = line.strip()
        if tag and tag != current_tag:
            return tag
    return None


def _minor_key(version):
    parts = version.split("-", 1)[0].split(".")
    if len(parts) >= 2 and parts[0].isdigit() and parts[1].isdigit():
        return f"{parts[0]}.{parts[1]}"
    return None


def _finding(severity, kind, file, detail):
    return {"severity": severity, "kind": kind, "file": file, "detail": detail}


def _summarize_check(name, findings, meta=None):
    errors = [f for f in findings if f["severity"] == "error"]
    warnings = [f for f in findings if f["severity"] == "warn"]
    status = "fail" if errors else ("warn" if warnings else "ok")
    res = {
        "name": name,
        "status": status,
        "ok": not errors,
        "errors": len(errors),
        "warnings": len(warnings),
        "findings": findings,
    }
    if meta:
        res["meta"] = meta
    return res


# ── Preflight 1: Docs drift & version references ─────────────────────────────
def check_docs(root=ROOT, version=None, run_docs_cli=True):
    findings = []
    version = (version or read_workspace_version(root) or "").lstrip("v")

    docs_cli = root / "scripts/check_docs_and_cli.py"
    if run_docs_cli and docs_cli.is_file():
        rc, out, err = _run([sys.executable, str(docs_cli), "--json"], cwd=root, timeout=60)
        if rc != 0:
            try:
                data = json.loads(out)
                for it in data.get("issues", []):
                    findings.append(
                        _finding(
                            "error",
                            f"docs_cli:{it.get('kind', 'drift')}",
                            it.get("file", "scripts/check_docs_and_cli.py"),
                            it.get("detail", "docs/CLI drift"),
                        )
                    )
            except json.JSONDecodeError:
                findings.append(
                    _finding(
                        "error",
                        "docs_cli_failed",
                        "scripts/check_docs_and_cli.py",
                        (err or out or f"exited with code {rc}").strip(),
                    )
                )

    if version:
        tag = f"v{version}"
        # README.md version badge & DMG examples.
        readme = root / "README.md"
        if readme.is_file():
            text = readme.read_text(encoding="utf-8", errors="ignore")
            m_badge = re.search(r"`v(\d+\.\d+\.\d+)`", text)
            if m_badge and m_badge.group(1) != version:
                findings.append(
                    _finding(
                        "warn",
                        "readme_version_stale",
                        "README.md",
                        f"header version badge is `v{m_badge.group(1)}`, expected `{tag}`",
                    )
                )
            dmg_versions = sorted(set(re.findall(r"Loom-(\d+\.\d+\.\d+)\.dmg", text)))
            stale_dmgs = [v for v in dmg_versions if v != version]
            if stale_dmgs:
                findings.append(
                    _finding(
                        "warn",
                        "readme_dmg_version_stale",
                        "README.md",
                        f"DMG example references {', '.join(stale_dmgs)}, expected {version}",
                    )
                )

        # docs/install.md version examples.
        install_doc = root / "docs/install.md"
        if install_doc.is_file():
            text = install_doc.read_text(encoding="utf-8", errors="ignore")
            found_tags = sorted(set(re.findall(r"\bv(\d+\.\d+\.\d+)\b", text)))
            stale_tags = [v for v in found_tags if v != version]
            if stale_tags:
                findings.append(
                    _finding(
                        "warn",
                        "install_doc_version_stale",
                        "docs/install.md",
                        f"example release tag(s) {', '.join('v' + v for v in stale_tags)} do not match {tag}",
                    )
                )

        # What's New sheet release key (major.minor).
        whats_new = root / "crates/loom-app/src/view/whats_new.rs"
        mk = _minor_key(version)
        if whats_new.is_file() and mk:
            text = whats_new.read_text(encoding="utf-8", errors="ignore")
            keys = re.findall(r'key:\s*"([^"]+)"', text)
            if mk not in keys:
                findings.append(
                    _finding(
                        "warn",
                        "whats_new_minor_missing",
                        "crates/loom-app/src/view/whats_new.rs",
                        f"RELEASES has keys {keys or ['<none>']}, missing `{mk}` for Loom {version}",
                    )
                )

    return _summarize_check("docs", findings, {"version": version})


# ── Preflight 2: CHANGELOG.md & workspace version alignment ──────────────────
def _lockfile_versions(lock_path, crate_names):
    if not lock_path.is_file():
        return {}
    text = lock_path.read_text(encoding="utf-8", errors="ignore")
    found = {}
    for m in re.finditer(
        r'\[\[package\]\]\s+name\s*=\s*"([^"]+)"\s+version\s*=\s*"([^"]+)"',
        text,
    ):
        name, ver = m.group(1), m.group(2)
        if name in crate_names and name not in found:
            found[name] = ver
    return found


def check_changelog(root=ROOT, version=None, prev_tag=None, strict=False):
    findings = []
    cargo_version = read_workspace_version(root)
    version = (version or cargo_version or "").lstrip("v")
    tag = f"v{version}" if version else None

    if not cargo_version:
        findings.append(_finding("error", "cargo_version_missing", "Cargo.toml", "could not read workspace version"))
    elif version and cargo_version != version:
        findings.append(
            _finding(
                "error",
                "cargo_version_mismatch",
                "Cargo.toml",
                f"workspace version is {cargo_version}, expected {version}",
            )
        )

    if version:
        lock_vers = _lockfile_versions(root / "Cargo.lock", WORKSPACE_CRATES)
        if lock_vers:
            mismatched = [f"{k}={v}" for k, v in sorted(lock_vers.items()) if v != version]
            if mismatched:
                findings.append(
                    _finding(
                        "error",
                        "cargo_lock_mismatch",
                        "Cargo.lock",
                        f"crate version mismatch vs {version}: {', '.join(mismatched)}",
                    )
                )
        tear_lock = root / "tools/tear-hub-host/Cargo.lock"
        if tear_lock.is_file():
            tear_vers = _lockfile_versions(tear_lock, TEAR_HOST_CRATES)
            mismatched = [f"{k}={v}" for k, v in sorted(tear_vers.items()) if v != version]
            if mismatched:
                findings.append(
                    _finding(
                        "error",
                        "tear_lock_mismatch",
                        "tools/tear-hub-host/Cargo.lock",
                        f"crate version mismatch vs {version}: {', '.join(mismatched)}",
                    )
                )

    changelog = root / "CHANGELOG.md"
    section_text = ""
    has_release_section = False
    if not changelog.is_file():
        findings.append(_finding("error", "changelog_missing", "CHANGELOG.md", "CHANGELOG.md not found"))
    else:
        cl_text = changelog.read_text(encoding="utf-8", errors="ignore")
        m_rel = re.search(
            r"^##\s+" + re.escape(version) + r"\s+\((\d{4}-\d{2}-\d{2})\)\s*$",
            cl_text,
            re.M,
        )
        if m_rel:
            has_release_section = True
            start = m_rel.end()
            nxt = re.search(r"^##\s+", cl_text[start:], re.M)
            section_text = cl_text[start : start + nxt.start()] if nxt else cl_text[start:]
            if not re.search(r"^\s*-\s+\S", section_text, re.M):
                findings.append(
                    _finding(
                        "error",
                        "changelog_section_empty",
                        "CHANGELOG.md",
                        f"section `## {version} ({m_rel.group(1)})` has no bullet entries",
                    )
                )
            if not re.search(r"^##\s+Unreleased\b", cl_text[: m_rel.start()], re.M):
                findings.append(
                    _finding(
                        "warn",
                        "changelog_missing_unreleased",
                        "CHANGELOG.md",
                        f"expected an `## Unreleased (on \\`main\\`)` heading above `## {version}`",
                    )
                )
        else:
            sev = "error" if strict else "warn"
            findings.append(
                _finding(
                    sev,
                    "changelog_release_missing",
                    "CHANGELOG.md",
                    f"no `## {version} (YYYY-MM-DD)` heading yet (finalize CHANGELOG.md before publishing)",
                )
            )
            # Fall back to Unreleased section for commit/PR coverage checks.
            m_unrel = re.search(r"^##\s+Unreleased\b.*$", cl_text, re.M)
            if m_unrel:
                start = m_unrel.end()
                nxt = re.search(r"^##\s+", cl_text[start:], re.M)
                section_text = cl_text[start : start + nxt.start()] if nxt else cl_text[start:]

    prev = prev_tag or detect_prev_tag(root, current_tag=tag)
    commits_since = []
    pr_numbers = []
    missing_prs = []
    if prev:
        rc, out, _ = _run(["git", "log", f"{prev}..HEAD", "--format=%s", "--no-merges"], cwd=root)
        if rc == 0:
            commits_since = [l.strip() for l in out.splitlines() if l.strip()]
            pr_numbers = sorted({int(m.group(1)) for line in commits_since for m in PR_NUM_RE.finditer(line)})
            mentioned = {int(n) for n in re.findall(r"#(\d+)", section_text)}
            missing_prs = [n for n in pr_numbers if n not in mentioned]
            if commits_since and not re.search(r"^\s*-\s+\S", section_text, re.M):
                findings.append(
                    _finding(
                        "error" if strict else "warn",
                        "changelog_no_entries_for_commits",
                        "CHANGELOG.md",
                        f"{len(commits_since)} commit(s) since {prev} but no bullet entries in release/Unreleased section",
                    )
                )
            elif missing_prs:
                sample = ", ".join(f"#{n}" for n in missing_prs[:10])
                extra = f" (+{len(missing_prs) - 10} more)" if len(missing_prs) > 10 else ""
                findings.append(
                    _finding(
                        "warn",
                        "changelog_unmentioned_prs",
                        "CHANGELOG.md",
                        f"{len(missing_prs)} PR(s) since {prev} not referenced by #NNN in CHANGELOG section: {sample}{extra}",
                    )
                )

    return _summarize_check(
        "changelog",
        findings,
        {
            "version": version,
            "prev_tag": prev,
            "has_release_section": has_release_section,
            "commits_since_prev": len(commits_since),
            "prs_since_prev": len(pr_numbers),
            "unmentioned_prs": missing_prs[:20],
        },
    )


# ── Preflight 3: Stale photos / screenshots in README.md and docs/ ───────────
def _iter_doc_files(root):
    files = []
    readme = root / "README.md"
    if readme.is_file():
        files.append(readme)
    docs_dir = root / "docs"
    if docs_dir.is_dir():
        files.extend(sorted(docs_dir.rglob("*.md")))
    return files


def check_photos(root=ROOT, prev_tag=None):
    findings = []
    images_dir = root / "docs/images"
    disk_images = set()
    if images_dir.is_dir():
        for p in sorted(images_dir.iterdir()):
            if p.is_file() and p.suffix.lower() in IMAGE_EXTS:
                disk_images.add(p.relative_to(root).as_posix())

    referenced = set()
    broken = []
    for doc in _iter_doc_files(root):
        rel_doc = doc.relative_to(root).as_posix()
        text = FENCED_CODE_RE.sub("", doc.read_text(encoding="utf-8", errors="ignore"))
        targets = MD_IMAGE_RE.findall(text) + HTML_SRC_RE.findall(text) + MD_LINK_RE.findall(text)
        seen = set()
        for target in targets:
            if target in seen or target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            seen.add(target)
            clean = target.split("#", 1)[0].split("?", 1)[0]
            if not clean:
                continue
            if Path(clean).suffix.lower() not in IMAGE_EXTS:
                continue
            resolved = (doc.parent / clean).resolve()
            try:
                rel_img = resolved.relative_to(root.resolve()).as_posix()
            except ValueError:
                rel_img = clean
            if not resolved.is_file():
                broken.append((rel_doc, target))
                findings.append(
                    _finding(
                        "error",
                        "photo_broken_ref",
                        rel_doc,
                        f"broken image reference `{target}` (file not found)",
                    )
                )
            else:
                referenced.add(rel_img)

    # Unreferenced images in docs/images/.
    orphans = sorted(disk_images - referenced)
    for img in orphans:
        findings.append(
            _finding(
                "warn",
                "photo_unreferenced",
                img,
                f"`{img}` is in docs/images/ but not referenced by README.md or docs/*.md",
            )
        )

    # Dark/light pair completeness.
    for img in sorted(disk_images):
        p = Path(img)
        if p.stem.endswith("-dark"):
            twin = str(p.with_name(p.stem[:-5] + "-light" + p.suffix))
            if twin not in disk_images:
                findings.append(
                    _finding(
                        "error",
                        "photo_missing_pair",
                        img,
                        f"missing matching light-mode screenshot `{twin}`",
                    )
                )
        elif p.stem.endswith("-light"):
            twin = str(p.with_name(p.stem[:-6] + "-dark" + p.suffix))
            if twin not in disk_images:
                findings.append(
                    _finding(
                        "error",
                        "photo_missing_pair",
                        img,
                        f"missing matching dark-mode screenshot `{twin}`",
                    )
                )

    # Staleness check: did UI views/theme change more recently than docs/images/ since prev_tag?
    prev = prev_tag or detect_prev_tag(root)
    ui_changed_files = []
    latest_img_ts = None
    latest_ui_ts = None
    if prev and disk_images:
        rc_img, out_img, _ = _run(["git", "log", "-1", "--format=%ct", "--", "docs/images"], cwd=root)
        if rc_img == 0 and out_img.strip().isdigit():
            latest_img_ts = int(out_img.strip())

        ui_paths = ["crates/loom-app/src/view", "crates/loom-app/src/theme.rs", "DESIGN.md"]
        rc_ui, out_ui, _ = _run(["git", "log", "-1", "--format=%ct", "--", *ui_paths], cwd=root)
        if rc_ui == 0 and out_ui.strip().isdigit():
            latest_ui_ts = int(out_ui.strip())

        rc_diff, out_diff, _ = _run(["git", "diff", "--name-only", f"{prev}..HEAD", "--", *ui_paths], cwd=root)
        if rc_diff == 0:
            ui_changed_files = [l.strip() for l in out_diff.splitlines() if l.strip()]

        if ui_changed_files and (latest_img_ts is None or (latest_ui_ts is not None and latest_ui_ts > latest_img_ts)):
            findings.append(
                _finding(
                    "warn",
                    "photos_potentially_stale",
                    "docs/images/",
                    f"{len(ui_changed_files)} UI/theme file(s) changed since {prev} after the last docs/images/ refresh; "
                    "review screenshots and regenerate via docs/README.md#images if visuals changed",
                )
            )

    return _summarize_check(
        "photos",
        findings,
        {
            "images_on_disk": len(disk_images),
            "images_referenced": len(referenced),
            "orphans": orphans,
            "broken": len(broken),
            "ui_files_changed_since_prev": len(ui_changed_files),
            "prev_tag": prev,
        },
    )


# ── Preflight 4: GitHub Release notes completeness ───────────────────────────
def check_notes(root=ROOT, version=None, notes_file=None, sha256=None, strict=False, allow_sha_placeholder=False):
    findings = []
    version = (version or read_workspace_version(root) or "").lstrip("v")
    tag = f"v{version}" if version else ""
    path = Path(notes_file) if notes_file else (root / f".scratch/release-notes-{tag}.md")
    rel_name = str(path)
    try:
        rel_name = path.resolve().relative_to(root.resolve()).as_posix()
    except ValueError:
        pass

    if not path.is_file():
        sev = "error" if strict else "warn"
        findings.append(
            _finding(
                sev,
                "notes_missing",
                rel_name,
                f"release notes file not found; scaffold with `scripts/release-notes.sh {tag} --out .scratch/release-notes-{tag}.md`",
            )
        )
        return _summarize_check("notes", findings, {"path": rel_name, "exists": False})

    text = path.read_text(encoding="utf-8", errors="ignore")
    if not text.strip():
        findings.append(_finding("error", "notes_empty", rel_name, "release notes file is empty"))
        return _summarize_check("notes", findings, {"path": rel_name, "exists": True})

    if version and f"# Loom {version}" not in text:
        findings.append(
            _finding("error", "notes_version_header_missing", rel_name, f"missing `# Loom {version}` title")
        )
    if tag and tag not in text:
        findings.append(
            _finding("error", "notes_tag_missing", rel_name, f"missing release tag `{tag}`")
        )

    for heading in REQUIRED_NOTES_HEADINGS:
        if heading not in text:
            findings.append(
                _finding("error", "notes_section_missing", rel_name, f"missing required section `{heading}`")
            )

    placeholders = TEMPLATE_PLACEHOLDERS if allow_sha_placeholder else (TEMPLATE_PLACEHOLDERS + SHA_PLACEHOLDERS)
    for placeholder in placeholders:
        if placeholder in text:
            findings.append(
                _finding(
                    "error",
                    "notes_placeholder_leftover",
                    rel_name,
                    f"still contains template placeholder `{placeholder}`",
                )
            )

    if version:
        dmg_name = f"Loom-{version}.dmg"
        esc_dmg = re.escape(dmg_name)
        m_sha = re.search(r"\b([0-9a-fA-F]{64})[ \t]+" + esc_dmg + r"\b", text)
        if not m_sha:
            m_sha = re.search(r"\b" + esc_dmg + r"[ \t]+([0-9a-fA-F]{64})\b", text)
        has_sha_placeholder = bool(
            re.search(r"(?:<paste-64-char-sha256>|SHA256_PLACEHOLDER)[ \t]+" + esc_dmg + r"\b", text)
            or re.search(r"\b" + esc_dmg + r"[ \t]+(?:<paste-64-char-sha256>|SHA256_PLACEHOLDER)", text)
        )
        if not m_sha:
            if not (allow_sha_placeholder and has_sha_placeholder):
                sev = "error" if (strict or sha256) else "warn"
                findings.append(
                    _finding(
                        sev,
                        "notes_sha256_missing",
                        rel_name,
                        f"missing `<sha256>  {dmg_name}` checksum line in Assets and checksums",
                    )
                )
        elif sha256 and m_sha.group(1).lower() != sha256.lower():
            findings.append(
                _finding(
                    "error",
                    "notes_sha256_mismatch",
                    rel_name,
                    f"notes SHA-256 ({m_sha.group(1).lower()[:12]}...) does not match built DMG ({sha256.lower()[:12]}...)",
                )
            )

    return _summarize_check("notes", findings, {"path": rel_name, "exists": True})


# ── Postflight 1: Local /Applications/Loom.app updated ───────────────────────
def check_local_app(version, app_path="/Applications/Loom.app", loomctl_bin=None):
    findings = []
    app = Path(app_path)
    plist_path = app / "Contents/Info.plist"
    installed_version = None
    bundle_id = None

    if not app.is_dir():
        findings.append(_finding("error", "local_app_missing", str(app), f"{app} not found"))
    elif not plist_path.is_file():
        findings.append(_finding("error", "local_app_plist_missing", str(plist_path), "Contents/Info.plist missing"))
    else:
        try:
            with plist_path.open("rb") as f:
                info = plistlib.load(f)
            bundle_id = info.get("CFBundleIdentifier")
            installed_version = info.get("CFBundleShortVersionString")
            if bundle_id != EXPECTED_BUNDLE_ID:
                findings.append(
                    _finding(
                        "error",
                        "local_app_bundle_id",
                        str(plist_path),
                        f"CFBundleIdentifier is `{bundle_id}`, expected `{EXPECTED_BUNDLE_ID}`",
                    )
                )
            if installed_version != version:
                findings.append(
                    _finding(
                        "error",
                        "local_app_version_mismatch",
                        str(plist_path),
                        f"installed version is `{installed_version}`, expected `{version}`",
                    )
                )
        except Exception as exc:
            findings.append(_finding("error", "local_app_plist_invalid", str(plist_path), str(exc)))

    ctl = loomctl_bin or str(app / "Contents/MacOS/loomctl")
    if Path(ctl).is_file() or shutil.which(ctl):
        rc, out, err = _run([ctl, "--version"])
        if rc != 0:
            findings.append(_finding("warn", "loomctl_version_failed", ctl, (err or out or f"exit {rc}").strip()))
        elif version not in out:
            findings.append(
                _finding(
                    "error",
                    "loomctl_version_mismatch",
                    ctl,
                    f"`loomctl --version` reported `{out.strip()}`, expected `{version}`",
                )
            )

    return _summarize_check(
        "local_app",
        findings,
        {"app_path": str(app), "bundle_id": bundle_id, "installed_version": installed_version},
    )


# ── Postflight 2: Published GitHub Release assets + SHA-256 ──────────────────
def check_github_release(version, release_json_path=None, skip_network=False):
    findings = []
    tag = f"v{version}"
    dmg_name = f"Loom-{version}.dmg"
    sha_name = f"{dmg_name}.sha256"

    data = None
    if release_json_path:
        p = Path(release_json_path)
        if not p.is_file():
            findings.append(_finding("error", "release_json_missing", str(p), "release JSON file not found"))
            return _summarize_check("github_release", findings)
        data = json.loads(p.read_text(encoding="utf-8"))
    elif skip_network:
        findings.append(_finding("warn", "github_release_skipped", tag, "skipped (--skip-network)"))
        return _summarize_check("github_release", findings, {"skipped": True})
    else:
        env = dict(os.environ, GH_HOST=GH_HOST)
        rc, out, err = _run(
            [
                "gh",
                "release",
                "view",
                tag,
                "--repo",
                GH_REPO,
                "--json",
                "tagName,isDraft,isPrerelease,assets,body,url",
            ],
            env=env,
            timeout=30,
        )
        if rc != 0:
            findings.append(
                _finding(
                    "error",
                    "github_release_missing",
                    f"{GH_HOST}/{GH_REPO}@{tag}",
                    (err or out or f"gh release view exited {rc}").strip(),
                )
            )
            return _summarize_check("github_release", findings)
        data = json.loads(out)

    if data.get("tagName") != tag:
        findings.append(
            _finding("error", "release_tag_mismatch", tag, f"release tagName is `{data.get('tagName')}`, expected `{tag}`")
        )
    if data.get("isDraft"):
        findings.append(_finding("error", "release_is_draft", tag, "GitHub Release is still a draft"))

    assets = data.get("assets") or []
    dmg_asset = next((a for a in assets if a.get("name") == dmg_name), None)
    sha_asset = next((a for a in assets if a.get("name") == sha_name), None)

    dmg_asset_id = None
    if not dmg_asset:
        findings.append(_finding("error", "release_dmg_missing", tag, f"missing release asset `{dmg_name}`"))
    else:
        if (dmg_asset.get("size") or 0) <= 0:
            findings.append(_finding("error", "release_dmg_empty", dmg_name, "DMG asset has 0 bytes"))
        m_id = re.search(r"/releases/assets/(\d+)$", dmg_asset.get("apiUrl") or "")
        if m_id:
            dmg_asset_id = m_id.group(1)
        else:
            findings.append(
                _finding("error", "release_dmg_id_missing", dmg_name, f"could not parse asset id from `{dmg_asset.get('apiUrl')}`")
            )

    sha_asset_id = None
    asset_sha256 = None
    if not sha_asset:
        findings.append(_finding("error", "release_sha_asset_missing", tag, f"missing release asset `{sha_name}`"))
    else:
        m_sid = re.search(r"/releases/assets/(\d+)$", sha_asset.get("apiUrl") or "")
        if m_sid:
            sha_asset_id = m_sid.group(1)
        if sha_asset.get("sha256_content"):
            asset_sha256 = sha_asset["sha256_content"].split()[0].lower()
        elif sha_asset_id and not release_json_path and not skip_network:
            env = dict(os.environ, GH_HOST=GH_HOST)
            rc, out, _ = _run(
                ["gh", "api", "-H", "Accept: application/octet-stream", f"repos/{GH_REPO}/releases/assets/{sha_asset_id}"],
                env=env,
                timeout=30,
            )
            if rc == 0 and out.strip():
                asset_sha256 = out.strip().split()[0].lower()

    body = data.get("body") or ""
    m_body_sha = re.search(r"\b([0-9a-fA-F]{64})[ \t]+" + re.escape(dmg_name) + r"\b", body)
    body_sha256 = m_body_sha.group(1).lower() if m_body_sha else None
    if not body_sha256:
        findings.append(
            _finding("error", "release_body_sha_missing", tag, f"release body missing `<sha256>  {dmg_name}` line")
        )

    if asset_sha256 and not SHA256_RE.match(asset_sha256):
        findings.append(_finding("error", "release_sha_asset_invalid", sha_name, f"invalid SHA-256 `{asset_sha256}`"))
        asset_sha256 = None

    if asset_sha256 and body_sha256 and asset_sha256 != body_sha256:
        findings.append(
            _finding(
                "error",
                "release_sha_mismatch",
                tag,
                f".sha256 asset ({asset_sha256[:12]}...) does not match release body ({body_sha256[:12]}...)",
            )
        )

    resolved_sha = asset_sha256 or body_sha256
    return _summarize_check(
        "github_release",
        findings,
        {"tag": tag, "dmg_asset_id": dmg_asset_id, "sha256": resolved_sha},
    )


# ── Postflight 3: Homebrew cask parity ───────────────────────────────────────
def check_cask(root=ROOT, version=None, cask_path=None, tap_path=None, expected_sha256=None, expected_asset_id=None):
    findings = []
    cask = Path(cask_path) if cask_path else (root / "Casks/loom-studio.rb")
    if not cask.is_file():
        findings.append(_finding("error", "cask_missing", str(cask), "Casks/loom-studio.rb not found"))
        return _summarize_check("cask", findings)

    text = cask.read_text(encoding="utf-8", errors="ignore")
    m_ver = re.search(r'^\s*version\s+"([^"]+)"', text, re.M)
    m_sha = re.search(r'^\s*sha256\s+"([^"]+)"', text, re.M)
    m_id = re.search(r"/releases/assets/(\d+)", text)

    cask_ver = m_ver.group(1) if m_ver else None
    cask_sha = m_sha.group(1).lower() if m_sha else None
    cask_id = m_id.group(1) if m_id else None

    if version and cask_ver != version:
        findings.append(
            _finding("error", "cask_version_mismatch", str(cask), f"cask version is `{cask_ver}`, expected `{version}`")
        )
    if not cask_sha or not SHA256_RE.match(cask_sha):
        findings.append(_finding("error", "cask_sha_invalid", str(cask), f"invalid cask sha256 `{cask_sha}`"))
    elif expected_sha256 and cask_sha != expected_sha256.lower():
        findings.append(
            _finding(
                "error",
                "cask_sha_mismatch",
                str(cask),
                f"cask sha256 ({cask_sha[:12]}...) does not match GitHub Release ({expected_sha256.lower()[:12]}...)",
            )
        )
    if not cask_id:
        findings.append(_finding("error", "cask_asset_id_missing", str(cask), "no /releases/assets/<id> URL found"))
    elif expected_asset_id and cask_id != str(expected_asset_id):
        findings.append(
            _finding(
                "error",
                "cask_asset_id_mismatch",
                str(cask),
                f"cask asset id `{cask_id}` does not match GitHub Release DMG asset id `{expected_asset_id}`",
            )
        )

    if tap_path:
        tap_cask = Path(tap_path) / "Casks/loom-studio.rb"
        if not tap_cask.is_file():
            findings.append(_finding("error", "tap_cask_missing", str(tap_cask), "tap Casks/loom-studio.rb not found"))
        elif tap_cask.read_text(encoding="utf-8", errors="ignore") != text:
            findings.append(
                _finding("error", "tap_cask_drift", str(tap_cask), "tap Casks/loom-studio.rb differs from repo Casks/loom-studio.rb")
            )

    return _summarize_check(
        "cask",
        findings,
        {"version": cask_ver, "sha256": cask_sha, "asset_id": cask_id},
    )


# ── Postflight 4: Update path for other users (loomctl update + install.sh) ──
def check_update_path(root=ROOT, version=None, app_path="/Applications/Loom.app", loomctl_bin=None, skip_network=False):
    findings = []
    install_sh = root / "scripts/install.sh"
    if not install_sh.is_file():
        findings.append(_finding("error", "install_sh_missing", "scripts/install.sh", "scripts/install.sh not found"))
    else:
        rc, _, err = _run(["bash", "-n", str(install_sh)], cwd=root)
        if rc != 0:
            findings.append(_finding("error", "install_sh_syntax", "scripts/install.sh", err.strip()))
        text = install_sh.read_text(encoding="utf-8", errors="ignore")
        if f'GH_HOST_NAME="{GH_HOST}"' not in text or f'GH_REPO="{GH_REPO}"' not in text:
            findings.append(
                _finding(
                    "error",
                    "install_sh_repo_mismatch",
                    "scripts/install.sh",
                    f"expected GH_HOST_NAME={GH_HOST} and GH_REPO={GH_REPO}",
                )
            )

    update_check_meta = None
    if not skip_network:
        ctl = loomctl_bin or shutil.which("loomctl") or str(Path(app_path) / "Contents/MacOS/loomctl")
        if not (Path(ctl).is_file() or shutil.which(ctl)):
            findings.append(_finding("warn", "loomctl_not_found", str(ctl), "loomctl binary not found for update --check"))
        else:
            rc, out, err = _run([ctl, "update", "--check", "--app", str(app_path), "--json"], timeout=30)
            if rc != 0:
                findings.append(
                    _finding("error", "loomctl_update_check_failed", ctl, (err or out or f"exit {rc}").strip())
                )
            else:
                try:
                    data = json.loads(out)
                    update_check_meta = data
                    latest = (data.get("latest") or data.get("target_version") or data.get("latest_version") or "").lstrip("v")
                    if version and latest and latest != version:
                        findings.append(
                            _finding(
                                "error",
                                "loomctl_update_version_mismatch",
                                ctl,
                                f"`loomctl update --check` resolved `{latest}`, expected `{version}`",
                            )
                        )
                except json.JSONDecodeError:
                    findings.append(
                        _finding("warn", "loomctl_update_non_json", ctl, f"non-JSON output from update --check: {out[:120]}")
                    )

    return _summarize_check("update_path", findings, {"loomctl_update_check": update_check_meta})


# ── Host / Rex-pane one-shot publish plan ────────────────────────────────────
def resolve_main_checkout(root=ROOT):
    """Return the main git checkout path (first worktree entry), falling back to root."""
    resolved_root = Path(root).resolve()
    rc, out, _ = _run(["git", "worktree", "list", "--porcelain"], cwd=resolved_root)
    if rc == 0:
        for line in out.splitlines():
            if line.startswith("worktree "):
                candidate = Path(line[len("worktree ") :].strip())
                if candidate.is_dir():
                    return candidate.resolve()
    return resolved_root


def build_publish_plan(root=ROOT, version=None, notes_file=None, tap_path=None, strict=False):
    """Resolve host checkout, notes file, tap path, and exact Rex-pane publish commands."""
    findings = []
    current_checkout = Path(root).resolve()
    main_checkout = resolve_main_checkout(current_checkout)
    is_worktree = current_checkout != main_checkout

    version = (version or read_workspace_version(current_checkout) or "").lstrip("v")
    if not version or not re.match(r"^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$", version):
        findings.append(
            _finding(
                "error",
                "publish_plan_invalid_version",
                "Cargo.toml",
                f"invalid or missing semver version `{version}`",
            )
        )
    tag = f"v{version}" if version else "v0.0.0"

    if not main_checkout.is_dir():
        findings.append(
            _finding(
                "error",
                "publish_plan_main_checkout_missing",
                str(main_checkout),
                "resolved main checkout directory does not exist",
            )
        )

    # Resolve release notes file: explicit path > current checkout .scratch > main checkout .scratch.
    if notes_file:
        p = Path(notes_file)
        resolved_notes = (p if p.is_absolute() else (current_checkout / p)).resolve()
    else:
        cur_notes = current_checkout / f".scratch/release-notes-{tag}.md"
        main_notes = main_checkout / f".scratch/release-notes-{tag}.md"
        resolved_notes = cur_notes.resolve() if cur_notes.is_file() else main_notes.resolve()

    notes_exists = resolved_notes.is_file()
    if not notes_exists:
        findings.append(
            _finding(
                "error" if strict else "warn",
                "publish_plan_notes_missing",
                str(resolved_notes),
                f"release notes file not found; scaffold with `scripts/release-notes.sh {tag} --out .scratch/release-notes-{tag}.md`",
            )
        )

    # Resolve Homebrew tap clone.
    resolved_tap = None
    if tap_path:
        p = Path(tap_path).expanduser().resolve()
        if (p / "Casks").is_dir():
            resolved_tap = p
        else:
            findings.append(
                _finding(
                    "error",
                    "publish_plan_tap_invalid",
                    str(p),
                    f"Homebrew tap Casks directory not found at {p / 'Casks'}",
                )
            )
    else:
        default_tap = (Path.home() / "Developer/homebrew-tap").resolve()
        if (default_tap / "Casks").is_dir():
            resolved_tap = default_tap
        else:
            findings.append(
                _finding(
                    "warn",
                    "publish_plan_tap_not_found",
                    str(default_tap),
                    "default Homebrew tap clone not found; pass `--tap <path>` if syncing derektraini/homebrew-tap",
                )
            )

    q_notes = shlex.quote(str(resolved_notes))
    tap_flag = f" --tap {shlex.quote(str(resolved_tap))}" if resolved_tap else ""
    cask_msg = shlex.quote(f"chore(cask): update loom-studio cask to {tag}")
    postflight_cmd = f"python3 scripts/release_checks.py postflight --version {shlex.quote(version)}{tap_flag}"
    update_local_cmd = f"loomctl update {shlex.quote(tag)}"
    deferred_update_cmd = (
        "while loomctl status 2>/dev/null | grep -Eq '[[:space:]](Working|Queued|Merging)[[:space:]]'; "
        f"do sleep 2; done && {update_local_cmd} && {postflight_cmd}"
    )

    commands = {
        "sync_main": (
            'test -z "$(git status --porcelain)" '
            "&& git fetch origin main --tags "
            "&& git switch main "
            "&& git merge --ff-only origin/main"
        ),
        "dry_run": f"scripts/release.sh --dry-run --skip-gate --notes-file {q_notes}",
        "publish": f"scripts/release.sh --skip-gate --no-build --notes-file {q_notes}{tap_flag}",
        "resume": f"scripts/release.sh --resume --skip-gate --no-build --notes-file {q_notes}{tap_flag}",
        "commit_cask_loom": (
            f"git add Casks/loom-studio.rb && git commit -m {cask_msg} && git push origin main"
        ),
        "update_local": update_local_cmd,
        "deferred_update_local": deferred_update_cmd,
        "postflight": postflight_cmd,
    }
    if resolved_tap:
        q_tap = shlex.quote(str(resolved_tap))
        commands["commit_cask_tap"] = (
            f"git -C {q_tap} add Casks/loom-studio.rb "
            f"&& git -C {q_tap} commit -m {cask_msg} "
            f"&& git -C {q_tap} push origin main"
        )

    plan = {
        "version": version,
        "tag": tag,
        "is_worktree": is_worktree,
        "current_checkout": str(current_checkout),
        "main_checkout": str(main_checkout),
        "notes_file": str(resolved_notes),
        "notes_file_exists": notes_exists,
        "tap_path": str(resolved_tap) if resolved_tap else None,
        "commands": commands,
    }
    return _summarize_check("publish_plan", findings, plan)


def _emit(payload, as_json):
    if as_json:
        print(json.dumps(payload, indent=2))
        return
    overall = "OK" if payload["ok"] else "FAILED"
    print(f"release_checks ({payload['command']}): {overall} (version={payload.get('version') or '?'})")
    for chk in payload["checks"]:
        badge = chk["status"].upper()
        print(f"  [{badge:4s}] {chk['name']}: {chk['errors']} error(s), {chk['warnings']} warning(s)")
        for f in chk["findings"]:
            print(f"         - ({f['severity']}) [{f['kind']}] {f['file']}: {f['detail']}")
    plan = payload.get("plan")
    if plan:
        print(f"  main_checkout: {plan['main_checkout']} (worktree={plan['is_worktree']})")
        print(f"  notes_file:    {plan['notes_file']} (exists={plan['notes_file_exists']})")
        print(f"  tap_path:      {plan['tap_path'] or '<none>'}")
        for key, cmd in plan["commands"].items():
            print(f"  cmd.{key}: {cmd}")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="command", required=True)

    p_pre = sub.add_parser("preflight", help="Run docs, changelog, stale-photos, and release-notes checks")
    p_pre.add_argument("--version", help="Target semver (defaults to Cargo.toml workspace version)")
    p_pre.add_argument("--prev", help="Previous release tag (defaults to latest v* tag)")
    p_pre.add_argument("--notes-file", help="Path to GitHub Release notes markdown file")
    p_pre.add_argument("--sha256", help="Expected 64-char DMG SHA-256")
    p_pre.add_argument("--strict", action="store_true", help="Fail if CHANGELOG release section or notes file is missing")
    p_pre.add_argument("--allow-sha-placeholder", action="store_true", help="Allow SHA256_PLACEHOLDER / <paste-64-char-sha256> before DMG build")
    p_pre.add_argument("--json", action="store_true", help="Emit JSON output")

    p_notes = sub.add_parser("notes", help="Validate a GitHub Release notes file")
    p_notes.add_argument("--version", help="Target semver (defaults to Cargo.toml workspace version)")
    p_notes.add_argument("--notes-file", required=True, help="Path to release notes markdown file")
    p_notes.add_argument("--sha256", help="Expected 64-char DMG SHA-256")
    p_notes.add_argument("--strict", action="store_true", help="Require checksum line even without --sha256")
    p_notes.add_argument("--allow-sha-placeholder", action="store_true", help="Allow SHA256_PLACEHOLDER / <paste-64-char-sha256> before DMG build")
    p_notes.add_argument("--json", action="store_true", help="Emit JSON output")

    p_plan = sub.add_parser("publish-plan", help="Resolve main checkout, paths, and exact host/Rex-pane publish commands")
    p_plan.add_argument("--version", help="Target semver (defaults to Cargo.toml workspace version)")
    p_plan.add_argument("--notes-file", help="Path to release notes markdown file")
    p_plan.add_argument("--tap", help="Path to local derektraini/homebrew-tap clone")
    p_plan.add_argument("--strict", action="store_true", help="Fail if the release notes file does not exist yet")
    p_plan.add_argument("--json", action="store_true", help="Emit JSON output")

    p_post = sub.add_parser("postflight", help="Validate local app, GitHub Release, Homebrew cask, and update path")
    p_post.add_argument("--version", help="Target semver (defaults to Cargo.toml workspace version)")
    p_post.add_argument("--app", default="/Applications/Loom.app", help="Local Loom.app path")
    p_post.add_argument("--cask", help="Path to Casks/loom-studio.rb")
    p_post.add_argument("--tap", help="Path to local derektraini/homebrew-tap clone")
    p_post.add_argument("--release-json", help="Path to cached gh release view JSON (for offline verification/tests)")
    p_post.add_argument("--loomctl", help="Path to loomctl binary")
    p_post.add_argument("--skip-network", action="store_true", help="Skip gh release view and loomctl update --check")
    p_post.add_argument("--json", action="store_true", help="Emit JSON output")

    args = ap.parse_args(argv)
    version = (args.version or read_workspace_version(ROOT) or "").lstrip("v")
    plan_meta = None

    if args.command == "preflight":
        checks = [
            check_docs(ROOT, version=version),
            check_changelog(ROOT, version=version, prev_tag=args.prev, strict=args.strict),
            check_photos(ROOT, prev_tag=args.prev),
            check_notes(
                ROOT,
                version=version,
                notes_file=args.notes_file,
                sha256=args.sha256,
                strict=args.strict,
                allow_sha_placeholder=args.allow_sha_placeholder,
            ),
        ]
    elif args.command == "notes":
        checks = [
            check_notes(
                ROOT,
                version=version,
                notes_file=args.notes_file,
                sha256=args.sha256,
                strict=args.strict,
                allow_sha_placeholder=args.allow_sha_placeholder,
            ),
        ]
    elif args.command == "publish-plan":
        plan_chk = build_publish_plan(
            ROOT,
            version=version,
            notes_file=args.notes_file,
            tap_path=args.tap,
            strict=args.strict,
        )
        plan_meta = plan_chk.get("meta")
        checks = [plan_chk]
    else:
        rel_chk = check_github_release(version, release_json_path=args.release_json, skip_network=args.skip_network)
        rel_meta = rel_chk.get("meta") or {}
        checks = [
            check_local_app(version, app_path=args.app, loomctl_bin=args.loomctl),
            rel_chk,
            check_cask(
                ROOT,
                version=version,
                cask_path=args.cask,
                tap_path=args.tap,
                expected_sha256=rel_meta.get("sha256"),
                expected_asset_id=rel_meta.get("dmg_asset_id"),
            ),
            check_update_path(
                ROOT,
                version=version,
                app_path=args.app,
                loomctl_bin=args.loomctl,
                skip_network=args.skip_network,
            ),
        ]

    ok = all(c["ok"] for c in checks)
    payload = {"command": args.command, "version": version, "ok": ok, "checks": checks}
    if plan_meta is not None:
        payload["plan"] = plan_meta
    _emit(payload, args.json)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
