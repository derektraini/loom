#!/usr/bin/env python3
"""Guardrail: docs and CLI tooling stay in step with the workspace.

Checks (fast, stdlib-only, deterministic):
  1. Every crate's top-level `mod` / `pub mod` (in src/lib.rs or src/main.rs) and every
     `tests/*.rs` target is named in `crates/<crate>/README.md` (plus `cmd/*.rs` in loomctl).
  2. Every `scripts/check_*.py` (except opt-in checks) is registered in
     `bin/agent-cli`'s `STATIC_CHECKS`.
  3. Every `docs/*.md` (other than `README.md`) is linked in `docs/README.md`.
  4. `docs/rune-cheatsheet.md` header rev matches `Cargo.toml`'s pinned Rune rev prefix.
  5. Every `bin/agent-cli` subcommand is documented in `CONTRIBUTING.md`.
  6. Every key prefix in `scripts/verify.py`'s `SCENE_KEYS` is documented in `docs/keys.md`.
  7. No `.key(...)` string/format literal in `crates/loom-app/src/` contains `'/'`.
  8. Every local file link (Markdown `[...](path)` and HTML `src`/`srcset`) in root `README.md` exists.
  9. `loomctl_doc_commands`: every `loomctl <cmd>` in docs is a valid `COMMANDS` entry in `crates/loomctl/src/main.rs`.
 10. `markdown_broken_links`: every local file link in tracked docs and root markdown files exists.
 11. `doc_over_budget`: each root doc in `DOC_BYTE_BUDGETS` stays within its byte ceiling.

Pass `--json` for machine-readable output.
"""
import argparse
import ast
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Check scripts intentionally excluded from the default STATIC_CHECKS pass:
# - check_binary_size.py: opt-in (`agent-cli checks --binary-size`), measures release binaries.
# - check_mbt_corpus.py: runs in `scripts/verify.py` (`M0.mbt-corpus`, after `M0.build`) and via `agent-cli checks --mbt-corpus`.
OPT_IN_CHECKS = {"check_binary_size.py", "check_mbt_corpus.py"}

# Byte ceilings for agent-read root docs so context stays bounded.
DOC_BYTE_BUDGETS = {
    "AGENTS.md": 4096,
    "CONTRIBUTING.md": 24576,
    "PRODUCT.md": 14336,
    "STATUS.md": 65536,
}


def check_doc_byte_budgets(root=ROOT, budgets=None):
    issues = []
    caps = DOC_BYTE_BUDGETS if budgets is None else budgets
    for rel, cap in sorted(caps.items()):
        p = root / rel
        if not p.is_file():
            continue
        size = p.stat().st_size
        if size > cap:
            issues.append({
                "kind": "doc_over_budget",
                "file": rel,
                "item": str(size),
                "detail": f"`{rel}` is {size} bytes (budget {cap}); trim or archive old entries",
            })
    return issues


def check_crate_readmes():
    issues = []
    for cdir in sorted((ROOT / "crates").iterdir()):
        if not cdir.is_dir():
            continue
        readme = cdir / "README.md"
        if not readme.is_file():
            issues.append({"kind": "crate_readme_missing", "file": str(readme.relative_to(ROOT)), "detail": "missing crate README.md"})
            continue
        text = readme.read_text(errors="ignore")
        rel_readme = str(readme.relative_to(ROOT))

        # Top-level modules declared in src/lib.rs and src/main.rs.
        mods = set()
        for entry in (cdir / "src/lib.rs", cdir / "src/main.rs"):
            if entry.is_file():
                for m in re.finditer(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([a-zA-Z0-9_]+)\s*;", entry.read_text(errors="ignore"), re.M):
                    mods.add(m.group(1))
        for mod in sorted(mods):
            is_dir = (cdir / "src" / mod).is_dir()
            patterns = [f"`{mod}.rs`", f"`{mod}/`", f"`{mod}/mod.rs`"] if is_dir else [f"`{mod}.rs`"]
            if not any(p in text for p in patterns):
                expected = f"`{mod}/`" if is_dir else f"`{mod}.rs`"
                issues.append({"kind": "crate_mod_undocumented", "file": rel_readme, "item": mod, "detail": f"missing top-level module {expected}"})

        # loomctl subcommand modules under src/cmd/*.rs.
        cmd_dir = cdir / "src/cmd"
        if cmd_dir.is_dir():
            for p in sorted(cmd_dir.glob("*.rs")):
                if p.name == "mod.rs":
                    continue
                needle = f"`cmd/{p.name}`"
                if needle not in text:
                    issues.append({"kind": "loomctl_cmd_undocumented", "file": rel_readme, "item": p.stem, "detail": f"missing subcommand module {needle}"})

        # Integration test targets under tests/*.rs.
        tdir = cdir / "tests"
        if tdir.is_dir():
            for p in sorted(tdir.glob("*.rs")):
                if f"`tests/{p.name}`" not in text and f"`{p.name}`" not in text:
                    issues.append({"kind": "crate_test_undocumented", "file": rel_readme, "item": p.stem, "detail": f"missing test target `tests/{p.name}`"})
    return issues


def check_static_checks_wired():
    issues = []
    cli_path = ROOT / "bin/agent-cli"
    cli_text = cli_path.read_text(errors="ignore")
    for p in sorted((ROOT / "scripts").glob("check_*.py")):
        if p.name in OPT_IN_CHECKS:
            continue
        if f"scripts/{p.name}" not in cli_text:
            issues.append({"kind": "check_not_wired", "file": "bin/agent-cli", "item": p.name, "detail": f"`scripts/{p.name}` is not registered in STATIC_CHECKS"})
    return issues


def check_docs_readme():
    issues = []
    readme = ROOT / "docs/README.md"
    text = readme.read_text(errors="ignore")
    for p in sorted((ROOT / "docs").glob("*.md")):
        if p.name == "README.md":
            continue
        if f"({p.name})" not in text:
            issues.append({"kind": "doc_unlinked", "file": "docs/README.md", "item": p.name, "detail": f"docs/{p.name} is not linked"})
    rdir = ROOT / "docs/research"
    if rdir.is_dir():
        for p in sorted(rdir.glob("*.md")):
            rel = f"research/{p.name}"
            if f"({rel})" not in text:
                issues.append({"kind": "doc_unlinked", "file": "docs/README.md", "item": rel, "detail": f"docs/{rel} is not linked"})
    return issues


def check_rune_cheatsheet_rev():
    issues = []
    toml = (ROOT / "Cargo.toml").read_text(errors="ignore")
    m = re.search(r'rune\s*=\s*\{[^}]*rev\s*=\s*"([0-9a-f]+)"', toml)
    if not m:
        return issues
    pinned = m.group(1)
    sheet = ROOT / "docs/rune-cheatsheet.md"
    if not sheet.is_file():
        return issues
    first = sheet.read_text(errors="ignore").splitlines()[0] if sheet.stat().st_size else ""
    hm = re.search(r"\brev\s+([0-9a-f]+)\b", first)
    if not hm or not pinned.startswith(hm.group(1)):
        found = hm.group(1) if hm else "<none>"
        issues.append({"kind": "rune_cheatsheet_stale", "file": "docs/rune-cheatsheet.md", "item": found, "detail": f"header rev {found} does not match Cargo.toml {pinned[:8]}"})
    return issues


def check_agent_cli_contributing():
    issues = []
    cli_text = (ROOT / "bin/agent-cli").read_text(errors="ignore")
    contrib = (ROOT / "CONTRIBUTING.md").read_text(errors="ignore")
    subcmds = re.findall(r'sub\.add_parser\(\s*"([a-z0-9_-]+)"', cli_text)
    for name in subcmds:
        if f"agent-cli {name}" not in contrib:
            issues.append({"kind": "cli_subcmd_undocumented", "file": "CONTRIBUTING.md", "item": name, "detail": f"`./bin/agent-cli {name}` is not documented in CONTRIBUTING.md"})
    return issues


def _extract_scene_keys():
    """Parse SCENE_KEYS dict literal from scripts/verify.py using AST (no code execution)."""
    tree = ast.parse((ROOT / "scripts/verify.py").read_text(errors="ignore"))
    for node in tree.body:
        if isinstance(node, ast.Assign):
            for target in node.targets:
                if isinstance(target, ast.Name) and target.id == "SCENE_KEYS":
                    return ast.literal_eval(node.value)
    return {}


def _docs_key_tokens(keys_md_text):
    """Collect backticked key names and prefix stems from docs/keys.md."""
    # Remove multi-backtick spans (e.g. ```` ```openui ````) so single-backtick scanning stays aligned.
    cleaned = re.sub(r"`{2,}[^`]*`{2,}", " ", keys_md_text)
    exact = set()
    prefixes = set()
    for tok in re.findall(r"(?<!`)`([^`\n]+)`(?!`)", cleaned):
        exact.add(tok)
        # Parameterized key like `project:<slug>`, `perm:<req>:scope`, `<key>-dialog`.
        for sep in ("<", "{"):
            if sep in tok:
                head = tok.split(sep, 1)[0]
                if head and not head.startswith(":"):
                    prefixes.add(head)
        if tok.startswith("<") and ">" in tok:
            tail = tok.split(">", 1)[1]
            if tail.startswith("-"):
                prefixes.add(tail)  # suffix form like `-dialog`
        # Keys documented with child suffixes (`foo` with `:bar`) — prefix `foo:` is covered.
        if ":" not in tok and "-" in tok:
            prefixes.add(tok + ":")
    return exact, prefixes


def check_scene_keys_documented():
    issues = []
    keys_md = (ROOT / "docs/keys.md").read_text(errors="ignore")
    exact, prefixes = _docs_key_tokens(keys_md)
    scene_keys = _extract_scene_keys()
    missing = {}
    for scene, keys in scene_keys.items():
        for k in keys:
            if k in exact:
                continue
            if any((p.startswith("-") and k.endswith(p)) or (not p.startswith("-") and k.startswith(p)) for p in prefixes):
                continue
            # Deliberately loose fallback: allow `<stem>:...` when `<stem>` itself appears
            # backticked in docs/keys.md (e.g. `entry` covering `entry:2:openui:0`). Keeps false
            # positives near zero while still catching brand-new key families.
            stem = k.split(":", 1)[0]
            if stem in exact:
                continue
            missing.setdefault(k, []).append(scene)
    for k in sorted(missing):
        issues.append({"kind": "scene_key_undocumented", "file": "docs/keys.md", "item": k, "detail": f"SCENE_KEYS key `{k}` (in {', '.join(missing[k][:3])}) is not in docs/keys.md"})
    return issues


TEST_MOD_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+", re.M)
KEY_LITERAL_RE = re.compile(r'\.key\s*\(\s*(?:format!\s*\(\s*)?"([^"\n]*)"')
MD_LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
HTML_SRC_RE = re.compile(r'(?:src|srcset)="([^"]+)"')


def check_key_literals_no_slash(root=ROOT):
    issues = []
    app_src = root / "crates/loom-app/src"
    if not app_src.is_dir():
        return issues
    for path in sorted(app_src.rglob("*.rs")):
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="ignore")
        m_test = TEST_MOD_RE.search(text)
        prod = text[: m_test.start()] if m_test else text
        for lineno, line in enumerate(prod.splitlines(), 1):
            code = line.split("//", 1)[0]
            for m in KEY_LITERAL_RE.finditer(code):
                lit = m.group(1)
                if "/" in lit:
                    issues.append({
                        "kind": "key_contains_slash",
                        "file": f"{rel}:{lineno}",
                        "item": lit,
                        "detail": f".key() literal `{lit}` contains '/'; use ':' or '-' separators instead",
                    })
    return issues


FENCED_CODE_RE = re.compile(r"```.*?```", re.S)
LOOMCTL_CMD_DEF_RE = re.compile(r'\(\s*"([a-z0-9_-]+)"\s*,')
LOOMCTL_CMD_REF_RE = re.compile(r"\bloomctl\s+([a-z][a-z0-9_-]*)\b")
LOOMCTL_PLACEHOLDERS = {"command", "subcommand", "help", "version"}


def check_loomctl_doc_commands(root=ROOT):
    issues = []
    main_rs = root / "crates/loomctl/src/main.rs"
    if not main_rs.is_file():
        return issues
    valid_cmds = set(LOOMCTL_CMD_DEF_RE.findall(main_rs.read_text(encoding="utf-8", errors="ignore")))
    if not valid_cmds:
        return issues

    doc_files = [root / "README.md", root / "crates/loomctl/README.md"]
    docs_dir = root / "docs"
    if docs_dir.is_dir():
        doc_files.extend(sorted(docs_dir.glob("*.md")))

    for path in doc_files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="ignore")
        seen = set()
        for m in LOOMCTL_CMD_REF_RE.finditer(text):
            cmd = m.group(1)
            if cmd in LOOMCTL_PLACEHOLDERS or cmd in valid_cmds or cmd in seen:
                continue
            seen.add(cmd)
            issues.append({
                "kind": "loomctl_doc_unknown_cmd",
                "file": rel,
                "item": cmd,
                "detail": f"`loomctl {cmd}` is not a known command in crates/loomctl/src/main.rs",
            })
    return issues


def check_root_readme_links(root=ROOT):
    issues = []
    doc_files = [
        root / "README.md",
        root / "CONTRIBUTING.md",
        root / "PRODUCT.md",
        root / "STATUS.md",
        root / "CHANGELOG.md",
        root / "crates/loomctl/README.md",
    ]
    docs_dir = root / "docs"
    if docs_dir.is_dir():
        doc_files.extend(sorted(docs_dir.glob("*.md")))

    for path in doc_files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        kind = "readme_broken_link" if rel == "README.md" else "doc_broken_link"
        text = FENCED_CODE_RE.sub("", path.read_text(encoding="utf-8", errors="ignore"))
        targets = MD_LINK_RE.findall(text) + HTML_SRC_RE.findall(text)
        seen = set()
        for target in targets:
            if target in seen:
                continue
            seen.add(target)
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            rel_path = target.split("#", 1)[0].split("?", 1)[0]
            if not rel_path:
                continue
            if not (path.parent / rel_path).exists():
                issues.append({
                    "kind": kind,
                    "file": rel,
                    "item": target,
                    "detail": f"broken local link `{target}` (missing `{rel_path}`)",
                })
    return issues


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true", help="emit one JSON object on stdout")
    args = ap.parse_args()

    issues = []
    issues.extend(check_crate_readmes())
    issues.extend(check_static_checks_wired())
    issues.extend(check_docs_readme())
    issues.extend(check_rune_cheatsheet_rev())
    issues.extend(check_agent_cli_contributing())
    issues.extend(check_scene_keys_documented())
    issues.extend(check_key_literals_no_slash())
    issues.extend(check_root_readme_links())
    issues.extend(check_loomctl_doc_commands())
    issues.extend(check_doc_byte_budgets())

    if args.json:
        print(json.dumps({"ok": not issues, "count": len(issues), "issues": issues}))
        sys.exit(1 if issues else 0)

    if issues:
        print(f"docs_and_cli: {len(issues)} drift issue(s):")
        for it in issues:
            print(f"  [{it['kind']}] {it['file']}: {it['detail']}")
        sys.exit(1)
    print("docs_and_cli: ok (crate READMEs, static checks, docs index, Rune rev, CLI subcommands, SCENE_KEYS, .key() literals, README/doc links, and loomctl docs match)")


if __name__ == "__main__":
    main()
