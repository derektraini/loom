<div align="center">

<img src="docs/images/app-icon.png" alt="Loom app icon" width="88" height="88" />

# Loom

**A local macOS desktop workspace for coordinating parallel `pi` coding-agent threads in isolated git worktrees.**

`macOS 13+ (Apple silicon)` · `Rust + Rune` · `v0.14.0` · `Powered by pi`

[Install](#install) · [Highlights](#highlights) · [How it works](#how-it-works) · [Safety and merges](#safety-and-merges) · [CLI](#command-line-tools) · [Shortcuts](#keyboard-shortcuts) · [Build from source](#build-from-source)

</div>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/queue-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/queue-light.png" />
  <img alt="Loom main workspace showing the Coordinator conversation in the center and the Needs you queue on the right" src="docs/images/queue-dark.png" />
</picture>

---

Talk to one long-running project conversation, the **Coordinator**, which answers in place or delegates work to parallel **threads**. Each thread is a real [`pi`](https://pi.dev) CLI session with its own context. Code threads also get their own git worktree, branch, and `LOOM_PORT_OFFSET` slot. You step in only when a thread needs you to answer a question, approve a command, review a diff, or land.

- **One conversation, parallel worktrees.** The Coordinator routes work by effort and runs up to 8 concurrent threads per project in isolated git worktrees. It shows live `TodoWrite` progress on the right rail and the Strand bar.
- **Safeguards and 3-pane Review.** Agents prove branch-head-pinned **Safeguards** before landing. An async **Pre-land Advisor** audits raw diffs and modified tests. Every turn creates a revertible checkpoint.
- **Local-first, human-signed merges.** All state stays on your Mac, and inference uses your own `pi` sign-in. Optional **Auto-pilot** guides threads through fixes, rebases, and Draft PRs, and always stops at the human **Sign & Merge** boundary.

---

## Install

Loom requires **macOS 13 (Ventura) or later** on **Apple silicon** and `gh` signed in to GitHub. If this is your first time using `pi`, run `pi` once in Terminal and use `/login` to sign in to a model provider.

### One-line installer (recommended)

```bash
bash <(gh api repos/derektraini/loom/contents/scripts/install.sh -H "Accept: application/vnd.github.raw")
```

To upgrade later in place:

```bash
loomctl update
```

### Homebrew cask

```bash
brew tap derektraini/tap
brew trust --cask derektraini/tap/loom-studio
brew install --cask loom-studio
```

To upgrade via Homebrew:

```bash
brew upgrade --cask loom-studio
```

> [!TIP]
> Both the one-line installer and the Homebrew cask install `pi-coding-agent` if missing, clear macOS quarantine automatically, and place `loomctl` on your `PATH`.

<details>
<summary><strong>Install from a release DMG instead</strong></summary>

1. Download `Loom-0.14.0.dmg` and `Loom-0.14.0.dmg.sha256` from [GitHub Releases](https://github.com/derektraini/loom/releases).
2. Check the checksum:

```bash
shasum -a 256 -c Loom-0.14.0.dmg.sha256
```

3. Open the disk image and drag **Loom** to **Applications**.
4. Allow the app once in **System Settings › Privacy & Security › Open Anyway** (macOS 15+) or right-click › **Open** (macOS 13–14).

See [docs/install.md](docs/install.md) for full setup details and removal instructions.

</details>

---

## Highlights

### 1. Coordinator, Needs you queue, and parallel threads

The right rail ranks **Needs you** first (questions, permission prompts, and failures), followed by **Ready for review** in land order. Unfolded **In progress** rows include live `TodoWrite` progress bars. Threads go by their titles everywhere, and the Coordinator's Strand bar shows live progress for active work.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/thread-open-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/thread-open-light.png" />
  <img alt="Loom thread view showing readable tool calls, status pills, and the Review button" src="docs/images/thread-open-dark.png" />
</picture>

- **Forking and PR stacks.** Fork any active or settled worktree thread from committed `HEAD` into a fresh worktree without disturbing the original. You can also import a GitHub PR directly into a thread with automatic bidirectional stack chips (`1/3`, `2/3`) and stack-order verdicts.
- **Cross-project triage, Ideas, and prompt improvement.** Switch the pinned right-rail scope (`This project | All`) to answer asks, permissions, research options, and **Ready to land** cards across every project in place. Click the Coordinator light bulb (`⇧⌘I`) for up to 3 grounded thread ideas, or press `⇧⌘P` (`/better`) for a read-only Depth Slip rewrite with 1-click Undo.
- **Generative UI and native Mermaid diagrams.** Replies can embed native `openui` cards with GPU charts, sortable/searchable `DataTable` views, `Choice` cards, card-scoped `$var` `Form`/`Submit` controls with validation, and an `Expand` modal. Markdown replies also render 17 Mermaid diagram types natively (`rune-mermaid`) with hover Copy.
- **Fast steering, `/btw`, and `⌘K` search.** While a thread is working, `Enter` queues a follow-up and `⇧⌘↩` steers the active turn. Ask read-only `/btw <question>` side questions in the recessed Off-the-Record Slip without adding them to history. Stash drafts with `Ctrl+S`, inspect per-thread context fill and cache readouts, and search across conversations and transcripts in `⌘K` with typo tolerance.
- **Land Queue and work while away.** When 2 or more PRs or ready threads exist, the right rail shows a **Land Queue** overlap map. It ranks land order and adds an opt-in **Land in order** toggle. Loom holds results while you are idle and delivers an **Away Summary** card when you return. Opt-in **Auto-pilot** guides threads through Safeguards, Advisor findings, optional verification fixes, host-side rebase at land, and Draft PR pushes under explicit loop budgets. It never crosses the human **Sign & Merge** boundary.

### 2. Unified 3-pane Review, Safeguards, and Pre-land Advisor

Review opens inside the center pane so the sidebar, right rail, and `⌘J` terminal stay live. Diffs sort in 5-tier **explain-first** order (`Core` → `Config` → `Test` → `Fixture` → `Generated`) and highlight modified existing tests. Review supports 1-line inline edits, re-anchors comments across rebases, and shows a native **Review verification artifact gallery** with thumbnails and expandable test failures.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-checks-done-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/review-checks-done-light.png" />
  <img alt="Loom 3-pane Review showing the diff, verified Safeguards badge, and Merge locally action" src="docs/images/review-checks-done-dark.png" />
</picture>

- **Branch-head-pinned Safeguards.** Agents prove safeguards with fresh evidence pinned to `HEAD`. Unsettled or failed safeguards block landing everywhere with no bypass. Proven safeguards carry forward across clean rebases by `git patch-id`, and Loom appends them to PR descriptions.
- **Async Pre-land Advisor.** After a code thread finishes with commits (or on demand via **Second opinion**), a read-only Advisor audits only ground truth. It inspects the prompt, safeguards, raw diff, modified tests, and receipts. It offers step-through diff walkthroughs with per-finding **Fix this** dispatch and escalates real risks into Safeguards.
- **Per-turn checkpoints.** Every turn records a hidden-ref worktree snapshot and a declared-write ledger. You can revert files, chat, or both without losing history.

<details>
<summary><strong>Safeguard status legend</strong></summary>

| Status | Meaning |
| --- | --- |
| **Open** | Not yet proven. Blocks landing until proven or accepted by you. |
| **Verified** | Proven by the agent with fresh evidence pinned to the current branch `HEAD`. |
| **Confirmed** | Explicitly approved by you. Always clears the gate. |
| **Stale** | Derived automatically whenever a new commit lands after proof. |
| **Failed** | The check failed. Blocks landing until fixed and proven again. |
| **Needs you** | Requires a human sign-off (such as hardware, staging, or manual review). |

</details>

### 3. Interactive living plan, memory, and guided onboarding

`Overview › Plan` keeps the project's Goal (inline editable or Coordinator-refreshable), To-do checkboxes with Undo and live linked thread states, and Decisions. It also includes a collapsible **Loose threads** harvester that scans chat and deduplicates against active work.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-plan-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/overview-plan-light.png" />
  <img alt="Loom Overview Plan sheet with inline Goal editing, interactive To-do checkboxes, and linked thread states" src="docs/images/overview-plan-dark.png" />
</picture>

- **Structured Project Memory.** Memory carries path-scoped entries, subsystem hubs, and reserved 8 KB brief quotas. It tracks provenance with read-time `Needs review` badges for dead paths and supports offline patch dreaming with Undo.
- **Files and Tooling notes.** Attach project context files in `Overview › Files` and inspect harness or sandbox friction in the **Tooling notes** popover.
- **Onboarding, Feature Tour, and What's New.** First open walks through a 3-step checklist (`pi` detection, optional `loomctl` PATH install, and first project). Loom also includes a 0-token **Interactive Feature Tour** sandbox and a visual **What's New** sheet after updates.

### 4. Split-pane terminal and prose command actions

Press `⌘J` to open your own shell directly in the project's repository (with a multi-repo folder switcher) or the active thread's worktree. The shell is your own login shell with a scrubbed environment so git signing works cleanly.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/terminal-split-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/images/terminal-split-light.png" />
  <img alt="Loom bottom terminal pane with three Ghostty-style binary split panes" src="docs/images/terminal-split-dark.png" />
</picture>

- **Ghostty-style binary splits.** Split right (`⌘D`), split down (`⇧⌘D`), jump panes (`⌥⌘←/→/↑/↓`), and close (`⌘W`, with busy-job approval). The terminal supports full TUI mouse reporting, configurable Option-as-Meta (`Both`, `Left only`, or `Off`), styled underlines, and theme-matched OSC colors.
- **Prose Run, Stage, and Copy.** Fenced shell blocks in agent replies show hover **Run**, **Stage**, and **Copy** controls. Inline commands open a **Run / Paste / Copy** menu.
- **Listening ports chip.** Threads and terminals detect listening TCP ports (`LOOM_PORT_OFFSET` and optional `.loom/ports.json` labels). Click the `:port` chip to open the port in a browser or stop a verified PID.

---

## How it works

| Layer | How Loom runs it |
| --- | --- |
| **Coordinator** | One persistent project conversation with effort-first routing, batched read hops (`read_thread`, `read_github`), 14-day local EWMA routing calibration, and preview cards for remote writes. |
| **Code threads** | Each runs in its own git worktree (`loom/<project>/<thread>`), pulls `origin/<base>` with offline fallback, receives a deterministic `LOOM_PORT_OFFSET` slot, and runs optional `setup_cmd` and `teardown_cmd` hooks. |
| **Research threads** | Dedicated `pi` sessions for investigations, reviews, or writing with no code worktree overhead. |
| **Build hygiene** | New Rust worktrees APFS-clone a recent matching `target/debug`. Loom sweeps git-ignored build output automatically a day after a thread finishes. |
| **Any model** | Runs on `pi`, reaching all configured model backends. Switch Model, Effort, Advisor, or Auto-pilot chips in place, hide unused models in Settings, or **Start fresh** in the same worktree with a handoff packet. |
| **Local storage** | Projects, transcripts, memory, checkpoints, and prefs live under `~/Library/Application Support/Loom`. |

---

## Safety and merges

- **Fail-closed tool scope and circuit breakers.** Threads run in `acceptEdits` mode with verb-specific permission cards and optional per-project `pre_tool` policy scripts. Unrecognized tools and unparseable shell commands always ask. A 5-repeat loop guard and 3-denial circuit breaker stop runaway turns automatically.
- **Per-project PR landing modes.** Choose **Sign & merge** (default) or **Sign & push PR**. With **Sign & push PR**, Loom signs commits once and pushes a Ready PR. You can watch live `CI` and review badges on the Review strip, then merge without re-signing. Workers inherit your configured git identity and commit unsigned so signing never stalls mid-turn. Hub signs once on the host at Land.
- **Explicit destinations.** Every landing button names its exact target: **Merge PR #N**, **Sign & push PR**, **Open PR**, or **Merge locally**.

> [!IMPORTANT]
> **What "local" means:** the app, data, sessions, and coordination stay on your Mac. Inference runs through your own signed-in `pi` CLI, and Loom holds no credentials. Loom never pushes to a remote unless you enable **Pull requests** in project settings or approve an explicit push or PR action.

---

## Command line tools

`loomctl` ships inside `Loom.app/Contents/MacOS/loomctl` (symlinked to `/opt/homebrew/bin/loomctl` by the installer and Homebrew cask):

| Command | What it does |
| --- | --- |
| `loomctl --version` | Prints the `loomctl` version. |
| `loomctl doctor [--json]` | Probes the `pi` CLI, version, and sign-in state. |
| `loomctl status [--home dir] [--json]` | Lists projects and threads on disk. |
| `loomctl inspect <project> [--prompts] [--thread <tid>] [--snapshot]` | Prints effective settings, prompt bucket breakdowns, or opt-in prompt snapshots. |
| `loomctl pre-tool <project> [get \| set <path> \| clear]` | Reads, sets, or clears a project's `pre_tool` policy script. |
| `loomctl update [version] [--check] [--force] [--no-relaunch]` | Downloads, SHA-256 checks, and atomically swaps `/Applications/Loom.app`. |
| `loomctl swap --wait-pid <pid> --staged <path>` *(internal)* | Detached atomic bundle swapper with `hub.lock` health probes and automatic crash rollback. |
| `loomctl smoke <r2..r32>` *(dev)* | Runs real-CLI end-to-end product tests via the Hub. |

---

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `⌘K` | **Quick Jump & Full-Text Search** (`Tab` switches `All` ↔ `Messages`) |
| `⌘N` | **New Project** |
| `⌘[` | **Back to Coordinator** |
| `⌘]` / `⌥⌘]` | **Next / Previous Needs You** |
| `⇧⌘D` | **Review Changes** (in a thread) · **Split Terminal Down** (in terminal) |
| `j` / `k` / `[` / `]` | **Next / Previous Hunk & File** (in Review) |
| `⇧⌘H` | **Checkpoints** (revert files or chat to an earlier turn) |
| `⌘J` | **Toggle Bottom Terminal** |
| `⌘D` / `⌘W` | **Split Terminal Right** / **Close Split Terminal Pane** (or **Hide Single-Pane Terminal**) |
| `⌥⌘←/→/↑/↓` | **Navigate Terminal Split Panes** |
| `⇧⌘P` | **Improve Prompt** (read-only Depth Slip rewrite with Undo, also `/better`) |
| `⇧⌘I` / `⌃⌘I` | **Ideas** (Coordinator light-bulb popover) / **Thread Details** |
| `Enter` / `⇧⌘↩` / `⌘↩` | **Queue Follow-Up** / **Steer Working Thread** / **Stop Active Turn & Send** |
| `⌃S` | **Stash / Restore Composer Draft** |
| `⇧⌘B` / `⌥⇧⌘B` / `⌥⌘I` | **Toggle 56 pt Icon Sidebar** / **Hide Sidebar Completely** / **Toggle Right Rail** |
| `⌥⌘F` | **Filter Projects** |
| `⌘;` / `⌘,` | **Project Settings** / **Loom Settings** |

---

## Build from source

Requires **macOS on Apple silicon**, **Rust** (see `rust-toolchain.toml`), and **Python 3** (standard library only).

```bash
git clone https://github.com/derektraini/loom.git
cd loom
./bin/agent-cli state      # check toolchain, target folder, and Rune pin
./bin/agent-cli build      # build loom, loomctl, and loom-fakeagent
./bin/agent-cli gate       # run static checks, clippy, and the full test suite
scripts/dev.sh             # build and launch Loom Dev (isolated data folder)
```

<details>
<summary><strong>Loom Dev, local ToT build-and-swap, headless scenes, and releases</strong></summary>

### Run Loom Dev safely beside installed Loom

Never point a source build at `~/Library/Application Support/Loom`. `scripts/dev.sh` (or `./bin/agent-cli dev launch`) builds and opens **Loom Dev.app** using `~/Library/Application Support/Loom Dev`. See [docs/loom-dev.md](docs/loom-dev.md).

### Local ToT build-and-swap and revert to latest release

Under **Loom Settings › Advanced › Developer**, you can build Top-of-Tree directly from your local checkout and atomically swap `/Applications/Loom.app` via `loomctl swap`. The swap enforces active-thread guards, 15 s `hub.lock` health probes, and automatic crash rollback. You can also revert to the latest GitHub Release from the same section.

### Headless UI scenes and playground

```bash
./bin/agent-cli scene queue --out .scratch/scenes
scripts/playground.sh
```

### Code signing and release DMG

`scripts/bundle.sh` builds and signs `target/Loom.app` via `scripts/sign.sh`. `scripts/dist.sh` packages the release disk image and `.sha256` checksum. See [docs/releasing.md](docs/releasing.md).

</details>

---

## More documentation

- **Getting started:** [Install and setup](docs/install.md) · [Troubleshooting](docs/troubleshooting.md) · [Configuration](docs/configuration.md)
- **Internals and dev:** [Architecture](docs/architecture.md) · [Loom Dev](docs/loom-dev.md) · [Releasing](docs/releasing.md) · [Docs index](docs/README.md)
- **Contributing and design:** [Contributing](CONTRIBUTING.md) · [Design system](DESIGN.md) · [Product principles](PRODUCT.md) · [Agent instructions](AGENTS.md)
- **Release history:** [Changelog](CHANGELOG.md) · [Status and known gaps](STATUS.md) · [GitHub Releases](https://github.com/derektraini/loom/releases)

---

## License

[MIT](LICENSE). The bundled Allo Variable, Geist Serif, and Geist Mono fonts are under the SIL Open Font License 1.1 ([assets/fonts/OFL.txt](assets/fonts/OFL.txt)).
