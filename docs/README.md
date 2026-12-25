# Loom documentation

Start with the [README](../README.md) and [CONTRIBUTING](../CONTRIBUTING.md). This folder holds
the current reference documentation and active architectural evaluations. Superseded design plans
and phase build reports are preserved in git history.

## Reference (kept current)

| Document | What is in it |
|---|---|
| [install.md](install.md) | Install pi and Loom, first-open prompts, and removal. |
| [troubleshooting.md](troubleshooting.md) | Fixes for missing pi, macOS Gatekeeper, stuck threads, refused merges or Open PR, and missing notifications. |
| [configuration.md](configuration.md) | Data folders and settings. |
| [architecture.md](architecture.md) | The crates and how a message flows through the hub. |
| [loom-dev.md](loom-dev.md) | Loom Dev, a build from source that runs beside the installed Loom. |
| [blaze.md](blaze.md) | Fast incremental checks, JIT tests, and semantic workspace queries with Blaze (`./bin/agent-cli blaze`, `./bin/agent-cli query`). |
| [releasing.md](releasing.md) | Code signing, the disk image, release notes workflow, and cutting a release. |
| [release-notes-template.md](release-notes-template.md) | Reusable README-grade GitHub Release notes template (scaffolded via `scripts/release-notes.sh`). |
| [keys.md](keys.md) | The stable element keys. These keys are a contract between the views, the driven tests, and `scripts/verify.py`. |
| [rune-cheatsheet.md](rune-cheatsheet.md) | A summary of the Rune API at the pinned revision, checked against the Rune source. |
| [rune-ingestion.md](rune-ingestion.md) | How to bump the Rune pin and take in upstream changes. |
| [../DESIGN.md](../DESIGN.md) | The visual system: colour, type, spacing, motion. |
| [ui-prototyping.md](ui-prototyping.md) | Zero-dependency pre-Rust HTML prototyping kit (`loom-tokens.css`, `loom-feedback.js`, and the single-axis "I can't say why" A/B pattern). |
| [../PRODUCT.md](../PRODUCT.md) | Users, positioning, product principles, and brand rules. |
| [../STATUS.md](../STATUS.md) | Decisions in force, known gaps, and what is not proved. |
| [pi-protocol.md](pi-protocol.md) | Facts about the `pi` CLI that shape Loom's adapter: processes, turns and usage, Loom's extensions, structured output, and the captures. |
| Crate READMEs | [loom-engine](../crates/loom-engine/README.md), [loom-core](../crates/loom-core/README.md), [loom-app](../crates/loom-app/README.md), [loom-playground](../crates/loom-playground/README.md), [loomctl](../crates/loomctl/README.md), [loom-fakeagent](../crates/loom-fakeagent/README.md), [loom-term](../crates/loom-term/README.md), [loom-genui](../crates/loom-genui/README.md). |

## Research

| Document | What is in it |
|---|---|
| [research/rune-betterui.md](research/rune-betterui.md) | Architectural evaluation of Rune and BetterUI. |

## Images

[images/](images/) has the screenshots that the README uses. They are headless renders of fixture
scenes. To make them again, build `loom-app` (`./bin/agent-cli build -p loom-app`), then run:

```sh
for s in queue thread-open review-checks-done overview-plan terminal-split; do
  ./bin/agent-cli scene "$s" --theme dark --out .scratch/s
  ./bin/agent-cli scene "$s" --theme light --out .scratch/s
  sips -Z 1600 ".scratch/s/$s-dark.png" --out "docs/images/$s-dark.png"
  sips -Z 1600 ".scratch/s/$s-light.png" --out "docs/images/$s-light.png"
done
```
