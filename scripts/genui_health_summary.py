#!/usr/bin/env python3
"""Summarize local GenUI render-health telemetry (`genui_health.jsonl`) or `r26` smoke scores.

Computes emission rate, restraint ratio, render-error (fallback) rate, OpenUI vs Mermaid split,
and component family mix matching the r26 metrics from t-0410.

Usage:
  scripts/genui_health_summary.py [PATH ...] [--source coordinator|worker] [--json]
  scripts/genui_health_summary.py --r26 DIR [--json]

If no PATH is given, scans `~/Library/Application Support/Loom/projects/*/genui_health.jsonl`.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import Counter
from pathlib import Path
from typing import Any

COMPONENT_FAMILY = {
    "Card": "layout",
    "Stack": "layout",
    "Row": "layout",
    "Heading": "layout",
    "Text": "layout",
    "Badge": "layout",
    "Notice": "layout",
    "Metrics": "metrics",
    "Metric": "metrics",
    "KeyValue": "metrics",
    "Progress": "metrics",
    "Ring": "metrics",
    "Sparkline": "metrics",
    "BarChart": "charts",
    "BarList": "charts",
    "LineChart": "charts",
    "AreaChart": "charts",
    "ShareBar": "charts",
    "DonutChart": "charts",
    "Table": "tables",
    "DataTable": "tables",
    "Checklist": "status",
    "Steps": "status",
    "Tabs": "interactive",
    "Disclosure": "interactive",
    "Choice": "interactive",
    "Suggestions": "interactive",
    "Button": "interactive",
    "Form": "forms",
    "Submit": "forms",
    "Input": "forms",
    "TextArea": "forms",
    "Select": "forms",
    "Segmented": "forms",
    "Radio": "forms",
    "Toggle": "forms",
    "Checkbox": "forms",
    "Stepper": "forms",
    "Slider": "forms",
}

MERMAID_HEADERS = frozenset({
    "flowchart",
    "graph",
    "sequenceDiagram",
    "stateDiagram",
    "stateDiagram-v2",
    "classDiagram",
    "erDiagram",
    "gantt",
    "pie",
    "gitGraph",
    "mindmap",
    "timeline",
    "journey",
    "quadrantChart",
    "requirementDiagram",
    "C4Context",
    "C4Container",
    "C4Component",
    "C4Dynamic",
    "C4Deployment",
    "sankey-beta",
    "xychart-beta",
    "block-beta",
})


def is_valid_mermaid_block(src: str) -> bool:
    """Mirror `loom_genui::is_valid_mermaid_block`: supported header + non-comment body line."""
    in_frontmatter = False
    saw_header = False
    for raw in src.splitlines():
        t = raw.strip()
        if not t:
            continue
        if t == "---":
            in_frontmatter = not in_frontmatter
            continue
        if in_frontmatter or t.startswith("%%"):
            continue
        if not saw_header:
            first = t.split()[0] if t.split() else ""
            if first not in MERMAID_HEADERS:
                return False
            saw_header = True
        else:
            return True
    return False


def _rate(num: int, den: int) -> float | None:
    return round(num / den, 4) if den > 0 else None


def _fmt_pct(value: float | None) -> str:
    return "n/a" if value is None else f"{value * 100:.1f}%"


def discover_jsonl_files(paths: list[str]) -> list[Path]:
    if not paths:
        default_projects = Path.home() / "Library/Application Support/Loom/projects"
        return sorted(default_projects.glob("*/genui_health.jsonl")) if default_projects.is_dir() else []
    found: list[Path] = []
    for raw in paths:
        p = Path(raw).expanduser()
        if p.is_file():
            found.append(p)
        elif p.is_dir():
            direct = p / "genui_health.jsonl"
            if direct.is_file():
                found.append(direct)
            else:
                found.extend(sorted(p.glob("*/genui_health.jsonl")))
                found.extend(sorted(p.glob("projects/*/genui_health.jsonl")))
    # Preserve order while deduplicating.
    seen: set[Path] = set()
    unique: list[Path] = []
    for f in found:
        r = f.resolve()
        if r not in seen:
            seen.add(r)
            unique.append(f)
    return unique


def load_jsonl_events(files: list[Path], source_filter: str | None = None) -> tuple[list[dict[str, Any]], int]:
    events: list[dict[str, Any]] = []
    torn_lines = 0
    for path in files:
        for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
            s = line.strip()
            if not s:
                continue
            try:
                row = json.loads(s)
            except json.JSONDecodeError:
                torn_lines += 1
                continue
            if not isinstance(row, dict):
                torn_lines += 1
                continue
            if source_filter and row.get("source") != source_filter:
                continue
            events.append(row)
    return events, torn_lines


def summarize_jsonl(events: list[dict[str, Any]], files: list[Path], torn_lines: int) -> dict[str, Any]:
    turns = len(events)
    visual_turns = sum(1 for e in events if e.get("visual_emitted"))
    prose_turns = sum(1 for e in events if e.get("prose_only", not e.get("visual_emitted")))
    openui_blocks = sum(int(e.get("openui_blocks", 0)) for e in events)
    openui_errors = sum(int(e.get("openui_errors", 0)) for e in events)
    mermaid_blocks = sum(int(e.get("mermaid_blocks", 0)) for e in events)
    mermaid_errors = sum(int(e.get("mermaid_errors", 0)) for e in events)
    fallback_blocks = sum(int(e.get("fallback_count", int(e.get("openui_errors", 0)) + int(e.get("mermaid_errors", 0)))) for e in events)
    turns_with_fallback = sum(1 for e in events if int(e.get("fallback_count", 0)) > 0)
    markdown_tables = sum(int(e.get("markdown_tables", 0)) for e in events)
    total_blocks = openui_blocks + mermaid_blocks

    sources: Counter[str] = Counter(str(e.get("source", "unknown")) for e in events)
    families: Counter[str] = Counter()
    for e in events:
        fam = e.get("families") or {}
        if isinstance(fam, dict):
            for k, v in fam.items():
                families[str(k)] += int(v)

    return {
        "mode": "jsonl",
        "files": [str(f) for f in files],
        "torn_lines": torn_lines,
        "turns": turns,
        "visual_turns": visual_turns,
        "prose_only_turns": prose_turns,
        "visual_turn_rate": _rate(visual_turns, turns),
        "prose_only_share": _rate(prose_turns, turns),
        "openui_blocks": openui_blocks,
        "openui_errors": openui_errors,
        "mermaid_blocks": mermaid_blocks,
        "mermaid_errors": mermaid_errors,
        "total_visual_blocks": total_blocks,
        "fallback_blocks": fallback_blocks,
        "turns_with_fallback": turns_with_fallback,
        "render_error_rate": _rate(fallback_blocks, total_blocks),
        "turn_fallback_rate": _rate(turns_with_fallback, visual_turns),
        "markdown_tables": markdown_tables,
        "sources": dict(sorted(sources.items())),
        "families": dict(sorted(families.items(), key=lambda kv: (-kv[1], kv[0]))),
        "note": (
            "Live JSONL lacks per-turn visual-vs-prose ground truth; "
            "prose_only_share = 1 - visual_turn_rate and is not directly comparable "
            "to r26 labeled emission_rate/restraint_ratio."
        ),
    }


def summarize_r26(r26_dir: Path) -> dict[str, Any]:
    score_files = sorted(r26_dir.glob("*/score.json"))
    rows = [json.loads(p.read_text(encoding="utf-8")) for p in score_files]
    total_cases = len(rows)
    visual_cases = [r for r in rows if r.get("max_blocks") != 0]
    restraint_cases = [r for r in rows if r.get("max_blocks") == 0]

    def block_count(r: dict[str, Any]) -> int:
        return int(r.get("blocks", 0)) + len(r.get("mermaid") or [])

    visual_emitted = sum(1 for r in visual_cases if block_count(r) > 0)
    all_emitted = sum(1 for r in rows if block_count(r) > 0)
    restraint_ok = sum(1 for r in restraint_cases if block_count(r) == 0)
    openui_blocks = sum(int(r.get("blocks", 0)) for r in rows)
    openui_errors = sum(len(r.get("parse_errors") or []) for r in rows)
    mermaid_sources = [m for r in rows for m in (r.get("mermaid") or []) if isinstance(m, str)]
    mermaid_blocks = len(mermaid_sources)
    mermaid_errors = sum(1 for m in mermaid_sources if not is_valid_mermaid_block(m))
    total_blocks = openui_blocks + mermaid_blocks
    fallback_blocks = openui_errors + mermaid_errors
    hard_failures = sum(1 for r in rows if r.get("hard_failure"))
    markdown_tables = sum(int(r.get("markdown_tables", 0)) for r in rows)

    families: Counter[str] = Counter()
    for r in rows:
        for comp in r.get("components") or []:
            if comp == "Mermaid":
                continue
            families[COMPONENT_FAMILY.get(comp, "other")] += 1

    return {
        "mode": "r26",
        "dir": str(r26_dir),
        "cases": total_cases,
        "visual_cases": len(visual_cases),
        "visual_emitted": visual_emitted,
        "emission_rate": _rate(visual_emitted, len(visual_cases)),
        "overall_emission_rate": _rate(all_emitted, total_cases),
        "restraint_cases": len(restraint_cases),
        "restraint_ok": restraint_ok,
        "restraint_ratio": _rate(restraint_ok, len(restraint_cases)),
        "openui_blocks": openui_blocks,
        "openui_errors": openui_errors,
        "openui_parse_error_rate": _rate(openui_errors, openui_blocks),
        "mermaid_blocks": mermaid_blocks,
        "mermaid_errors": mermaid_errors,
        "total_visual_blocks": total_blocks,
        "fallback_blocks": fallback_blocks,
        "render_error_rate": _rate(fallback_blocks, total_blocks),
        "hard_failures": hard_failures,
        "markdown_tables": markdown_tables,
        "families": dict(sorted(families.items(), key=lambda kv: (-kv[1], kv[0]))),
    }


def render_text(summary: dict[str, Any]) -> str:
    lines: list[str] = []
    if summary["mode"] == "r26":
        lines.append(f"GenUI r26 Summary ({summary['dir']})")
        lines.append(
            f"  Emission rate (r26 labeled visual cases): {_fmt_pct(summary['emission_rate'])} "
            f"({summary['visual_emitted']}/{summary['visual_cases']})"
        )
        lines.append(
            f"  Restraint ratio (r26 labeled prose cases): {_fmt_pct(summary['restraint_ratio'])} "
            f"({summary['restraint_ok']}/{summary['restraint_cases']})"
        )
        lines.append(
            f"  Render-error rate (blocks):               {_fmt_pct(summary['render_error_rate'])} "
            f"({summary['fallback_blocks']}/{summary['total_visual_blocks']})"
        )
        lines.append(
            f"  Blocks: openui={summary['openui_blocks']} (err={summary['openui_errors']}), "
            f"mermaid={summary['mermaid_blocks']} (err={summary['mermaid_errors']}), "
            f"markdown_tables={summary['markdown_tables']}, "
            f"hard_failures={summary['hard_failures']}"
        )
    else:
        lines.append(f"GenUI Live Telemetry Summary ({len(summary['files'])} file(s), {summary['turns']} turn(s))")
        lines.append(
            f"  Visual turn share: {_fmt_pct(summary['visual_turn_rate'])} "
            f"({summary['visual_turns']}/{summary['turns']} turns; observational, not r26 labeled emission)"
        )
        lines.append(
            f"  Prose-only share:  {_fmt_pct(summary['prose_only_share'])} "
            f"({summary['prose_only_turns']}/{summary['turns']} turns; 1 - visual share, not r26 labeled restraint)"
        )
        lines.append(
            f"  Render-error rate: {_fmt_pct(summary['render_error_rate'])} "
            f"({summary['fallback_blocks']}/{summary['total_visual_blocks']} blocks; "
            f"{summary['turns_with_fallback']}/{summary['visual_turns']} visual turns)"
        )
        lines.append(
            f"  Format split:      openui={summary['openui_blocks']} (err={summary['openui_errors']}), "
            f"mermaid={summary['mermaid_blocks']} (err={summary['mermaid_errors']}), "
            f"markdown_tables={summary['markdown_tables']}"
        )
        if summary["sources"]:
            src_str = ", ".join(f"{k}={v}" for k, v in summary["sources"].items())
            lines.append(f"  Sources:           {src_str}")
        if summary["torn_lines"]:
            lines.append(f"  Torn lines skipped: {summary['torn_lines']}")
    families = summary.get("families") or {}
    if families:
        total_nodes = sum(families.values())
        mix = ", ".join(f"{k}={v} ({v / total_nodes * 100:.0f}%)" for k, v in families.items())
        lines.append(f"  Component mix:     {mix}")
    else:
        lines.append("  Component mix:     none")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Summarize GenUI render-health telemetry or r26 scores.")
    parser.add_argument("paths", nargs="*", help="genui_health.jsonl files, project dirs, or Loom home")
    parser.add_argument("--r26", type=Path, help="Summarize an r26 smoke output directory (*/score.json)")
    parser.add_argument("--source", choices=("coordinator", "worker"), help="Filter JSONL rows by source")
    parser.add_argument("--json", action="store_true", help="Print machine-readable JSON")
    args = parser.parse_args(argv)

    if args.r26:
        summary = summarize_r26(args.r26.expanduser())
    else:
        files = discover_jsonl_files(args.paths)
        events, torn = load_jsonl_events(files, source_filter=args.source)
        summary = summarize_jsonl(events, files, torn)

    if args.json:
        print(json.dumps(summary, indent=2, sort_keys=True))
    else:
        print(render_text(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
