#!/usr/bin/env python3
"""Guardrail: hard surface-area ceilings on Command variants, Config fields, Settings tabs, and prod LOC.

Prevents deleted complexity from silently regrowing across crates:
  - `max_command_variants`: variants in `crates/loom-core/src/hub/mod.rs` `pub enum Command`
  - `max_config_fields`: fields in `crates/loom-core/src/model.rs` `pub struct Config`
  - `max_project_settings_tabs`: entries in `SETTINGS_TABS` (`<= 4`)
  - `max_loom_settings_tabs`: entries in `LOOM_TABS` (`<= 3`)
  - `max_crate_loc`: production Rust LOC per crate under `crates/*/src/` (excluding `tests.rs`
    and `#[cfg(test)] mod ...` tails)
"""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

LIMITS = {
    "max_command_variants": 92,
    "max_config_fields": 36,
    "max_project_settings_tabs": 4,
    "max_loom_settings_tabs": 3,
    "max_crate_loc": {
        "loom-app": 56_200,
        "loom-core": 62_350,
        "loom-engine": 4_200,
        "loom-fakeagent": 1_550,
        "loom-genui": 4_250,
        "loom-playground": 3_000,
        "loom-term": 1_860,
        "loomctl": 3_950,
    },
}

TEST_MOD_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+", re.M)


def _strip_block_comments(text):
    return re.sub(r"/\*.*?\*/", "", text, flags=re.S)


def count_command_variants(root=ROOT):
    path = Path(root) / "crates/loom-core/src/hub/mod.rs"
    if not path.is_file():
        return None
    text = _strip_block_comments(path.read_text(encoding="utf-8", errors="ignore"))
    m = re.search(r"pub enum Command\s*\{(.*?)\n\}", text, re.S)
    if not m:
        return None
    variants = []
    depth = 0
    for line in m.group(1).splitlines():
        code = line.split("//", 1)[0].strip()
        if not code or code.startswith("#["):
            continue
        if depth == 0:
            vm = re.match(r"^([A-Z][A-Za-z0-9_]*)\b", code)
            if vm:
                variants.append(vm.group(1))
        depth += code.count("{") - code.count("}")
    return len(variants)


def count_config_fields(root=ROOT):
    path = Path(root) / "crates/loom-core/src/model.rs"
    if not path.is_file():
        return None
    text = _strip_block_comments(path.read_text(encoding="utf-8", errors="ignore"))
    m = re.search(r"pub struct Config\s*\{(.*?)\n\}", text, re.S)
    if not m:
        return None
    fields = []
    for line in m.group(1).splitlines():
        code = line.split("//", 1)[0].strip()
        fm = re.match(r"^pub\s+([a-zA-Z0-9_]+)\s*:", code)
        if fm:
            fields.append(fm.group(1))
    return len(fields)


def count_settings_tabs(root=ROOT):
    path = Path(root) / "crates/loom-app/src/state.rs"
    if not path.is_file():
        return None, None
    text = _strip_block_comments(path.read_text(encoding="utf-8", errors="ignore"))
    counts = []
    for const_name in ("SETTINGS_TABS", "LOOM_TABS"):
        m = re.search(rf"pub const {const_name}\s*:.*?=\s*\[(.*?)\];", text, re.S)
        if not m:
            counts.append(None)
            continue
        items = re.findall(r"\(\s*[A-Za-z0-9_]+::([A-Za-z0-9_]+)\s*,", m.group(1))
        counts.append(len(items))
    return counts[0], counts[1]


def count_crate_prod_loc(root=ROOT):
    crates_dir = Path(root) / "crates"
    if not crates_dir.is_dir():
        return {}
    out = {}
    for cdir in sorted(crates_dir.iterdir()):
        src = cdir / "src"
        if not src.is_dir():
            continue
        loc = 0
        for rs in sorted(src.rglob("*.rs")):
            if rs.name == "tests.rs":
                continue
            text = rs.read_text(encoding="utf-8", errors="ignore")
            mt = TEST_MOD_RE.search(text)
            prod = text[: mt.start()] if mt else text
            loc += len(prod.splitlines())
        out[cdir.name] = loc
    return out


def check_budget(root=ROOT, limits=LIMITS):
    root = Path(root)
    errors = []

    cmd_count = count_command_variants(root)
    cfg_count = count_config_fields(root)
    proj_tabs, loom_tabs = count_settings_tabs(root)
    crate_loc = count_crate_prod_loc(root)

    for label, actual, key in (
        ("Command enum variants", cmd_count, "max_command_variants"),
        ("Config struct fields", cfg_count, "max_config_fields"),
        ("Project Settings tabs (SETTINGS_TABS)", proj_tabs, "max_project_settings_tabs"),
        ("Loom Settings tabs (LOOM_TABS)", loom_tabs, "max_loom_settings_tabs"),
    ):
        ceiling = limits[key]
        if actual is None:
            errors.append(f"could not parse {label}")
        elif actual > ceiling:
            errors.append(f"{label} exceeded ceiling: {actual} > {ceiling} (+{actual - ceiling})")

    loc_limits = limits["max_crate_loc"]
    # Fail closed: a crate that has a ceiling but was not found (a moved folder) or has no
    # production lines (a wrong glob) must not pass with nothing measured.
    for crate in sorted(loc_limits):
        if crate_loc.get(crate, 0) == 0:
            errors.append(f"crate `{crate}` has a ceiling but 0 production lines were found under crates/{crate}/src (moved, renamed, or empty)")
    for crate, loc in sorted(crate_loc.items()):
        if crate not in loc_limits:
            errors.append(f"crate `{crate}` ({loc} prod LOC) has no ceiling in scripts/check_surface_budget.py")
            continue
        ceiling = loc_limits[crate]
        if loc > ceiling:
            errors.append(f"crate `{crate}` prod LOC exceeded ceiling: {loc:,} > {ceiling:,} (+{loc - ceiling:,})")

    return {
        "ok": not errors,
        "metrics": {
            "command_variants": cmd_count,
            "config_fields": cfg_count,
            "project_settings_tabs": proj_tabs,
            "loom_settings_tabs": loom_tabs,
            "crate_loc": crate_loc,
        },
        "limits": limits,
        "errors": errors,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this repo)")
    ap.add_argument("--json", action="store_true", help="emit machine-readable JSON")
    args = ap.parse_args(argv)

    res = check_budget(args.root)
    if args.json:
        print(json.dumps(res))
        return 0 if res["ok"] else 1

    if not res["ok"]:
        print(f"surface_budget: {len(res['errors'])} budget error(s):")
        for e in res["errors"]:
            print(f"  {e}")
        return 1

    m = res["metrics"]
    lim = res["limits"]
    print(
        f"surface_budget: ok (Command={m['command_variants']}/{lim['max_command_variants']}, "
        f"Config={m['config_fields']}/{lim['max_config_fields']}, "
        f"tabs={m['project_settings_tabs']}/{lim['max_project_settings_tabs']}+"
        f"{m['loom_settings_tabs']}/{lim['max_loom_settings_tabs']}, "
        f"{len(m['crate_loc'])} crates within LOC ceilings)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
