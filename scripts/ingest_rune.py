#!/usr/bin/env python3
"""Move Loom to a newer Rune commit, with evidence.

    scripts/ingest_rune.py status [--fetch]      current pin, upstream head, commits behind
    scripts/ingest_rune.py audit [REV]           what changed upstream between the pin and REV:
                                                 commit list, the patch-table delta, and the public
                                                 API files Loom uses that the range touches
    scripts/ingest_rune.py baseline [--name N]   render every scene (light + dark, PNG + tree) with
                                                 the current pin into .scratch/rune/scenes/<N>
    scripts/ingest_rune.py bump REV              rewrite Cargo.toml (deps + [patch.crates-io],
                                                 adding or dropping patched forks to match Rune),
                                                 refresh scripts/rune-Cargo.toml and Cargo.lock
    scripts/ingest_rune.py verify                check_rune_pins.py, then the workspace tests
    scripts/ingest_rune.py diff-scenes A B       compare two scene renders: per-scene pixel diff
                                                 ratio, a heatmap PNG for each scene that moved,
                                                 and element-tree deltas (keys added / removed /
                                                 moved). Writes .scratch/rune/diff/<A>-<B>/

The usual run is: `baseline --name before`, `bump REV`, `verify`, `baseline --name after`,
`diff-scenes before after`, then look at every heatmap before opening the PR. See
docs/rune-ingestion.md.

Upstream is read from a cached clone in .scratch/rune/repo (gitignored). Only `status --fetch`,
`audit` and `bump` touch the network. Stdlib only.
"""
import argparse
import json
import os
import re
import struct
import subprocess
import sys
import tomllib
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRATCH = ROOT / ".scratch" / "rune"
REPO = SCRATCH / "repo"
RUNE_URL = "https://github.com/anomalyco/rune"
RUNE_CRATES = ("rune", "rune-kit", "rune-notify")
SNAPSHOT = ROOT / "scripts" / "rune-Cargo.toml"
CLEAN_GIT = {"GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}


def run(cmd, cwd=ROOT, check=True, capture=True, env=None):
    e = dict(os.environ, **(env or {}))
    r = subprocess.run(cmd, cwd=cwd, text=True, capture_output=capture, env=e)
    if check and r.returncode != 0:
        sys.exit(f"why=`{' '.join(cmd)}` failed: {(r.stderr or r.stdout or '').strip()[-400:]}")
    return r


def current_pin() -> str:
    deps = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["dependencies"]
    return deps["rune"]["rev"]


def ensure_repo(fetch: bool) -> None:
    if not (REPO / ".git").exists():
        SCRATCH.mkdir(parents=True, exist_ok=True)
        run(["git", "clone", "--filter=blob:none", "--no-checkout", RUNE_URL, str(REPO)], env=CLEAN_GIT)
    elif fetch:
        run(["git", "fetch", "--quiet", "origin"], cwd=REPO, env=CLEAN_GIT)


def git(*args) -> str:
    return run(["git", *args], cwd=REPO, env=CLEAN_GIT).stdout


def resolve(rev: str) -> str:
    return git("rev-parse", "--verify", f"{rev}^{{commit}}").strip()


def upstream_patch_table(rev: str) -> str:
    """Rune's own `[patch.crates-io]` section at REV, comments kept, as TOML text."""
    text = git("show", f"{rev}:Cargo.toml")
    m = re.search(r"^\[patch\.crates-io\]\n(.*?)(?=^\[|\Z)", text, re.M | re.S)
    if not m:
        sys.exit(f"why=Rune {rev[:10]} has no [patch.crates-io] table")
    return "[patch.crates-io]\n" + m.group(1).rstrip() + "\n"


# ---- status / audit -------------------------------------------------------------------------


def cmd_status(a) -> int:
    pin = current_pin()
    print(f"pin={pin}")
    ensure_repo(a.fetch)
    head = resolve("origin/HEAD") if a.fetch or (REPO / ".git").exists() else None
    if head:
        behind = git("rev-list", "--count", f"{pin}..{head}").strip()
        print(f"upstream_head={head}")
        print(f"behind={behind}")
    r = run([sys.executable, str(ROOT / "scripts" / "check_rune_pins.py")], check=False)
    print(r.stdout.strip())
    return 0


def used_rune_paths() -> set[str]:
    """`rune::x` / `rune_kit::y` module names Loom's sources mention: what an API change can break."""
    mods = set()
    for f in (ROOT / "crates").rglob("*.rs"):
        for m in re.finditer(r"\b(rune(?:_kit|_notify)?)::(\w+)", f.read_text(errors="ignore")):
            mods.add(f"{m.group(1)}::{m.group(2)}")
    return mods


def cmd_audit(a) -> int:
    ensure_repo(True)
    pin, to = current_pin(), resolve(a.rev or "origin/HEAD")
    print(f"from={pin}\nto={to}")
    log = git("log", "--oneline", "--no-merges", f"{pin}..{to}").splitlines()
    print(f"commits={len(log)}")
    for line in log[: a.limit]:
        print(f"  {line}")
    if len(log) > a.limit:
        print(f"  ... {len(log) - a.limit} more")
    old = set(tomllib.loads(upstream_patch_table(pin))["patch"]["crates-io"])
    new = set(tomllib.loads(upstream_patch_table(to))["patch"]["crates-io"])
    for n in sorted(new - old):
        print(f"patch_added={n}")
    for n in sorted(old - new):
        print(f"patch_removed={n}")
    changed = git("diff", "--name-only", pin, to, "--", "crates/rune/src", "crates/rune-kit/src", "crates/rune-notify/src").splitlines()
    used = used_rune_paths()
    hits = sorted({f for f in changed for u in used if f"/{u.split('::')[1]}" in f})
    print(f"api_files_touched={len(changed)} used_by_loom={len(hits)}")
    for f in hits[: a.limit]:
        print(f"  {f}")
    return 0


# ---- bump -----------------------------------------------------------------------------------


def rewrite_cargo_toml(text: str, rev: str, patched: list[str]) -> str:
    """Point the three Rune deps at REV and make [patch.crates-io] exactly `patched` at REV."""
    for name in RUNE_CRATES:
        text = re.sub(rf'^({re.escape(name)} = \{{ git = "{re.escape(RUNE_URL)}", rev = ")[0-9a-f]{{40}}(")', rf"\g<1>{rev}\g<2>", text, flags=re.M)
    m = re.search(r"^\[patch\.crates-io\]\n(.*?)(?=^\[|\Z)", text, re.M | re.S)
    if not m:
        sys.exit("why=Cargo.toml has no [patch.crates-io] table")
    body = m.group(1)
    lines = [l for l in body.splitlines() if not re.match(r"^[A-Za-z0-9_-]+ = \{ git = ", l)]
    entries = [f'{n} = {{ git = "{RUNE_URL}", rev = "{rev}" }}' for n in patched]
    # Keep the leading comments; the entries follow in Rune's own order.
    head = [l for l in lines if l.strip()]
    new_body = "\n".join(head + entries) + "\n\n"
    return text[: m.start(1)] + new_body + text[m.end(1):].lstrip("\n")


def cmd_bump(a) -> int:
    ensure_repo(True)
    rev = resolve(a.rev)
    table = upstream_patch_table(rev)
    patched = list(tomllib.loads(table)["patch"]["crates-io"])
    cargo = ROOT / "Cargo.toml"
    cargo.write_text(rewrite_cargo_toml(cargo.read_text(), rev, patched))
    SNAPSHOT.write_text(
        "# Offline snapshot of upstream Rune's [patch.crates-io], written by scripts/ingest_rune.py bump.\n"
        "# Cargo does not inherit a git dependency's patches, so Loom repeats them in Cargo.toml;\n"
        "# scripts/check_rune_pins.py checks that both name the same crates at the same rev.\n"
        f"# rune-rev: {rev}\n\n" + table
    )
    # Re-resolve only what moved: cargo keeps every other locked version.
    run(["cargo", "metadata", "--format-version", "1", "--offline" if a.offline else "--quiet"], capture=True)
    r = run([sys.executable, str(ROOT / "scripts" / "check_rune_pins.py")], check=False)
    print(f"bumped={rev}")
    print(r.stdout.strip())
    return r.returncode


def cmd_verify(a) -> int:
    r = run([sys.executable, str(ROOT / "scripts" / "check_rune_pins.py")], check=False)
    print(r.stdout.strip())
    if r.returncode:
        return 1
    t = run(["cargo", "test", "--workspace", "--locked"], check=False, capture=False, env=CLEAN_GIT)
    print(f"tests={'ok' if t.returncode == 0 else 'failed'}")
    return t.returncode


# ---- scenes ---------------------------------------------------------------------------------


def loom_bin() -> Path:
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    return target / "debug" / "loom"


def cmd_baseline(a) -> int:
    name = a.name or current_pin()[:10]
    out = SCRATCH / "scenes" / name
    run(["cargo", "build", "-p", "loom-app", "--bin", "loom"], capture=False)
    scenes = run([str(loom_bin()), "--list-scenes"]).stdout.split()
    jobs = []
    for s in scenes:
        for theme in ("light", "dark"):
            jobs.append({"scene": s, "theme": theme, "snap": str(out / f"{s}-{theme}.png"), "tree": str(out / f"{s}-{theme}.json")})
    out.mkdir(parents=True, exist_ok=True)
    (out / "jobs.json").write_text(json.dumps(jobs, indent=1))
    r = run([str(loom_bin()), "--scene-batch", str(out / "jobs.json")], check=False, capture=False)
    print(f"baseline={out} scenes={len(scenes)} renders={len(jobs)}")
    return r.returncode


def read_png(path: Path):
    """Decode an 8-bit RGBA, non-interlaced PNG (what Rune writes). Returns (w, h, bytes)."""
    data = path.read_bytes()
    pos, idat = 8, b""
    w = h = 0
    while pos < len(data):
        n = struct.unpack(">I", data[pos : pos + 4])[0]
        kind = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, color = struct.unpack(">IIBB", body[:10])
            if depth != 8 or color != 6:
                raise ValueError(f"{path.name}: only 8-bit RGBA PNGs are supported")
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw, stride, out, prev = zlib.decompress(idat), w * 4, bytearray(), bytearray(w * 4)
    i = 0
    for _ in range(h):
        f, line = raw[i], bytearray(raw[i + 1 : i + 1 + stride])
        i += 1 + stride
        for x in range(stride):
            a = line[x - 4] if x >= 4 else 0
            b, c = prev[x], prev[x - 4] if x >= 4 else 0
            if f == 1:
                line[x] = (line[x] + a) & 255
            elif f == 2:
                line[x] = (line[x] + b) & 255
            elif f == 3:
                line[x] = (line[x] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        out += line
        prev = line
    return w, h, bytes(out)


def write_png(path: Path, w: int, h: int, rgba: bytes) -> None:
    raw = b"".join(b"\0" + rgba[y * w * 4 : (y + 1) * w * 4] for y in range(h))

    def chunk(k, b):
        return struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b) & 0xFFFFFFFF)

    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def heatmap(a: bytes, b: bytes, w: int, h: int):
    """Changed pixels in red over a dimmed copy of B; returns (ratio changed, rgba)."""
    out, changed = bytearray(len(b)), 0
    for i in range(0, len(b), 4):
        d = max(abs(a[i] - b[i]), abs(a[i + 1] - b[i + 1]), abs(a[i + 2] - b[i + 2]), abs(a[i + 3] - b[i + 3]))
        if d > 8:
            changed += 1
            out[i : i + 4] = bytes((255, max(0, 160 - d), 0, 255))
        else:
            g = (b[i] + b[i + 1] + b[i + 2]) // 9
            out[i : i + 4] = bytes((g, g, g, 255))
    return changed / max(1, w * h), bytes(out)


def tree_delta(a: dict, b: dict):
    def by_key(t):
        return {e["key"]: e for e in t.get("elements", []) if e.get("key")}

    ka, kb = by_key(a), by_key(b)
    added, removed = sorted(kb.keys() - ka.keys()), sorted(ka.keys() - kb.keys())
    moved = sorted(k for k in ka.keys() & kb.keys() if any(abs(x - y) > 0.5 for x, y in zip(ka[k].get("rect", []), kb[k].get("rect", []))))
    return added, removed, moved


def cmd_diff(a) -> int:
    da, db = SCRATCH / "scenes" / a.a, SCRATCH / "scenes" / a.b
    out = SCRATCH / "diff" / f"{a.a}-{a.b}"
    out.mkdir(parents=True, exist_ok=True)
    report, worst = [], 0.0
    for pa in sorted(da.glob("*.png")):
        pb = db / pa.name
        stem = pa.stem
        if not pb.exists():
            report.append({"scene": stem, "missing_in": a.b})
            continue
        wa, ha, ra = read_png(pa)
        wb, hb, rb = read_png(pb)
        row = {"scene": stem}
        if (wa, ha) != (wb, hb):
            row["size"] = f"{wa}x{ha} -> {wb}x{hb}"
        else:
            ratio, hm = heatmap(ra, rb, wb, hb)
            row["changed"] = round(ratio, 5)
            worst = max(worst, ratio)
            if ratio > 0:
                write_png(out / f"{stem}-heat.png", wb, hb, hm)
        ta, tb = pa.with_suffix(".json"), pb.with_suffix(".json")
        if ta.exists() and tb.exists():
            added, removed, moved = tree_delta(json.loads(ta.read_text()), json.loads(tb.read_text()))
            if added or removed or moved:
                row.update(added=added, removed=removed, moved=moved)
        report.append(row)
    (out / "report.json").write_text(json.dumps(report, indent=1))
    for r in report:
        if r.get("changed") or r.get("size") or r.get("added") or r.get("removed") or r.get("moved") or r.get("missing_in"):
            print(" ".join(f"{k}={v}" for k, v in r.items()))
    print(f"diff={out} scenes={len(report)} worst_changed={worst:.5f}")
    return 0


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("status")
    s.add_argument("--fetch", action="store_true")
    s.set_defaults(f=cmd_status)
    s = sub.add_parser("audit")
    s.add_argument("rev", nargs="?")
    s.add_argument("--limit", type=int, default=40)
    s.set_defaults(f=cmd_audit)
    s = sub.add_parser("baseline")
    s.add_argument("--name")
    s.set_defaults(f=cmd_baseline)
    s = sub.add_parser("bump")
    s.add_argument("rev")
    s.add_argument("--offline", action="store_true")
    s.set_defaults(f=cmd_bump)
    s = sub.add_parser("verify")
    s.set_defaults(f=cmd_verify)
    s = sub.add_parser("diff-scenes")
    s.add_argument("a")
    s.add_argument("b")
    s.set_defaults(f=cmd_diff)
    a = p.parse_args()
    return a.f(a)


if __name__ == "__main__":
    sys.exit(main())
