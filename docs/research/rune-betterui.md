# Evaluating `anak1n-twelf/rune-betterui` for Loom

Research on adopting [`anak1n-twelf/rune-betterui`](https://github.com/anak1n-twelf/rune-betterui)
(v0.7.3, MIT, December 2026) as a replacement or evolution for Loom's existing generative UI
(`loom_core::openui` + `loom_app::view::openui`).

---

## Executive verdict

**Recommendation: Do not run `rune-betterui`'s JavaScript plugin directly or port all ~75
components. Evolve Loom's native Rust generative UI (`openui`) on `rune-kit` + `rune::Shape` to
adopt BetterUI's best UX patterns in phases.**

There are **three genuinely viable architectural paths** to evaluate, because **Rune at Loom's
exact pinned revision (`58a7e243`) already ships `crates/rune-psychoscript`** — a sandboxed
pure-Rust PsychoScript (JS/TS) VM whose scripts build `rune::El` trees directly through `@rune/ui`
with `Host::register_module`, `Host::async_function`, and `ScriptOptions::node` — and
`anomalyco/opencode-rune` ships `crates/opencode-plugin-runtime` as the `@opencode/plugin` host:

1. **Path A (Recommended) — Evolve Loom's native Rust `openui` selectively on `rune-kit` +
   `rune::Shape`:** Adopt BetterUI's high-ROI UX upgrades (native charts/metrics, `Choice` /
   `Suggestions`, reply-once locking + "Change", composer-submit retirement, upgraded tables with
   Copy CSV, and Phase-2 card-scoped `$var` validated forms) while keeping Loom's single-source-of-truth
   compact prompt (~850 → ≤1,500 tokens), `Confirm::OpenUi` safety, `F-07` thread-title resolution,
   `DESIGN.md` tokens, and `tear-pbt` bounds.
2. **Path B — Wholesale Rust port of BetterUI's ~75-component catalog:** Avoids a JS VM, but pays
   a large LOC, maintenance, and prompt-token cost for consumer/off-domain widgets (`Weather`,
   `Ticker`, `ProductCard`, `Carousel`, `Video`, `Kanban`), 17 off-brand themes, and features that
   duplicate Loom's native surfaces.
3. **Path C — Run `rune-betterui` JS largely as written on Rune (`opencode-plugin-runtime` or
   `rune-psychoscript`):**
   - **C1 (`opencode-plugin-runtime` as a Cargo dep): Reject.** Currently pinned 323 Rune commits
     behind Loom (`d1bc8097` vs Loom's `58a7e243`), targets contract `1.19` (BetterUI 0.7.3 expects
     `1.22`), conflicts with Loom's single-rev Rune pin (`scripts/check_rune_pins.py`), drags in
     OpenCode's theme (`opencode-ui` / `rune-theme-opencode`) and unrelated host stacks (`cpal`
     audio, `tungstenite`/`rustls`, `qrcode`, `browser-policy`), and still omits ~15 `ui.*` nodes
     that live in `opencode-rune/apps/desktop`.
   - **C2 (`rune-psychoscript` directly at rev `58a7e243` + Loom shim layer): Technically buildable,
     but worse trade-off than Path A.** Running BetterUI on `rune-psychoscript` requires writing and
     maintaining ~20 custom `ui.*` `HostNode`s plus ~9 host service shims (`Server`, `Store`,
     `Theme`, `Images.FromSvg`, `Clipboard`/`System`, `Toast`, `Composer`, `App`, `Dialog`) and
     *still* requires forking BetterUI's JS to restore Loom's non-negotiable safety and design
     invariants (`confirm:` on destructive buttons, `t-NNNN` thread-title resolution, Warm Linen &
     Cobalt-Indigo tokens instead of `palette.js`, Mix 2 `Notice` instead of 3 pt left bars, vector
     icons instead of emoji/arrows, and strict settled parsing for `loomctl smoke r26`). Meanwhile,
     Loom's direct Rust `rune-kit` already provides **stronger** native primitives than OpenCode
     Rune's JS bridge (native `rune_kit::{BarChart, LineChart}` + GPU `rune::Shape` instead of
     SVG-string rasterization). **Only revisit Path C2 if Loom independently commits to hosting a
     general-purpose third-party JS plugin ecosystem.**

---

## Comparing the three paths

| Criterion | Path A: Evolve Rust `openui` on `rune-kit` (Recommended) | Path B: Full Rust port of BetterUI (~75 comps) | Path C2: Run BetterUI JS via `rune-psychoscript` (`58a7e243`) |
|---|---|---|---|
| **Runtime & deps** | 0 new runtime deps; pure Rust on pinned `rune` + `rune-kit` | 0 new runtime deps; huge internal Rust surface | Adds `rune-psychoscript` + `anomalyco/psychoscript` (use precompiled `.psbc` in `build.rs` to avoid 15 `oxc_*` compiler crates in release) |
| **Chart quality** | Native GPU vectors (`rune_kit::{BarChart, LineChart, ProgressCircle}` + `rune::Shape`), crisp at any zoom, native hover readouts | Same native GPU vectors, plus low-ROI exotic charts (`Funnel`, `Scatter`, `Heatmap`) | SVG strings built in JS → `Images.FromSvg` rasterization via `resvg`/`ImageCache` (static images, no hover readouts, fixed viewBox) |
| **Transport & streaming** | Inline ```` ```openui ```` fence via `Markdown::code_frame`; streams per statement | Inline fence | Must bypass BetterUI's `<!--betterui -->` footer REST poller and invoke its `AddCodeBlock` callback from `code_frame` |
| **Safety (`confirm:`)** | First-class `Confirm::OpenUi` modal with agent sentence + literal `what_it_does` payload | Preserved | **Broken without forking BetterUI JS:** `Button`/`Option`/`Submit` have no `confirm:` param and lock the card *before* `Server.RequestAsync` resolves |
| **DoS / sandboxing** | Deterministic static Rust caps (`MAX_WORK`, `MAX_DEPTH`, `MAX_TABLE_CELLS`, `MAX_STRING_BYTES`), `tear-pbt` fuzzed | Same | VM-enforced `time_limit` (default 250 ms CPU slice) + `memory_limit` (default 64 MiB heap) stop infinite hangs/OOM, but a 250 ms UI-thread slice still drops 15–30 frames |
| **`DESIGN.md` & lint compliance** | 100% native Warm Linen / Cobalt-Indigo `Kit`, Mix 2, `trunc.rs`, vector icons, `F-07` thread titles | High maintenance to keep 75 widgets compliant | **Conflicts out of the box:** hardcoded `palette.js` hex colors, 3 pt left bars on `Notice`, Unicode glyphs (`★`, `☀`, `↑`/`↓`), no `F-07` `t-NNNN` title resolution, no `trunc.rs` |
| **Prompt & KV-cache cost** | Auto-generated from Rust table, ~850 → ≤1,500 tokens, zero drift | Large prompt (~3–5k tokens) or on-demand skill | ~22 KB (~5,500 tokens) hand-maintained `SKILL.md` |
| **Upstream sync benefit** | Cherry-pick UX patterns & catalog ideas | None | Only survives if BetterUI JS is **unforked** — which is incompatible with Loom's `confirm:`, `F-07`, and `DESIGN.md` invariants |

---

## Deep dive on Path C: Running BetterUI JS on Rune

### C1. Can Loom use `anomalyco/opencode-rune/crates/opencode-plugin-runtime` as a library?

Checked directly against `anomalyco/opencode-rune` (`dev` and `main` branches): **no, not cleanly**.

1. **Incompatible Rune revision:** `opencode-rune/Cargo.toml` pins `anomalyco/rune` at
   `d1bc8097ac0fc9231a1e20c6ba032f9107046232` (2026-12-13) — **323 commits behind** Loom's pin
   (`58a7e2436740f2a9f07d8ba8cce3da988f0f83aa`, 2026-12-14). `scripts/check_rune_pins.py` requires
   one unified Rune commit across the workspace (and Rust cannot mix `rune::El` types across two
   revisions). `opencode-rune` also pins `rune-kit = { package = "rune-kit-core" }` and applies
   different `[patch.crates-io]` patches (`vendor/libmimalloc-sys`, `wgpu-hal`, `winit`,
   `sctk-adwaita`, `parley_engine`, `naga`).
2. **Contract version gap:** `opencode-rune/crates/opencode-plugin-spec/contract.json` on both
   `dev` and `main` declares contract `1.19`, whereas `rune-betterui` 0.7.3 targets contract `1.22`
   (`ui.slider`, `ui.tabs`, `ui.collapsible`, `ui.markdown.onLink`, `Composer.Submitted`).
3. **Heavy unrelated dependency graph:** `crates/opencode-plugin-runtime/Cargo.toml` depends on 8
   OpenCode workspace crates (`opencode-plugin-spec`, `opencode-ui`, `opencode-kit`,
   `opencode-i18n`, `opencode-platform`, `browser-policy`, `net-trust`, `harness-log`),
   `rune-theme-opencode`, `cpal` (macOS audio), `tungstenite` + `rustls-tls-webpki-roots`
   (WebSockets), `qrcode`, `toml_edit`, and `notify`.
4. **Still incomplete UI surface:** `opencode_plugin_runtime::ui_nodes::base_nodes`
   (`crates/opencode-plugin-runtime/src/ui_nodes.rs:101`) hardcodes OpenCode's palette
   (`opencode_ui::palette::{kit, pal, token}`) and implements only 16 contract nodes (`frame`,
   `listbox`, `option`, `divider`, `icon`, `metric`, `keybind`, `button`, `iconButton`, `radio`,
   `checkbox`, `badge`, `loader`, `serverIndicator`, `progressCircle`, `segmented`). Every
   app-integrated widget BetterUI relies on (`field`, `select`, `slider`, `tabs`, `collapsible`,
   `image`, `video`, `markdown`, `code`, `diffView`, `dragItem`, `dropZone`, `shimmer`,
   `settingsList`, `settingsRow`, `genUi`) lives in `opencode-rune/apps/desktop`, not in the
   reusable runtime crate.

### C2. Running BetterUI directly on `rune-psychoscript` (already at rev `58a7e243`)

`rune-psychoscript` sits right inside Loom's already-pinned `anomalyco/rune` checkout
(`crates/rune-psychoscript`) and builds pure Rust (`#![forbid(unsafe_code)]`) with:

- `ScriptOptions::setup(|host: &mut Host<'_>| …)` (`host.register_module`, `host.async_function`,
  `host.signal`, `host.global`)
- `ScriptOptions::node(HostNode::new(name, build))` for registering custom `ui.*` constructors
- `ScriptOptions::time_limit` (default 250 ms `Clock::ThreadCpu` slice) and `memory_limit` (default
  64 MiB heap)
- Precompiled `.psbc` support (`default-features = false, features = ["runtime", "serde"]` at
  runtime + `compiler` in `build.rs` via `precompile_module`), avoiding linking `oxc_*` into the
  shipped `loom` binary.

#### Exact shim surface required to run `rune-betterui` on `rune-psychoscript`

Built-in `@rune/ui` in `rune-psychoscript` (`src/ui/nodes.rs:39`) provides **only 9 primitives**:
`row`, `col`, `box`, `spacer`, `text`, `rich`, `virtualList`, `each`, `hex`. Auditing every call in
`betterui/init.js` and `betterui/components.js` yields the exact shim inventory Loom would need:

| Layer | Required by `rune-betterui` | What Loom must shim |
|---|---|---|
| **Built-in `@rune/ui` (9, already present)** | `row`, `col`, `box`, `spacer`, `text`, `rich` | Re-export `@rune/ui` as `@opencode/ui` via `Host::register_module` |
| **Layout & visual `HostNode`s (5)** | `ui.frame`, `ui.divider`, `ui.icon` (~70 OpenCode icon names + aliases), `ui.shimmer`, `ui.metric` | Register via `ScriptOptions::node`; map ~70 icon names to Loom/kit vector `Icon`s; map `ui.metric` to `rune_kit::RollingText` or tabular text |
| **Control `HostNode`s (9)** | `ui.button`, `ui.iconButton`, `ui.field`, `ui.select`, `ui.slider`, `ui.tabs`, `ui.collapsible`, `ui.progressCircle` | Bridge each to `rune_kit` controls; **`ui.field`** requires a `ctx.CreateEditor` → `UiState` `rune::TextEdit` registry; **`ui.select`** requires controlled open-state in `UiState` + Loom's overlay `layer` |
| **Rich/media/plugin `HostNode`s (11)** | `ui.image`, `ui.markdown` (with `onLink`), `ui.code`, `ui.diffView`, `ui.video`, `ui.dragItem`, `ui.dropZone`, `ui.settingsList`, `ui.settingsRow`, `ui.genUi` | `ui.image` must resolve SVG chart ids from `Images.FromSvg` while **blocking** remote `http(s)` `src` fetches (locality); `ui.markdown`/`ui.code`/`ui.diffView` bridge to `rune_kit`; `video`/`dragItem`/`dropZone`/`settings*`/`genUi` stubbed or omitted |
| **`@opencode/plugin` module & `ctx` (12)** | `defineWindow`, `GetService`, `CreateSignal`, `CreateEditor`, `AddCodeBlock`, plus optional `AddSlot`, `AddCodeBlockAction`, `AddDialog`, `AddPanel`, `AddCommand`, `AddMenuItem`, `AddSettingsPage`, `AddSetting` | Wire `AddCodeBlock` into `prose::markdown`'s `code_frame` (bypassing `AddSlot` footer polling); wire `CreateSignal` to VM re-render + `UiState` `card_rev`; stub panel/settings/menu registrations |
| **Host services (14 probed, ~9 active)** | `Server` (`RequestAsync("POST", …/prompt)`), `Store` (`SessionValue`/`Value`), `Theme` (`IsDark`, `Resolve`, `Changed`), `Images` (`FromSvg`, `Release`), `System`/`Clipboard` (`CopyText`), `Toast` (`Success`/`Error`), `Composer` (`Submitted`), `App` (`ReducedMotion`), `Console` (`Warn`), optional `Dialog`/`I18n`/`Contracts`/`Layout` | Map ~50 OpenCode semantic color tokens (`text-strong`, `text-weak`, `icon-weak`, …) to Loom's `Kit`; rasterize SVG chart strings via `rune-resvg`/`ImageCache` for `Images.FromSvg`; intercept `Server.RequestAsync` to dispatch `Command::Send` |

#### How Path C2 maps onto Loom's safety, design, and budget invariants

| Invariant | Status under unforked Path C2 | Why |
|---|---|---|
| **Destructive confirmation (`Confirm::OpenUi`)** | **Fails** | BetterUI's `lang.js`/`components.js` has no `confirm:` attribute. `init.js:367` marks `block.answered = mine` and locks the card synchronously *before* `sendPrompt` runs. Enforcing confirmation requires forking BetterUI's JS language & components. |
| **`ActionTarget::refused` live checks** | **Partial** | Can be enforced inside the `Server.RequestAsync` shim (returning `false` rolls back `block.answered`), and streaming/read-only state can be passed in `props`. |
| **No remote network fetches (`STATUS.md` "Local")** | **Passable via shim** | `ui.image` and `ui.video` shims can drop `http(s)://` URLs and allow only local `Images.FromSvg` ids. |
| **DoS protection (CPU / memory)** | **Stronger than raw JS, weaker than Rust caps** | `rune-psychoscript` enforces `time_limit` (CPU slice) and `memory_limit` (heap cap), preventing hangs/OOM even though `lang.js` lacks `MAX_WORK`/`MAX_DEPTH`/`MAX_STRING_BYTES`. However, hitting a 250 ms slice still stalls the UI thread for 15–30 frames (vs sub-millisecond cap rejection in Rust). |
| **`DESIGN.md` & static lints** | **Fails without forking BetterUI JS** | `palette.js` injects Apple-blue/glass hex fills; `Notice` draws a 3 pt left border (violates Mix 2); `Weather`/`ProductCard`/`DataTable` emit Unicode emoji/arrows (`check_no_glyph_visuals.py`); nothing runs `openui::resolve_thread_ids` (`F-07`) or `trunc.rs`. |
| **Surface budgets (`check_surface_budget.py`)** | **Neutral-to-worse** | The ~20 `HostNode` shims + 9 service bridges + `TextEdit`/overlay/SVG plumbing still add ~1,000–1,500 prod LOC in `loom-app` (roughly equal to Path A Phase 1!), *plus* a new JS VM dependency and ~4,700 LOC of vendored/forked JS. |
| **`loomctl smoke r26` & prompt budget** | **Regresses** | BetterUI's permissive silent-drop parser hides broken model output, its `SKILL.md` is ~5,500 tokens (6.5× Loom's ~850-token auto-generated `prompt_section()`), and missing `confirm:` fails `r26`'s delete case. |

**Bottom line on Path C2:** Running BetterUI on `rune-psychoscript` is real and technically doable
on rev `58a7e243`, not impossible — **but it loses its main advantage (zero-effort reuse of
upstream BetterUI)** the moment Loom enforces `confirm:`, `F-07` thread titles, `DESIGN.md`
tokens, no-emoji rules, and compact prompt generation. At that point Loom would be maintaining both
a 1,000+ LOC Rust host-shim layer *and* a forked JS plugin, while getting worse charts (rasterized
SVG images instead of native `rune_kit::{BarChart, LineChart}` + `rune::Shape`).

---

## Side-by-side comparison: Loom `openui` vs `rune-betterui`

| Dimension | Loom `openui` (today) | `rune-betterui` (v0.7.3) | Target for Loom (Path A) |
|---|---|---|---|
| **Implementation** | 1,754 prod LOC pure Rust (`loom-core/src/openui.rs`: 1,280; `loom-app/src/view/openui.rs`: 474) | ~4,700 LOC JS plugin (`init.js`, `components.js`, `lang.js`, `charts.js`, `palette.js`) | Pure Rust on `rune` + `rune-kit` (extract `crates/loom-genui` to keep `loom-core` under budget) |
| **Transport** | Inline ```` ```openui ```` fence via `Markdown::code_frame` | Hidden `<!--betterui … -->` comment polled via `/api/session/:id/message` into `session.message.footer` | **Keep inline ```` ```openui ```` fence.** Renders inline, streams natively, no REST polling |
| **Catalog size** | 11 components, 3 built-ins (`@Count`, `@Sum`, `@Round`), 2 actions (`@ToAssistant`, `@OpenUrl`) | ~75 distinct components (>100 w/ aliases), 26 helpers, 10 actions (`set`, `toggle`, `push`, `toggleIn`, `remove`, `reset`, `reply`, `open`, `copy`, `seq`) | **Curated ~24–26 components** tuned to engineering orchestration |
| **Prompt & KV-cache cost** | ~3.4 KB (~850 tokens), auto-generated from `COMPONENTS`/`BUILTINS`/`ACTIONS` tables (zero drift), cached in static `system.md` & worker brief | ~22 KB (~5,500 tokens) hand-maintained `SKILL.md` loaded on demand | **Keep auto-generated compact catalog** (target ≤ 6 KB / ~1,500 tokens); never let prompt and parser drift |
| **Parse failure mode** | Strict on settled blocks (error → falls back to plain code); streaming tolerates unfinished tail & forward refs | Permissive (silently drops unknown components and malformed lines); shimmer skeleton while streaming | **Keep strict settled parsing** (catches broken model output in `loomctl smoke r26`) |
| **Safety & DoS bounds** | `Button(..., confirm: "...")` → `Confirm::OpenUi` modal showing agent sentence + literal outgoing payload (`what_it_does`); `Danger` confirms as Danger; live-state re-check (`ActionTarget::refused`); `web_url` (`http`/`https`); `t-NNNN` → title resolution (`F-07`); `tear-pbt` enforced caps (`MAX_SOURCE_BYTES`, `MAX_STATEMENTS`, `MAX_DEPTH`, `MAX_WORK`, `MAX_TABLE_CELLS`) | No `confirm:` dialog (`reply()` fires immediately on click); `open()` only copies URL; no `MAX_WORK`/`MAX_DEPTH`/`MAX_TABLE_CELLS`/string-growth caps in `lang.js` (relies on host VM time/memory watchdog) | **Keep every Loom safety invariant** and extend caps (`MAX_STRING_BYTES`, `MAX_STATE_VARS`, max 1 `reply()` per press) |
| **State & lifecycle** | Stateless / read-only (`$state`, `@Set` rejected); buttons remain live forever after press | `$var` (per-card) & `@var` (session-shared), bound inputs, form validation, **reply-once lock + "Change" unlock**, **composer-submit retires unanswered cards**, local UI state (`Tabs`, `Disclosure`, `DataTable`) | **Adopt** local UI state, reply-once lock + Change, composer-submit retirement, and card-scoped `$var` forms. **Skip** `@var` cross-card shared state |
| **Charts & metrics** | None (`Table`, `KeyValue`, `Progress` only) | 12 chart/data components (`Metrics`, `BarChart`, `LineChart`, `AreaChart`, `StackedBarChart`, `DonutChart`, `BarList`, `ShareBar`, `Sparkline`, `Ring`, `Gauge`, `FunnelChart`, `ScatterChart`, `Heatmap`) via SVG strings | **Adopt core charts natively** with `rune_kit::{BarChart, LineChart, ProgressCircle}` + `rune::Shape` GPU vectors |
| **Theming & visual style** | Loom `Kit` tokens (`DESIGN.md`: Warm Linen & Cobalt-Indigo, Five Inks, Value Inks, `theme::card`) | Own `palette.js` with 17 themes (`neon-eva`, `cyberpunk`, `anime-pastel`, …), dedicated Settings page + gallery; flat-by-default card (`{card: true}` opt-in box) | **Reject** `palette.js` / 17 themes / Settings page. **Adapt** flatter integrated layout and table polish strictly on Loom tokens |
| **Card chrome** | None on rendered OpenUI blocks | Expand dialog, Pin/Unpin → global `Saved` panel, Import dialog, Copy program, Copy CSV | **Adopt** Copy CSV on tables and optional Expand dialog (`view/dialog.rs`). **Reject** Pin/Saved panel and Import dialog |

---

## Feature disposition: Adopt / Adapt / Reject

### Adopt (native Rust implementations)

| BetterUI idea | Why it earns its place in Loom | Native Rune building block |
|---|---|---|
| **Reply-once locking + "Change" unlock** | Today, pressing an OpenUI `@ToAssistant` button leaves it active forever — easy to double-click or mis-click in scrollback. Locking on first reply with `"Sent: …"` + quiet `"Change"` button makes conversational cards trustworthy. | Per-card `GenUiCardState` in `UiState` + `CardLock` enum + disabled `rune_kit::Button` |
| **Composer-submit retires unanswered cards** | Typing a follow-up in the composer makes old choice/form cards stale while data/chart cards remain useful to read. Locking unanswered interactive controls prevents stale prompts without hiding results. | Loom already tracks `stale` on `ConvRow::Entry` (`conversation.rs:101`) and thread turns — retire unanswered interactive controls when superseded |
| **Core data visualizations (`Metrics`/`Metric`, `BarChart`, `LineChart`, `AreaChart`, `BarList`, `ShareBar`, `Ring`/`DonutChart`, `Sparkline`)** | Highest-value visual upgrade for coding & engineering reports (benchmarks, bundle/LOC comparisons, latency trends, cost/test breakdowns) without writing ASCII art or dense tables. | `rune_kit::BarChart` (vertical + `.horizontal()` for `BarList`), `rune_kit::LineChart` (multi-series + hover readout), `rune_kit::ProgressCircle`, and `rune::Shape` (`canvas_with`, `fill_path`, `stroke_path`, `triangles` for area fill & sparklines) |
| **`Choice` / `Option` & `Suggestions` chips** | Cleaner than rows of raw `Button`s for quick follow-ups and option selection, while keeping `confirm:` support for hard-to-undo options. Distinct from hub-level `route_choice` and mid-turn `AskUserQuestion`. | `theme::card` / pressable rows + `rune_kit::Button` / quiet capsule chips |
| **Local UI state (`Tabs`, `Disclosure`/`Accordion`, `DataTable` sort/filter/page + Copy CSV)** | Lets dense benchmark/audit output fold cleanly instead of dumping 80-row tables into the transcript, with zero LLM round trips. | `rune_kit::SegmentedControl::as_tabs()`, `rune_kit::Collapsible` / `Accordion`, `rune_kit::Table`, `Tx::copy` |
| **Table upgrades (`striped`, `compact`, `total`, `highlight: min\|max\|rowmin\|rowmax`, `caption`, full-width ≤4 cols)** | Immediately improves comparison tables (e.g., latency/cost comparisons) and eliminates dead horizontal space on 2–4 column tables. | Direct extension to `view/openui.rs::table` (preserving `F-07` thread-title resolution and USD formatting) |
| **Richer pure expression & formatting helpers** | Adds arithmetic (`+ - * /`), comparisons, ternary `?:`, and formatting helpers (`@Avg`, `@Min`, `@Max`, `@Pct`, `@Money`, `@Compact`, `@Join`) so models stop doing mental math. | Pure evaluator extension in Rust with strict `MAX_WORK` and `MAX_STRING_BYTES` caps |
| **Card-scoped `$var` forms + validation (Phase 2)** | Enables parameter collection (e.g., deploy/benchmark options, filter forms) via `Form`, `Input`, `TextArea`, `Select`, `Segmented`, `Radio`, `Toggle`, `Checkbox`, `Stepper`, `Slider`, `Submit` with inline validation. | `rune_kit::{TextInput, TextArea, Select, SegmentedControl, RadioGroup, Switch, Checkbox, Slider}` backed by `GenUiCardState` in `UiState` |
| **Expand dialog for dense cards (optional)** | Lets wide tables or multi-series charts breathe above the 720/760 pt column cap on demand. | Loom's own `view/dialog.rs` modal sheet (never `rune_kit::Dialog` directly per `DESIGN.md`) |

### Adapt (must conform to Loom's `DESIGN.md` & safety rules)

| BetterUI feature | Conflict with Loom as written | Required Loom adaptation |
|---|---|---|
| **`Notice` / `Callout`** | BetterUI 0.5.0 draws a 3 pt left accent bar. `DESIGN.md` (Mix 2) explicitly forbids thin vertical edge bars on cards. | Draw with Loom's soft tinted banner (`theme::banner`) or concentric 28 pt `theme::state_tile` + Five Inks. |
| **Flat-by-default `Card` (`{card: true}`)** | Loom's `Card` is a lifted neutral surface (`theme::card`); flat-by-default works well for lightweight inline blocks, while boxed cards suit forms and tables. | Support optional `style: "flat" \| "card"` (or keep `Card` lifted and let top-level `Stack`/`Metrics`/`Choice` sit flat without requiring a `Card` wrapper). |
| **Action confirmation** | BetterUI's `reply()` sends immediately on click with no confirmation gate. | Keep `confirm: "…"` on `Button`, `Submit`, `Option`, and `Wizard` final actions, routed through `Confirm::OpenUi` showing both agent claim and Loom's literal outgoing payload (`what_it_does`). |
| **`open(url)` / `Link`** | BetterUI copies URLs instead of opening them. Loom already supports `Action::OpenUrl` via `loom_core::openui::web_url` (`http`/`https` allowlist) + `tx.open_url`. | Keep Loom's `OpenUrl` (with URL shown in tooltip), plus `Copy(text)` action for copying commands/paths/snippets. |
| **Chart & series colors** | BetterUI reads hardcoded hex colors from `palette.js`. | Derive series palette exclusively from Loom's `Kit` tokens: Cobalt-Indigo + Value Inks (`value-string`, `value-number`, `value-path`, `value-info`) + State Inks, tested for ≥ 3:1 contrast in both dark and light themes. |
| **Icons & arrows** | BetterUI uses Unicode glyphs (`★`, `☀`, `↑`/`↓`, `↓ Scroll for more`). Loom forbids ASCII/Unicode glyph visuals (`PRODUCT.md`, `scripts/check_no_glyph_visuals.py`). | Use vector `rune::icon(&ICON, …)` everywhere; zero emoji or symbol glyphs as visuals. |
| **`t-NNNN` thread handles** | BetterUI has no thread-ID concept. | Every new component (Metrics, Choice, Timeline, Steps, Tabs, DataTable, Notice) must route display text through `openui::resolve_thread_ids` (`DESIGN.md` "The Title, Not the Id Rule"). |

### Reject (explicitly out of scope for Loom)

| BetterUI feature | Why Loom should leave it out |
|---|---|
| **`<!--betterui -->` hidden-comment footer transport** | OpenCode-specific workaround for `rune-ui` fence ownership; inferior to inline ```` ```openui ```` fences. |
| **17 themes (`neon-eva`, `cyberpunk`, `anime-pastel`, …) & Settings page** | Violates `DESIGN.md` ("The Quiet Loom", Warm Linen & Cobalt-Indigo, Five Inks) and hits hard `check_surface_budget.py` caps (`loom_settings_tabs: 3/3`, `config_fields: 36/36`). |
| **Global `Saved` / Pin panel & Import dialog** | Duplicates Loom's existing Plan, Files, Library, and Memory surfaces; violates `PRODUCT.md` Principle 1 ("One place for each thing"). |
| **Remote media (`Image`, `Gallery`, `Carousel`, `Video`, `ProductCard`)** | Fetches arbitrary model-supplied external URLs — breaks Loom's locality guarantee (`STATUS.md` "Local") and creates tracking-pixel / SSRF exposure. Local artifacts already have `review-artifacts` + `view/viewer.rs`. |
| **Consumer widgets (`Weather`, `Ticker`, `ProductCard`)** | Off-domain bloat for a coding orchestrator; wastes prompt tokens and maintenance surface. |
| **`Kanban` drag-and-drop** | Duplicates Loom's native threads, queue rail, and plan; fragile inside virtualized scrolling transcripts. |
| **`DiffCard`, nested `Code`, nested `Markdown`** | Loom already renders native ```` ```diff ```` fences (`DiffView` / copyable diff), syntax-highlighted runnable shell fences (`[▶ Run]` / `[▷| Stage]` / `[Copy]`), and full `Markdown` with `[[Word]]` pills in agent prose. |
| **`@shared` cross-card session state** | Cross-message mutable global state complicates persistence, replay, checkpoints, and chat revert (`Chat revert` starts fresh sessions from transcript). Card-scoped `$var` covers real interactive needs cleanly. |
| **`type: "password"` fields** | Models should never collect credentials or secrets inside chat cards; secrets belong in env/keychain outside agent transcripts. |
| **Silent dropping of unknown components on settled blocks** | Hides model hallucinations and breaks `loomctl smoke r26`'s hard-failure contract. |

---

## Loom-specific engineering constraints & risks

### 1. Hard surface budgets (`scripts/check_surface_budget.py`)

Current headroom on `main` (`9e4d4e3b`) is near zero across every enforced cap:

| Metric | Current | Limit | Headroom |
|---|---:|---:|---:|
| `Command` variants (`loom-core/src/hub/mod.rs`) | 86 | 86 | **0** |
| `Config` fields (`loom-core/src/model.rs`) | 36 | 36 | **0** |
| Project Settings tabs | 4 | 4 | **0** |
| Loom Settings tabs | 3 | 3 | **0** |
| `loom-core` prod LOC | 55,396 | 55,400 | **4** |
| `loom-app` prod LOC | 49,592 | 49,650 | **58** |
| `loom-playground` prod LOC | 2,605 | 2,650 | **45** |

**Architectural consequences:**
- **Zero hub/config/settings churn:** Keeping interactive card state in `UiState` (ephemeral + optional lightweight `UiPrefs` map) and routing `reply(...)` through existing `Command::Send` uses **0** new `Command` variants, **0** new `Config` fields, and **0** new Settings tabs.
- **Crate boundary for LOC:** Growing `openui.rs` inside `loom-core` will immediately exceed the 4-LOC headroom. Extracting the pure parser, evaluator, catalog, and `prompt_section()` into a dedicated workspace crate `crates/loom-genui` (zero hub/engine/fs deps, tested with `tear-pbt`) keeps `loom-core` *smaller* than today (-1,280 prod LOC) while giving the renderer clean typed ASTs. On the `loom-app` side, leaning on existing `rune-kit` widgets (`BarChart`, `LineChart`, `Collapsible`, `Accordion`, `DescriptionList`, `Table`, `Slider`, `Switch`, `Checkbox`, `RadioGroup`, `SegmentedControl`, `Select`, `ProgressCircle`) keeps `view/openui.rs` compact; even so, adding charts + interactive state will require a deliberate, scoped `loom-app` budget adjustment (~600–1,200 prod LOC across Phases 1–2).

### 2. Virtualization, `rune::memo`, and `TextEdit` ownership

Loom renders both coordinator and thread transcripts inside `virtual_rows` with per-row `rune::memo`
(`crates/loom-app/src/view/conversation.rs:133`, `crates/loom-app/src/view/thread.rs:1702`):

- Today's `openui` is stateless, so memoizing on `(e.text(), …, k.dark, density, …)` is sound.
- **Critical invariant for stateful cards:** Any card with local state (`Tabs`, `Disclosure`, `DataTable` sort/filter/page, `$var` bindings, `answered` lock) must store its state in a bounded map on `UiState`:
  ```rust
  // Keyed by stable (slug, scope, entry_n, block_index) — LRU capped (e.g. 160).
  pub struct GenUiCardState {
      pub rev: u64,
      pub vars: BTreeMap<String, GenUiVal>,
      pub local: BTreeMap<String, LocalState>,
      pub editors: BTreeMap<String, rune::TextEdit>,
      pub lock: CardLock,
  }
  ```
- Fold `s.genui_rev_for(entry_key)` into both:
  1. the row's `rune::memo` version tuple, and
  2. `Markdown::code_frame_key(...)` (`rune-kit-core/src/markdown/builder.rs:274`) so Markdown's internal block cache refreshes the card without re-laying out surrounding prose.
- Owning `TextEdit` in `UiState::genui_cards` also satisfies Rune's `on_edit(|s: &mut UiState| -> &mut TextEdit)` borrowing contract across virtualized row mount/unmount cycles.
- Remember `clippy::struct_excessive_bools` (`max = 2` bools per struct) and `clippy::allow_attributes = "deny"` — represent card lifecycle state as an enum (`CardLock { Open, Answered { text, choice, mode }, Retired }`) rather than boolean flags.

### 3. Security & evaluator DoS bounds

Expanding from OpenUI's simple assignments to BetterUI-style expressions (`+`, comparisons, ternaries,
helpers, `$var`, actions) introduces new abuse vectors if unchecked:

- **Exponential string/list growth via DAG refs:** `a = "xxxx"; b = a + a; c = b + b; ...` reaches
  gigabytes in 30 statements even with cycle detection. Enforce `MAX_STRING_BYTES` (e.g. 16 KiB per
  value) and `MAX_LIST_ITEMS` (e.g. 500) alongside `MAX_WORK = 20_000` across both render-time and
  action-time evaluation.
- **Action safety:**
  - Keep `confirm:` on `Button`, `Submit`, `Option`, and `Wizard` final actions; render through
    `Confirm::OpenUi` with Loom's own literal outgoing message (`what_it_does`).
  - Cap `seq(...)` to at most **one** `reply(...)` per user press, and if any step in `seq(...)`
    requires confirmation, confirm before running the sequence.
  - Keep `ActionTarget::refused(s)` live re-check on press (paused project, deleted thread,
    read-only handoff packet, streaming reply).
  - Extend `crates/loom-core/tests/pbt_pure.rs` (`tear-pbt`) to fuzz the new parser, expression
    evaluator, and action evaluator for panic-freedom and strict cap compliance.

### 4. Prompt token cost & model compliance

- Today's `openui::prompt_section()` is ~850 tokens, statically cached at the front of `system.md`
  (`crates/loom-core/src/coordinator/prompt.rs:880`) and worker briefs (`threads.rs:3615`).
- BetterUI's `SKILL.md` is ~5,500 tokens — too heavy to inject unconditionally into every worker
  brief and coordinator prompt.
- **Mitigation:**
  - Keep `prompt_section()` auto-generated from the Rust catalog and budget it to **≤ 1,500 tokens**
    (compact 1-line signatures + 2 short examples instead of verbose tutorials).
  - Gate every catalog expansion with `loomctl smoke r26` (extended to cover charts, choices,
    interactive forms, and destructive confirms on `gemini-4-neon` and `claude-opus-5-5`) to measure
    parse-success rate, appropriate restraint (not emitting cards for trivial replies), and
    `confirm:` compliance before shipping.

---

## Recommended phased migration plan (Path A)

All phases preserve backward compatibility with existing ```` ```openui ```` blocks stored in past
`conversation.jsonl` and `transcript.jsonl` logs.

### Phase 1 — High-value native visuals, choices & card locking (biggest ROI, smallest risk)

1. **Crate & evaluator upgrade (`crates/loom-genui` or `openui.rs`):**
   - Keep ```` ```openui ```` fence syntax and backward-compatible positional/named args.
   - Add pure expressions (`+ - * /`, comparisons, `?:`) and formatting helpers (`@Avg`, `@Min`,
     `@Max`, `@Pct`, `@Money`, `@Compact`, `@Join`) with `MAX_WORK` + `MAX_STRING_BYTES` caps and
     `tear-pbt` tests.
   - Add stateless/local-state components:
     - **Data:** `Metrics` / `Metric` (with optional `sparkline`), `BarChart`, `LineChart`,
       `AreaChart`, `BarList`, `ShareBar`, `Ring` / `DonutChart`, `Sparkline`.
     - **Structure & Content:** `Notice` (Mix 2 tinted banner / state tile), `Tabs`, `Disclosure` /
       `Accordion`, `Steps` / `Timeline`, upgraded `Table` (`striped`, `compact`, `total`,
       `highlight`, `caption`, Copy CSV) and `DataTable` (local search, sort, pagination, Copy CSV).
     - **Interaction:** `Choice` / `Option` (pick-one, `confirm:` supported), `Suggestions` chips,
       `Copy(text)` action.
2. **Card lifecycle (`UiState::genui_cards`):**
   - Local UI state (`Tabs` active index, `Disclosure` open set, `DataTable` sort/filter/page,
     `BarChart`/`LineChart` hover index) + `card_rev` plumbed into `rune::memo` and
     `Markdown::code_frame_key`.
   - Reply-once locking (`CardLock::Answered`) with `"Sent: …"` + quiet `"Change"` unlock, plus
     automatic retirement of superseded unanswered interactive cards when the user sends a new
     message (`stale` / composer submit).
3. **Verification:**
   - Extend `crates/loom-playground/src/stories/openui.rs` with chart/choice/table presets.
   - Add headless scene + light/dark PNG review + `ui_flows` interaction tests + `r26` vibe tests.

### Phase 2 — Card-scoped `$var` state & validated forms

1. Add `$var = expr` declarations, bound controls (`Input`, `TextArea`, `Select`, `Segmented`,
   `Radio`, `Toggle`, `Checkbox`, `Stepper`, `Slider`, bound `Checklist`), `Form`, and `Submit`
   with field validation (`required`, `min`, `max`, `minLen`, `maxLen`, `type: number|email|url`).
2. Add `set($x, expr)`, `toggle($x)`, `reset()`, and `seq(...)` (max 1 `reply`, confirmation-aware).
3. Add optional **Expand** modal (`view/dialog.rs`) for dense charts and wide tables.
4. Keep `@shared` cross-card state and `type: "password"` out.

### Phase 3 — Real-model evaluation & polish

1. Expand `crates/loomctl/src/cmd/smoke_openui.rs` (`r26`) with chart, choice, form, and
   confirm-required cases; benchmark parse rate, latency, and visual quality against current baseline
   on both Coordinator (`gemini-4-neon`) and Thread (`claude-opus-5-5`) defaults.
2. Tune `prompt_section()` wording based on actual `r26` failures (e.g., over-emitting cards on
   simple answers, mis-sized tables, missing `confirm:`).

---

## Open questions to decide before Phase 1

1. **Workspace crate split:** Extract `loom_core::openui` into a new `crates/loom-genui` crate
   (keeps `loom-core` under its 55,400 prod LOC ceiling by freeing 1,280 LOC) vs. raising
   `check_surface_budget.py` limits for `loom-core` + `loom-app`?
2. **General JS plugin host appetite:** If Loom ever wants user-installable third-party plugins
   beyond generative UI, `rune-psychoscript` (Path C2) is already available at rev `58a7e243` and
   changes the ROI math. Assuming generative UI stays built-in, Path A wins cleanly.
3. **Fence language:** Stay strictly on ```` ```openui ```` (cleanest, zero collision with code
   examples) or also accept ```` ```betterui ````?
4. **Persistence of answered state across restart:** Is in-memory + `stale`-row retirement enough
   (zero on-disk schema change), or should `answered` lock state persist in `UiPrefs` (`state.json`)
   so an answered choice card still shows `"Sent: …"` after app relaunch?
5. **Mermaid diagrams (`rune-mermaid`):** Separate from generative UI, Loom's pinned Rune rev
   `58a7e243` already includes `rune-mermaid` (flowcharts, sequence, state, gantt, timeline, pie,
   XY charts) natively in Rust — enabling `rune-kit/mermaid` in `Markdown` would cover architecture
   and flow diagrams with near-zero LOC, keeping generative UI focused purely on data cards,
   metrics, charts, tables, choices, and forms.
