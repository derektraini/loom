---
name: Loom
description: A local Claude Projects for the Mac. One quiet conversation, and threads woven out of sight.
colors:
  indigo-deep: "#181a4a"
  indigo-contrast-light: "#1e2d8a"
  indigo-core: "#2c45dc"
  indigo-bright: "#3b50df"
  indigo-soft: "#849eff"
  indigo-pale: "#bed0ff"
  frame-dark: "#131216"
  rail-dark: "#161519"
  page-dark: "#1a191d"
  card-dark: "#222126"
  raised-dark: "#292732"
  lifted-dark: "#312f3b"
  ink-dark: "#eceae6"
  ink-muted-dark: "#a8a5a0"
  ink-faint-dark: "#8c8984"
  contrast-dark: "#bed0ff"
  card-edge-dark: "#eceae612"
  hairline-dark: "#eceae61f"
  scrim-dark: "#00000073"
  loom-indigo-dark: "#849eff"
  primary-dark: "#3b50df"
  focus-dark: "#bed0ff"
  ready-dark: "#6ad496"
  waiting-dark: "#f0bd52"
  failed-dark: "#ff8e92"
  pi-blue-dark: "#6bb0ff"
  page-light: "#f7f5f0"
  rail-light: "#f1efea"
  sidebar-light: "#ece9e2"
  card-light: "#ffffff"
  raised-light: "#ebe8f2"
  lifted-light: "#e3dfd6"
  ink-light: "#232220"
  ink-muted-light: "#5c5953"
  ink-faint-light: "#726f68"
  contrast-light: "#1e2d8a"
  card-edge-light: "#23222014"
  hairline-light: "#23222021"
  scrim-light: "#00000047"
  loom-indigo-light: "#2c45dc"
  primary-light: "#2c45dc"
  focus-light: "#2c45dc"
  ready-light: "#126a3d"
  waiting-light: "#8d5200"
  failed-light: "#a62b33"
  pi-blue-light: "#1c62b6"
  mark-indigo: "oklch(0.52 0.17 282)"
  mark-teal: "oklch(0.52 0.07 195)"
  mark-green: "oklch(0.52 0.07 150)"
  mark-amber: "oklch(0.57 0.08 68)"
  mark-rose: "oklch(0.52 0.09 12)"
  mark-slate: "oklch(0.48 0.035 272)"
  mark-night: "oklch(0.32 0.08 282)"
  mark-ink: "oklch(0.985 0.008 282)"
  value-string-dark: "oklch(0.78 0.12 150)"
  value-number-dark: "oklch(0.77 0.12 60)"
  value-path-dark: "oklch(0.76 0.11 310)"
  value-info-dark: "oklch(0.72 0.1 250)"
  value-string-light: "oklch(0.45 0.11 150)"
  value-number-light: "oklch(0.48 0.13 50)"
  value-path-light: "oklch(0.39 0.16 310)"
  value-info-light: "oklch(0.46 0.12 250)"
typography:
  hero:
    fontFamily: "Geist Serif, Georgia, serif"
    fontSize: "28px"
    fontWeight: 400
    lineHeight: "34px"
  place:
    fontFamily: "Geist Serif, Georgia, serif"
    fontSize: "20px"
    fontWeight: 400
    lineHeight: "24px"
  title:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "14px"
    fontWeight: 500
    lineHeight: "21px"
  body:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "14.5px"
    fontWeight: 400
    lineHeight: "23.5px"
  ui:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "20px"
  label:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "13px"
    fontWeight: 500
    lineHeight: "20px"
  caption:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "18px"
  caption-strong:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "12px"
    fontWeight: 500
    lineHeight: "18px"
  small:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: "12px"
  small-wrap:
    fontFamily: "Allo Variable, -apple-system, sans-serif"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: "16px"
  tech:
    fontFamily: "Geist Mono, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "18px"
  mono:
    fontFamily: "Geist Mono, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "18px"
rounded:
  xs: "2px"
  sm: "6px"
  md: "8px"
  lg: "12px"
  pane: "18px"
  pill: "10px"
spacing:
  hair: "2px"
  tight: "6px"
  base: "8px"
  snug: "10px"
  card: "14px"
  section: "20px"
  gutter: "24px"
components:
  button-primary:
    backgroundColor: "{colors.primary-dark}"
    textColor: "{colors.ink-dark}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "24px"
    padding: "0 12px"
  button-contrast:
    backgroundColor: "{colors.contrast-dark}"
    textColor: "{colors.page-dark}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "24px"
    padding: "0 12px"
  button-neutral:
    backgroundColor: "{colors.card-dark}"
    textColor: "{colors.ink-dark}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "24px"
    padding: "0 12px"
  button-ghost:
    textColor: "{colors.ink-dark}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "24px"
    padding: "0 12px"
  state-pill-ready:
    backgroundColor: "#5dc87921"
    textColor: "{colors.ready-dark}"
    typography: "{typography.caption-strong}"
    rounded: "{rounded.pill}"
    height: "20px"
    padding: "0 8px"
  card:
    backgroundColor: "{colors.card-dark}"
    rounded: "14px"
    padding: "14px 18px"
  user-message:
    backgroundColor: "{colors.raised-dark}"
    textColor: "{colors.ink-dark}"
    typography: "{typography.body}"
    rounded: "14px"
    padding: "12px 18px"
  text-field:
    textColor: "{colors.ink-dark}"
    typography: "{typography.ui}"
    rounded: "{rounded.md}"
    height: "28px"
    padding: "0 8px"
  tabs:
    textColor: "{colors.ink-muted-dark}"
    typography: "{typography.ui}"
    rounded: "{rounded.md}"
    height: "28px"
    padding: "0 12px"
  banner-waiting:
    backgroundColor: "#dfa11a1a"
    textColor: "{colors.ink-dark}"
    typography: "{typography.small-wrap}"
    rounded: "{rounded.md}"
    padding: "9px 14px"
---

# Design System: Loom

## Overview

**Guiding idea: "The Quiet Loom"**

Work is woven out of sight. Loom's surface stays still and calm while threads run in their own worktrees. Only the weave moves: at most one live Strand dot-scope bar sits on the active centre composer. An inline Bayer field handles indeterminate waits with no surface of their own. It shows without words that something is happening, and it always sits beside the words that say what. The rest of the window is a plain, readable record. The coordinator's prose sits on the page, threads are quiet cards, and one indigo signal marks work in motion.

The panes use **Warm Linen & Cobalt-Indigo**. Dark uses a warm charcoal page (`#1a191d`), warm linen ink (`#eceae6`), lifted cards (`#222126`), and tinted user bubbles (`#292732`). Light uses a warm linen page (`#f7f5f0`), white cards (`#ffffff`), tinted bubbles (`#ebe8f2`), and charcoal ink (`#232220`). Structural hairlines use translucent ink seams (`7%/12%` dark, `8%/13%` light). Cobalt-Indigo (`#849eff`/`#3b50df` dark, `#2c45dc` light) appears only on accent marks: links, focus, selection, focus edge, icon tiles, badges, and Submit/Contrast fills. Depth comes from OKLab tonal steps and soft lifts, not heavy 1 pt cages. Type pairs Geist Serif (20 pt places, 28 pt hero) with Allo Variable (14.5/23.5 pt Comfortable, 14/21 pt Compact, 13 pt UI) and Geist Mono for code and figures. Density defaults to **Comfortable** (720 pt column, 32 pt gutters, 28 pt controls), with **Compact** (760 pt, 24 pt gutters, 24 pt controls) in Loom Settings › General.

The surface stays calm, soft, and tactile. Resting cards sit on a tonal lift, and active focus rows take `theme::selected_fill`. The Strand dot-scope lives in the composer field (plus a quantized 6 pt progress edge on working thread strips). Status cards anchor with concentric 28 pt semantic icon tiles. Loom never looks like a terminal imitation or a metrics dashboard.

**Key Characteristics:**
- Still surfaces. One moving Strand dot-scope bar on the active centre composer is the live activity signal, and words always go with it.
- Warm Linen neutral planes with translucent seams and the Cobalt-Indigo ladder (`indigo-deep` `#181a4a`, `indigo-contrast-light` `#1e2d8a`, `indigo-core` `#2c45dc`, `indigo-bright` `#3b50df`, `indigo-soft` `#849eff`, `indigo-pale` `#bed0ff`) as the only accent.
- Five state inks, and only five: indigo, amber, red, green and neutral.
- Mix 2 colour signals: Strand dot-scope in the composer (and static 6 pt progress edge on working strips), 28 pt semantic icon tiles, and `theme::selected_fill` on active rows. Zero Bayer mist, thin edge bars, or solid top rules.
- Geist Serif marks named places (20 pt) and Fresh Home (28 pt). Allo Variable handles reading and UI, Geist Mono handles code, with 8/12/18 pt corners and one filled button per region.
- Dark is the reference theme. Both themes keep `>= 14:1` base ink, `>= 6:1` muted, `>= 4.5:1` faint, `>= 12:1` on bubbles, and `>= 6:1` Cobalt-Indigo.

## Colors

The planes are Warm Linen neutral planes (`linen_dark` / `linen_light` in `theme.rs`). The accent is the six-stop Cobalt-Indigo ladder in `theme::indigo`. `theme.rs` seeds `Kit::from_palette` with the page, ink and indigo accent, then applies `dark_pass`, `light_pass` and `primary_pass`.

### Primary
- **Loom Indigo (Cobalt-Indigo)** (`loom-indigo-dark` `#849eff` soft, `loom-indigo-light` `#2c45dc` core). Loom Indigo marks these things:
  - Links, inline code links, and citation chip numbers. In agent prose: bold text, lead-label icons, action icons, and the → mark.
  - Primary send actions (Send, Steer, Queue, Start all) as filled `Submit` (`#3b50df` dark, `#2c45dc` light) with white ink.
  - Contrast commit buttons and the floating Cite chip: pale indigo (`#bed0ff`) with `#181a4a` ink in dark, `#1e2d8a` (`indigo::CONTRAST_LIGHT`) with white ink in light.
  - Active focus frames: `theme::selected_fill` (16% dark, 9% light) on open project, Coordinator, `Needs you`, In progress, and Done rows. Never draw `scope::focus_edge`, thin bars, corner rings, or Bayer mist on queue cards or sidebar rows. In progress cards reserve their bottom edge for the 3 pt `TodoWrite` progress bar.
  - The thread composer's target: the "Thread" pill and the composer's 1 pt border at 55%.
  - Work in motion:
    - the Working and Merging states, and the coordinator's line dot
    - a running tool call and a running step
    - "in progress" on the fresh home
  - The unread dot on a sidebar row, on the path's project segment and on the queue's Coordinator row.
  - The Recommended badge on a decision option.
  - The ink that the dither field leans toward while work runs.

### Secondary
- **Pi Blue** (`pi-blue-dark`, `pi-blue-light`): unused since Loom runs only pi. It stays in the theme. Do not give it a new use.

### Neutral
- **Page** (`page-dark` `#1a191d`, `page-light` `#f7f5f0`): the centre page. Light Overlay dialogs take Page or lifted Card.
- **Frame** (`frame-dark` `#131216`, `sidebar-light` `#ece9e2`): the window frame and the sidebar, one step below the page in both themes.
- **Rail** (`rail-dark` `#161519`, `rail-light` `#f1efea`, `theme::rail`): docked queue and composer Strand tracks (`scope::Inks::well`). Sits halfway in OKLab L between Frame and Page.
- **Card** (`card-dark` `#222126`, `card-light` `#ffffff`): thread cards, queue rows, decision options, settings rows, the report card, and neutral buttons. Cards lift above the page in both themes through tone and soft Raised shadow, without a heavy 1 pt cage.
- **Raised / Bubble** (`raised-dark` `#292732`, `raised-light` `#ebe8f2`): indigo-tinted user message bubbles, popovers in dark, and the recessed log well in light (`theme::log_well`).
- **Lifted** (`lifted-dark` `#312f3b`, `lifted-light` `#e3dfd6`): hover state of raised surfaces.
- **Ink** (`ink-dark` `#eceae6`, `ink-light` `#232220`): primary text and icons.
- **Muted Ink** (`ink-muted-dark` `#a8a5a0`, `ink-muted-light` `#5c5953`): secondary text, helper lines, and icon buttons at rest.
- **Faint Ink** (`ink-faint-dark` `#8c8984`, `ink-faint-light` `#726f68`): ids, ages, "Saved to memory" and placeholders.
- **Soft Hairline** (`card-edge-dark` `7%` ink, `card-edge-light` `8%` ink): translucent structural dividers.
- **Control Hairline** (`hairline-dark` `12%` ink, `hairline-light` `13%` ink): translucent borders on inputs, Outline buttons, and tooltip rings.
- **Focus Indigo** (`focus-dark` `#bed0ff` pale, `focus-light` `#2c45dc` core): the kit's keyboard focus ring.

### State inks
- **Waiting Amber** (`waiting-dark` `#f0bd52`, `waiting-light` `#8d5200`): Waiting on you, manual limit parks, and stalled threads. Tints the waiting banner, 28 pt permission/question tiles, and waiting composer scope bars.
- **Failed Red** (`failed-dark` `#ff8e92`, `failed-light` `#a62b33`): the Failed state and merge conflicts.
- **Ready Green** (`ready-dark` `#6ad496`, `ready-light` `#126a3d`): Ready for review and verified safeguards.
- **Neutral** (`ink-muted-*`): Queued, Stopped, Done, and a park that resumes by itself. A thread that waits for its automatic retry after a transient error shows as Queued, so it is neutral too.
- **Where state ink shows (Mix 2 — Split by scale):**
  - **Composer & working thread strip:** live Strand dot-scope in the composer field, plus a static 6 pt quantized bottom edge (`scope::focus_edge_progress`) on working thread strips.
  - **Active focus rows:** calm `theme::selected_fill` tint with no bottom Strand edge.
  - **Cards:** neutral lifted cards anchored top-left by a 28 × 28 pt semantic icon tile (`theme::state_tile`, 8 pt radius, 16 pt icon) plus state words and dot/pill. Never use thin edge bars, 2 pt stripes, bottom mist, or colored borders.
- **Tool calls** use `theme::tool_ink`. Passed checks and dots are Ready Green, failed are Failed Red, running are Loom Indigo, and interrupted are Waiting Amber. Folded passed runs keep a Faint dot.
  - **Sentence voice:** each call reads as verb (Muted), object chip (18 pt Tech), and result tag. Line counts are Tech (`+12` Ready Green, `−3` Failed Red). Test counts and failures render as tinted pills (`theme::pill`). Folded runs cut at the end with test tags on the right (`activity::sentence`, `tool_runs::summarize`).

### Project marks
- **Mark Indigo, Teal, Green, Amber, Rose, Slate** (`mark-*`): the fills of the letter-mark project icons. **Mark Night** is the ground of the four dither-tile icons (Weave, Twill, Dusk, Halo). **Mark Ink** is the letter and the dots. These colours are identity, never state.

### Value inks
- **Value String, Number, Path** (`value-string-*`, `value-number-*`, `value-path-*`): the values in a log card's rows, by type. Strings and ids are green, numbers, durations and sizes are orange, and routes and paths are violet. Keys, separators and timestamps stay Faint (`theme::log_faint`), and the message stays Ink.
- **Value Info** (`value-info-*`): the `info` level word. `warn` and `error` take Waiting Amber and Failed Red (`theme::severity_ink`) on their level dot and word.
- These colours type data. They are never state. Take them from `theme::value_inks`. They appear inside a log card's recessed well (`theme::log_well`), where each keeps 4.5:1 in both themes (`log_inks_read_on_the_recessed_well`), and as the Emphasis inks below.

### Emphasis inks
Agent prose is drawn so a reply can be scanned (after pi-emphasis), from the tables in `loom_core::pills` and the looks in `emphasis.rs`. The coordinator prompt and the worker brief's "Reply style" section teach agents to write them. User messages are never styled.
- **Pills** (`[[Word]]`, optionally with a detail: `[[Passed 212/212]]`, `[[Failed: 3 tests]]`): a tinted chip with a drawn icon before its label (`emphasis::pill_icon`). Seven groups (`emphasis::tone_inks`): Error, Warning and Success take their state inks on the state tint; Danger is solid Failed Red; Kind of work (Brainstorm, Investigate, Preview, Implement, Qualify) takes Value Path on its tint; Ownership (Owned, Shared, Foreign) is solid Value Info; Context (Inferred, New, Changed, Optional) takes Value Info on its tint (Kind and Context tint at 14%). An older reply's pills, of every group, are neutral (Muted Ink on Layer 02): they keep their word, not their colour, so only the newest reply is loud. An unknown word stays plain text.
- **Lead labels and actions:** a bold label that leads a paragraph, list item or heading (`**Finding:**`, `## Options`) and a bold action lead-in anywhere (`**Check:**`) take a drawn icon in the link colour (`emphasis::label_icon`).
- **Bold and headings:** bold is in the link colour, so anchor terms read as such; headings are in Value Number.
- **Marks:** ✓ in Ready Green, ✗ in Failed Red, → in the link colour, and tree lines (├── └──) in Faint Ink, outside code.
- **Inline code** takes the Value Ink of what it holds (`emphasis::code_ink`): a path or file name in Value Path, a number or measure in Value Number, a quoted string in Value String; anything else keeps the kit's code colour.
- **Fenced code and diff blocks** carry Regular (24 pt) Neutral icon buttons pinned 6 pt inside the card's top-right corner (`prose::code_actions` / `prose::copyable`). They show while the pointer is on the block or a button has focus (zero CLS). Non-shell code and diff blocks show `[Copy]`; runnable shell fences (`sh`, `bash`, `zsh`, `shell`, `console`, `terminal`, or untagged command blocks) show `[▶ Run]` (or `[▷| Stage]` with a Waiting Amber indicator dot for risky or multi-line commands) 4 pt before `[Copy]`. Routine one-line commands type and press Return; risky/multi-line commands and `⌥`-click type without Return so the user confirms with Return (`Staged · review, then press Return` in the terminal header). Busy shells copy the command instead of typing into the running process. Inline runnable commands (`loom-run:`) render as actionable code links (path links win when a file exists) that open a 3-item menu (`Run in terminal` / `Stage in terminal`, `Paste into terminal`, `Copy`). Copying a runnable command toasts `"Copied · ⌘J opens the terminal"`. A block still streaming and a generated view have no buttons.
- **The thread strip's branch chip:** the branch in Value Path (`theme::inked_badge`).
- Pills and lead-label/action icons render natively through Rune's `Markdown::on_inline_text` + `on_inline_text_key` as atomic `InlineBox`es with vector `rune::icon` (`.a11y_hidden()`, `.a11y_exclude_replaced(true)`, `.copy_replaced(true)`), keeping Markdown's render cache intact, wrapping each icon atomically with its label, and giving VoiceOver clean labels while copying gives back `[[Word]]` and the bold label.
- These inks say what a phrase is about, never a thread's state, so they are a scoped exception to The Five Inks Rule: they appear only in agent prose and the thread strip's branch chip.

### Named Rules
**The One Thread of Colour Rule.** Loom Indigo marks work in motion, active focus frames, the unread dot, and the one enabled primary send action. The list under Primary is complete. Nothing else takes indigo. Send is Outline while the composer is empty, so a screen at rest shows almost no indigo.

**The Five Inks Rule.** A thread state gets its colour from `theme::state_color` and nowhere else. There are five state inks. A new state reuses one of them. It never adds a sixth. The Emphasis inks are not states (see Emphasis inks).

**The Tint, Don't Fill Rule.** A state ink fills only at low alpha: a pill or icon tile at 13–16%, a banner at 10%. Text and icons on a tint stay in the state ink or in Ink.

## Typography

**Serif Font:** Geist Serif (bundled `GeistSerif-Variable.ttf`, `ELSH 0` Regular at weight 400)
**Body Font:** Allo Variable (bundled `AlloVariable.ttf`, `opsz 9–32`, `wght 100–900`, `ROND 0–100`). Uses Friendly `ROND 50` on 13–14.5 pt prose/UI and Sharp `ROND 0` on 11–12 pt captions/badges, with `ss02`, `clig 0`, and `tnum`.
**Mono Font:** Geist Mono (bundled variable upright and italic `wght 100–900`, fixed-pitch 600-unit cell, default slashed zero, coding ligatures off)

**Character:** Editorial calm meets Mac precision. Geist Serif Regular (`ELSH 0`) anchors named places (20 pt) and the fresh-home hero (28 pt). Allo Variable carries prose and sentence-case UI labels (`ROND 50` for prose/controls, `ROND 0` for 11–12 pt badges and captions). Geist Mono carries code, paths, commands, hashes, ids, and counts on a 600-unit grid so live figures never shift.

### Hierarchy
- **Hero** (Geist Serif Regular, 28 pt, 34 pt line, `theme::hero_heading`): the Fresh Home onboarding heading only.
- **Place** (Geist Serif Regular, 20 pt, 24 pt line, `theme::serif_style`): named places — the toolbar title and its path (project, then thread), Review title, Overview/Settings headers.
- **Title** (Allo Variable Medium, 14 pt, 21 pt line, `ROND 50`): settings section headings, empty-state titles, report headings and modal dialog titles.
- **Body** (Allo Variable, 14.5/23.5 pt Comfortable, 14/21 pt Compact, `ROND 50`, `ss02`, `clig 0`): coordinator prose, user messages, and transcripts. Column caps at 720 pt (760 pt Compact).
- **UI** (Allo Variable, 13 pt, 20 pt line, `ROND 50`, `tnum`, `ss02`, `clig 0`): rows, inputs, tabs and menu items.
- **Label** (Allo Variable Medium, 13 pt, 20 pt line, `ROND 50`, `tnum`, `ss02`, `clig 0`): buttons, card titles and group headers.
- **Caption** (Allo Variable, 12 pt, 18 pt line, `ROND 0`, `tnum`, `ss02`, `clig 0`): tooltips and sentence-case section labels. **Caption Strong** is the same size in Allo Variable Medium, for state pills.
- **Tech** (Geist Mono, 12 pt, 18 pt line, Faint Ink, `theme::tech`): ids, counts, ages, commit counts and branches.
- **Small** (Allo Variable, 11 pt, 12 pt line, `ROND 0`, `tnum`, `ss02`, `clig 0`): single-line helper text under a setting.
- **Small Wrap** (Allo Variable, 11 pt, 16 pt line, the kit's `caption()`, `ROND 0`, `tnum`, `ss02`, `clig 0`): 11 pt text that can wrap.
- **Mono** (Geist Mono, 12 pt, 18 pt line): code, paths, commands and hashes.

### Named Rules
**The Named-Place Serif Rule (amends the former 14 pt No Display Rule).** Geist Serif is reserved strictly for named places at 20 pt and the single Fresh Home hero at 28 pt. Every body, row, control and section label stays at 11 to 14 pt in Allo Variable or Geist Mono. Never use uppercase mono labels for UI section headers.

**The Caption Line Rule.** 11 pt text that can wrap sits on the 16 pt caption line, never on the 12 pt single line. Multi-line content that the user must read before acting is 12 pt on 18. Examples are proposed instructions and a quoted message.

**The Truthful Cut Rule.** `trunc.rs` cuts overflow text in three modes. Middle keeps the head and tail of branches and paths. End adds an ellipsis and shows the full text on hover. Wrap gives titles two lines on queue cards and sheet rows. When a button with a consequence tooltip uses `trunc::end`, pass `"{label}. {consequence}"` so the cut never hides the consequence. Long prompt previews (`trunc::cut_plain`) omit hover tooltips so they never block the conversation. <!-- 2026-12-02 -->

**The Title, Not the Id Rule.** Loom names every thread by its title in rows, cards, chips, mentions, composers, paths, and strips. `t-0025` stays the internal handle (`loom-thread:` links, storage, routing) and never renders as the thread's name. The id appears only at the end of `trunc::thread_title` tooltips, in id-matched `@` rows, in Copy thread id, and in Quick jump. People recognise a title faster than an id. <!-- 2026-12-07: t-0061 -->

## Layout

Layout A, "Needs you". The main screen has three parts: the sidebar, the centre and the queue rail. The window opens at 1280 × 800 pt, with a minimum of 900 × 560 pt, full-size content and traffic lights at (16, 25).

- **Sidebar:** 248 pt (resizable from 180 to 420). "New project" sits at the top, and the "Loom Settings" row sits at the bottom. See Sidebar rows under Navigation.
- **Centre:** shows the coordinator conversation, an open thread, or Review. Coordinator and Thread share one page (`theme::Rhythm`). Comfortable (default) uses a 720 pt (`theme::COLUMN`) column with 32 pt (`theme::GUTTER`) gutters, `theme::banner_slot_for`, and `theme::dock_for` (28 pt controls, `pb 20`). Compact uses a 760 pt column, 24 pt gutters, 14/21 body, 24 pt controls, and `pb 16`. Review stays in the centre pane under a 40 pt strip, with blocks capped at 1,040 pt (`theme::WIDE`). Every entry stays inside the column except table cards (The One Column Rule). User messages align right, inset 56 pt, `py 12 px 18`, up to 78% width (`theme::BUBBLE`, 82% in Compact). The centre keeps at least 460 pt when docked and never goes below 316 pt.
- **Queue rail:** "Needs you", one ranked list of what needs the user, 440 pt (resizable from 384 to 720). It hides while a project has no threads. It opens by itself with the project's first thread, unless the user closed it by hand. See The queue under Components.
- **Terminal pane:** ⌘J opens your shell under the centre page while sidebar and queue keep full height. It spans the centre width on `theme::terminal_plane` with 18 pt corners (`theme::PANE_RADIUS`), an 8 pt gap (`theme::TERM_GAP`), and no border.
  - **Height:** 280 pt default (`theme::TERM_HEIGHT`), 120 pt minimum (`theme::TERM_MIN`), and at most centre minus 220 pt (`theme::TERM_PAGE_KEEP`). Dragging under 80 pt (`theme::TERM_CLOSE_BELOW`) closes it, and double-click toggles default and max. Height and open state save in `UiPrefs`.
  - **Header (32 pt):** shows scope ("Coordinator" or thread title), middle-cut folder (clickable repo switcher on multi-repo Coordinator), branch in Tech, and active status. Trailing controls: Stop (Ctrl+C), Clear, ⋯ menu, and × (hides while shell keeps running). End session confirms only while busy.
  - **Grid:** Geist Mono 12 pt on 16 pt cells (`theme::term_style`), 10 pt side and 6 pt top padding. The 16 ANSI colours map to `theme::terminal_palette` (≥ 4.5:1), and selection uses `theme::selected_fill`. Focus Indigo shows a static block cursor when focused and a 1 pt outline when unfocused.
  - **Sessions:** one shell per view (Coordinator per repo, each thread in its folder). Switching views swaps sessions and never runs `cd`.
  - **Split panes:** ⌘D splits right and ⇧⌘D splits down inside `terminal-card` (up to 8 panes, 140 × 64 pt minimum). Dividers are 1 pt Soft Hairline with a 6 pt drag target (double-click resets 50/50). Unfocused panes dim to 0.72 opacity. ⌥⌘-arrows move focus, and ⌘W closes the active split.
  - **Option is Meta:** configurable (`Both`, `Left only`, `Off`). ⌥F sends ESC F, ⌥Return sends ESC Return, and ⌥-arrows jump words. ⌥⌘ chords stay Loom's.
  - **Mouse and colours:** TUI mouse modes (`vim`, `htop`, `lazygit`, `tmux`) receive left press, drag, and wheel events. Holding ⇧ keeps selection local, and right-click keeps Loom's menu. OSC 4/10/11/12 queries answer from `theme::terminal_palette`.
  - **Keys:** Escape and Ctrl chords go to the shell. ⌘K, ⌘J, ⌘C, ⌘V, ⌘D, ⇧⌘D, ⌘W, and ⌥⌘-arrows stay Loom's.
  - **Motion:** pointer open fades and rises 6 pt over CARD (180 ms, ease-out). ⌘J is instant. Reduce Motion disables rise, and output/cursor never animate.
  - **Screen reader:** each grid, divider, and header control has a unique accessible name. Status text uses a polite live region.
- **Narrow windows:** when the centre would be narrower than 460 pt, the queue leaves the layout. The "Needs you N" badge in the toolbar opens it as a floating panel (see Floating panel under The queue).
- **Toolbar:** the project's name in Geist Serif 20 pt at the leading edge, after the sidebar toggle. While a thread is open, the title continues as the path `› <thread title>`, and in Review as `› <thread title> › Review` (see Path under Navigation). The trailing end holds the terminal toggle (⌘J), settings gear, then the queue toggle. When the user hides the queue in a wide window and something needs them, the "Needs you N" badge shows. A dot on the toggle marks new attention while the queue is out of view.
- **Overview sheet:** a modal dialog over the main screen, 640 pt wide. Both tabs have the same height, about 560 pt, capped by the window. The head has the project's icon and name. The tabs are Plan and "Files N".
  - Plan shows the coordinator's plan as a document (see The plan).
  - Files shows the library and what each thread made (see The Files tab).

  Safeguards live on each thread's Review page and thread strip, not in the sheet. The queue footer opens the sheet on Plan or Files. Escape, the close button or a press outside closes the sheet. Opening a thread from the sheet also closes it.
- **Full-window pages:** Project Settings (4 tabs) and Loom Settings (3 tabs) replace the panes and keep window chrome. Review stays inside the 3-pane `SplitView` centre so sidebar, rail, and ⌘J terminal stay live. The waiting banner shows only on Settings pages.
- **Turns:** a 1 pt Card Edge hairline (`theme::turn_rule_for`) sits above every user message after the first. In Comfortable density, `TurnRule` (`pt 6, pb 1`, 8 pt tall) yields 28 pt turn separation with zero margins. Virtualized rows never take margins so selection boxes and Cite chips align.
- **Rhythm:** Comfortable uses 10 pt (`theme::ENTRY_GAP`) entry gaps, 18 pt input-to-output gaps, `py 14 px 18` cards (14 pt corners), `h 28 px 10` tool runs, and 24 pt (`theme::LIST_PAD`) list padding. Compact uses 14 pt gaps, `py 10 px 14` cards, `h 24 px 6` tool runs, and 20 pt list padding.
- **Scroll edge fades:** every main scrolling viewport uses `theme::SCROLL_FADE` (20 pt) where content continues, never a hard mid-glyph edge. Why: hard scroll edges cut descenders mid-glyph and break the Truthful Cut Rule. <!-- 2026-12-02: "write all" (step 12, @neon-proj m2) -->

**The One Column Rule.** Reading content and log cards stay at most 760 pt wide. Table cards may widen to `min(theme::WIDE, centre − 48)` (up to 1,040 pt). Extra window width becomes margin, keeping prose readable and log cards aligned. Code fences wrap inside the column, and only the terminal pane spans the full centre.

**The One Page Rule.** Coordinator and Thread share one page: same column, gutters, rhythm, cards, composer, banner slot, and status slot. Switching changes words and signals, never geometry. `the_coordinator_and_a_thread_share_one_page` tests this at 1280 × 800 and 2560 × 1440. <!-- 2026-12-05: t-0053, t-0056 -->

**The Centre First Rule.** The centre is where you work. When the window narrows, the queue yields first and floats so the centre keeps 460 pt.

**The Shared Vertical Rail Rule.** Sibling rows inside a container share one horizontal rail from `theme.rs`: `theme::CARD_PAD` (14 pt), `theme::SHEET_PAD` (16 pt), or `theme::RAIL_PAD` (12 pt). When a row starts with a transparent control (`theme::TRIGGER_PAD_X` = 5 pt), subtract that constant so visible ink aligns on `theme::CARD_PAD`. Eyebrow rows sit flush at 0 pt on the outer rail. <!-- 2026-12-14: t-0261 -->

## Elevation & Depth

Depth is tonal first, paired with soft lift. In dark (`theme::dark_pass`), the frame (`#131216`) sits below the Warm Linen page (`#1a191d`), and the queue rail (`#161519`) sits between them. Cards (`#222126`), raised bubbles (`#292732`), and hover layers (`#312f3b`) step up above the page. In light (`theme::light_pass`), the frame (`#ece9e2`) and rail (`#f1efea`) step below the page (`#f7f5f0`), white cards rise above it, and user bubbles (`#ebe8f2`) step softly below. Two tests hold this: `the_light_theme_keeps_at_least_the_dark_themes_hierarchy` and `the_three_panes_step_apart_in_both_themes`. Each nesting level uses a tone step or an edge, never both.

Shadows come from the kit's elevation tokens. `theme::kit` tunes Raised, Floating and Overlay shadows, all in neutral black.

### Shadow Vocabulary
- **Raised:** every resting card, through `theme::lifted_card`. Light uses `0 1px 2px` black at 6% plus a 0.5 pt ring at 7%. Dark uses `0 1px 2px` black at 32% plus a 0.5 pt top inset white sheen at 5%.
- **Floating:** menus, popovers, toasts and the floating queue panel. Two shadows (`0 3px 8px` and `0 10px 28px`) plus a 0.5 pt `border_strong` ring.
- **Overlay:** dialogs, including the Overview sheet. Two shadows (`0 5px 14px` and `0 18px 44px`) plus the same ring.
- **Md** (the kit's `elevation.md`): the slash-skill picker and `@` mention list.
- **Light overlays and floating panels:** in light theme, Overlay dialogs use the Page (`bg_base`, `#f7f5f0`), a 1 pt `border_strong` edge, and `k.elevation.overlay` over `scrim-light`. In dark they take Raised (`layer_02`) with the same edge. Light floating panels (`needs-float`) and toasts use `border_strong` and `k.elevation.floating`.
- **Dialogs and toasts are Loom's own** (`view/dialog.rs`). Loom builds them as the kit builds its own, with the same keys and modal stack. Do not use `rune_kit::Dialog` or `rune_kit::Toast` directly.
  - The close button comes from `theme::icon_button`, so it has a tooltip: "Close" on a dialog, "Dismiss" on a toast.
  - A dialog title stays at Title (14 pt).
  - The dialog insets its body itself: 16 pt at the sides and bottom, and 4 pt under the header. A body adds no padding of its own, and the title leads straight into the first field.
  - A row inside a dialog (a chosen repository or file) is one tonal step above the panel. It is Lifted (`layer_03`) in dark and Card (`layer_01`) in light, the full width of the fields.
  - Some cautions inside a dialog are not states, such as "Different folder" and "Its folder no longer exists". They are Muted Ink with the warning icon, never Waiting Amber.
- **Scrims (`scrim-dark`, `scrim-light`):** modal scrims use 45% black in dark theme (`#00000073`) and 28% black in light theme (`#00000047`). Why: 30% black lets background text bleed through dark modal edges.

**Soft card lift (built).** Resting cards take the Raised shadow on top of their tonal fill, through `theme::lifted_card`. This covers every card in the conversation, the queue, the Overview sheet and the thread. In Settings it covers setting rows, repositories, and the usage summary. In the thread it covers the report, checkpoint, handoff, permission and question cards. The memory index stays flat on purpose: it is a text well, not a card. Floating, Overlay and Md stay as they are.

### Named Rules
**The Tonal Step Rule.** A lightness step separates a surface first, and a soft lift second. Keep full 1 pt borders on input controls and Outline buttons only.

**The Lift Means Rest Rule.** Raised is the most that a card at rest gets. Floating and Overlay belong to layers that sit above the window's content.

## Shapes

Gently rounded, never pill-soft except for pills. Corners are 2 pt (keycaps), 6 pt (chips and badges), 8 pt (`k.radius.md`, buttons/inputs/tabs/tiles), 12 pt (`k.radius.lg`, cards and bubbles), and 18 pt (`theme::PANE_RADIUS`, panes and sheets). Full capsules mark only state pills (20 pt), target pills, segmented controls, and "Needs you N". Status dots are 7 pt circles (8 pt on the activity rail and thread links, 6 pt on log severities and open plan steps). Icons are 16 pt line drawings on a 16 pt grid, with 1.2 to 1.5 pt strokes and round caps and joins.

**Filled marks.** An icon takes its tint as one shape. So a mark on a filled shape is cut out of it as one even-odd path, never painted white on top. This applies to the done and failed discs (`theme::STEP_DONE`, `theme::STEP_FAILED`) and the checked box (`theme::BOX_CHECKED`). Filled shapes match the outer edge of their outline siblings.

### Named Rules
**The Concentric Corner Rule.** A surface inside another surface follows the outer curve. Its radius is the outer radius minus the padding between them, never under its own floor and never over the outer radius (`theme::concentric_radius`). Example: an 8 pt control or icon tile inside a 12 pt card shares its corner centre cleanly. It does not apply to circles and capsules, which keep their shape.

## Components

**Soft and tactile.** That is the target feel. Today's controls are compact and quiet: 24 pt regular buttons, ghost by default, and a 0.97 press scale. The direction gives pressables more room and clearer answers to the pointer, without new motion.

**Direction (partly built):**
- Hit areas grow. Buttons are Regular (24 pt) across the app, including every dialog, each close button and the toast's Dismiss. These controls still use Small (20 pt):
  - The Review page's comment controls (Resolve, Reopen, Add as safeguard), and the comment draft's Cancel and Add comment.
  - The "Latest" pill.
  - Settings' Revoke.
  - The Cite popover's buttons.
  - "Continue as new thread" on an imported session.

  Row controls keep at least a 24 pt hit target. The row icon buttons (safeguard overflow menu, comment delete, remove on a citation or a queued message) are Regular. Deleting a safeguard asks nothing: it goes at once, and the toast's Undo puts it back (undo over confirm). Dialogs stay for what cannot be undone, such as deleting a project.
- Every pressable row and card shows the kit hover fill and press fill.
- The press stays at the settled 0.97 scale and 120 ms. PRODUCT.md marks the motion tokens as settled. So tactility comes from size, fill and lift, not from a larger press.

### Buttons
- **Shape:** 8 pt rounded rectangles (`k.radius.md`, 4 pt at Small, 12 pt at Large). Never capsule pills. Heights follow macOS push buttons: 16, 20, 24, 28 and 36 pt.
- **Primary (send):** the kit `Submit` variant, an indigo fill (`indigo-bright` `#3b50df` dark, `indigo-core` `#2c45dc` light) with white ink. It is for the action that sends work out: a thread's Send, Steer and Queue, and Start all. While the composer is empty, Send is disabled: it dims and is Outline. The Coordinator composer's Send stays `Contrast`, so the two composers never look alike.
- **Contrast:** the commit action ("Merge into main", "Review", "Apply", "Allow once"), and the floating Cite chip over a selection (see The Cite chip). In light mode it takes deep cobalt-indigo (`#1e2d8a`, `indigo::CONTRAST_LIGHT`) with white ink. In dark mode it takes pale indigo (`#bed0ff`) with deep indigo ink (`#181a4a`, >= 10:1). A region has one at most (The One Filled Button Rule).
- **Neutral:** a Card fill with a hairline edge. Examples are "Ask thread to fix", "Copy merge command" and "Open".
- **Ghost:** text only, for secondary actions ("Refresh", "Open thread").
- **Icon-only:** ghost-muted. Make it only through `theme::icon_button`, so its label is both its accessible name and its tooltip.
- **Disabled:** gives its reason in a tooltip (for example "Merge" on Review while merge checks are open).

### State pills
- **Style:** a capsule, 20 pt tall, with 8 pt side padding. The text is Caption Strong in the state ink, on a 13% tint of it.
- **Words:** the nine state names only: Waiting on you, Failed, Ready for review, Parked on limit, Working, Queued, Merging, Stopped and Done. A stalled thread does not get a tenth state name. Its card has a cause line in Waiting Amber ("No progress · 25m" or "Wait ran over · 8m"), with the age in Tech.

### Cards
- **Corner Style:** 12 pt (`k.radius.lg`).
- **Background:** Card (`#222126` dark, `#ffffff` light), with soft Raised lift (`theme::lifted_card`) and no heavy 1 pt outer border.
- **Semantic Anchor (Mix 2):** status cards (Permission, Question, Queue Needs-you cards, Conflict/Recovery cards) anchor top-left with a concentric 28 × 28 pt semantic icon tile (`theme::state_tile`, 8 pt radius), never a thin edge bar. The Files tab keeps its 34 × 28 pt Finder document kind tile.
- **Internal Padding:** 14 pt at the sides, 10 to 12 pt at the top and bottom.

### Log card
A command's output in the thread (`view::log_card`), parsed by `loom_core::logstream` (JSON lines, logfmt, `·`-separated fields, or plain compiler and shell output).
- **Shape:** a lifted card aligned to the 760 pt column (`theme::COLUMN`). Long lines cut at the end with hover tooltips. A recessed well (`theme::log_well`, 6 pt inset, 6 pt corners) holds the filter bar and rows.
- **Header:** shows "Output", the middle-cut command in Mono Muted, the tool state ("Bash · running"), Pause while running (or "Resume · 6 new"), and a chevron to hide. "Command exited with code N" joins the state as "Bash · failed · exit 1".
- **Filter bar:** All, Info, Warn, and Error with Tech counts. It shows only at 6+ lines (`log_card::FILTER_FROM`) with multiple severity levels.
- **Rows:** 20 pt Geist Mono lines with a 6 pt warn/error dot, timestamp, level, message, and Value-ink `key=value` fields, cut at the end with hover. Lines without a level omit the level column when none are present. Fourteen rows show before the well scrolls with the edge fade. The rows select as one text.
- **Footer:** the stream's state in words, in Tech: "Streaming · 14 lines" beside the inline weave while the command runs, "Paused · 14 lines · 6 new", or the line count when it is done.
- **When it shows:** open while the command runs and after it fails, even under a folded run. Pressing the command's row opens or folds it, and that choice holds. Scrolling up pauses it, and scrolling back to the end resumes it.
- It is not a terminal. There is no prompt, no black box and no block characters. Output is shown as records on Loom's own surfaces.

### Activity rail
A thread's transcript reads as one story on a rail (`view::activity_rail`), after the AffectUI Agent Activity Log.
- **Rail:** a 1.5 pt Border Base line, 14 pt left of the column, with one 8 pt dot per non-user entry. User messages sit off the rail, starting a new line per turn. Each entry draws its own slice so row height never changes.
- **Dots:** Faint for settled work, Red for failed runs, Amber for stopped or waiting entries. Folded runs keep their ✓ or worded tag at the row end.
- **The head:** while working, only the newest entry moves: an indigo dot with a looping ring (1.4 s ease-out) and one 560 ms sweep. Finished rows never move.
- **Group labels:** 18 pt Faint Caption Medium labels over tool runs (`loom_core::activity::run_label`). Active `TodoWrite` steps name the run (`TranscriptItem::step`). Otherwise the run uses `loom_core::activity::phase` ("Exploring", "Editing", "Testing"). Long titles cut with "…" and show in full on hover.
- **New entries:** hub-arrived entries blur in (240 ms), draw their rail segment (360 ms), and pop their dot (160 ms at 288 ms) on `theme::motion::RAIL_EASE`. Remounted or loaded rows never animate. Reduce Motion shows them at once.
- The rail is hidden from accessibility. Group labels remain text.

### Checkpoints sheet
- **Where:** the thread's ⋯ menu has Checkpoints after Review changes, with the count on its second line ("3 checkpoints. Revert this thread's files or chat to an earlier turn."). It opens Loom's own dialog (`view/dialog.rs`) in the Overview sheet family: 640 pt wide, at most 560 pt tall and capped by the window, with the Overlay lift, the scrim and the Close button.
- **Head:** "Checkpoints" in Title (14 pt), and the thread's title under it in Muted Small on one line, cut at the end.
- **Body:** shows the intro line, files note, any stopped-revert banner, and checkpoints newest first. Each checkpoint has one Revert menu (files, chat, or both, with disabled reasons). The list scrolls inside the sheet with `theme::SCROLL_FADE`, its scroll bar at the sheet's edge. The Revert menus draw above the sheet and take presses there.
- **After a revert:** the sheet stays open, and the new "Before a revert" row at the top is the undo. The transcript behind it updates.
- **Closing:** Escape, Close, or a press on the scrim. An open Revert menu closes first. While the sheet is open, the thread's stream does not pace, the Cite chip and the composer pickers do not show, and page shortcuts wait.

### Text fields and the composer
- **Text fields:** 28 pt tall (32 pt large), with 8 pt side padding, 8 pt corners and 13 pt text. Focus shows the Focus Indigo ring.
- **Composer:** a multi-line field (1 to 8 lines) with 6 pt above the text, `theme::CARD_PAD` (14 pt) side padding across image tiles, paste chips, typed text, and trailing Send, and a quiet action row whose leading edge subtracts `theme::TRIGGER_PAD_X` (5 pt) so the Model trigger's text aligns optically on the exact 14 pt rail: the Thread target pill on a thread composer (the Coordinator target pill sits on the fixed 20 pt eyebrow row `composer-header` flush at 0 pt directly above the composer so the footer stays uncrowded and the model picker does not truncate), the clickable Model and Signal-Bar Effort triggers (which give way first), a 1 pt hairline divider, the Pre-land Advisor chip, the Coordinator's opt-in Auto-pilot chip (`composer-autopilot`, fixed 24 pt height slot for 0 px CLS), Stop while a turn runs, and Send. All Coordinator deck chips switch popovers in a single click and open Floating overlays above the composer without shifting layout. A thread's Stop hides while its stall banner offers Stop turn, so one Stop is on screen. A pi thread that switched models lists the models it ran on in the model line's tooltip. When empty, the coordinator's composer reads "Ask, or describe work to hand off…".
- **Opt-in Auto-pilot (Option A, 0 px CLS):** strictly opt-in deterministic Hub shepherding that stops hard before Sign & Land. Uses only the existing Five Inks: Loom Indigo while actively shepherding, Waiting Amber when the retry circuit breaker trips or a safeguard/error needs human input (`CircuitTripped` / `PausedForHuman`), Ready Green + the region's single Contrast `Sign & Merge PR #N` / `Sign & Merge locally` button at Stage 7 (`ReadyToSign`), and neutral faint when off.
  - **Coordinator deck (`view/model_deck.rs`):** `composer-autopilot` sits beside `composer-advisor` in a fixed 24 pt slot and opens a right-aligned Floating popover (`autopilot-popover`, 368 pt) with project enable switch, Advisor threshold segmented control (`Blockers`, `Major+`, `All notes`), max retry loops (`1..=5`), one-click `Pause all`, and the explicit hard-boundary footer.
  - **Thread strip (`view/thread.rs`):** eligible code threads show a compact 24 pt `thread-autopilot` chip when project Auto-pilot is enabled or the thread carries an override/stage, opening `thread-autopilot-popover` for per-thread pause/opt-out, retry, or resume (with `thread-menu-autopilot` in `⋯` for per-thread opt-in when project Auto-pilot is off). Direct messages to a thread pause Auto-pilot for that thread (human-wins preemption).
  - **Right rail (`view/queue.rs`):** `In progress` rows stay fixed at 2 lines with a calm stage suffix (`Auto-pilot 1/3 · Fixing Advisor notes`, `Auto-pilot · Advisor review`) and a hover/focus `Turn off` button (`hover_group` + `group_opacity`, with an immediate Undo toast). Tripped / `PausedForHuman` threads surface in `Needs you` as Mix 2 Waiting Amber cards (`needs-autopilot:<tid>`) with `Open thread`, `Retry 1 loop`, and `Turn off for thread`. `ReadyToSign` threads surface in `Ready to land` in Ready Green with the single Contrast `Sign & Merge` commit button.
  - **Settings:** Project Settings › Workflow (`settings-autopilot`, `settings-autopilot-threshold`, `settings-autopilot-max-loops`) and Loom Settings › Agents (`loom-settings-autopilot*`) expose the opt-in toggle and policy defaults.
- **Target pill:** each composer names its target with a 20 pt pill so the user never types into the wrong surface.
  - The coordinator's pill is neutral: the hub icon and "Coordinator" in Ink on Lifted (`layer_03`), anchored on a fixed 20 pt eyebrow row (`composer-header`) directly above the composer beside the inline `coordinator-status` line (0 px vertical CLS when a turn starts, and ~100 pt freed in `composer-actions` so the model picker does not truncate). Its Send is the Ink-filled `Contrast` button, not the indigo `Submit`.
  - The thread's pill is "Thread" with the thread icon, in Loom Indigo on a 13% tint. The path names the thread, so the row does not repeat its title, and the composer placeholder ("Send a message…" / "Send a message (pauses Auto-pilot)…") does not repeat "thread".
  - The thread composer has a 1 pt Loom Indigo edge at 55%. While the project is paused, it has the normal edge. Its enabled Send, Steer or Queue is the indigo `Submit` button with white ink, not Ink.

  Why: the two composers looked identical apart from faint text, and users sent thread work to the coordinator. <!-- 2026-12-02: t-0019 -->
- **Status slot:** what a view is doing now sits in one line above its composer, so it stays in view while you scroll up. Each keeps its own mark.
  - The coordinator line: while the coordinator thinks or replies, a status dot and one concise verb-first status beside the Coordinator pill ("Thinking…", "Replying…", "Checking …"). It does not say how many threads the coordinator waits on: the right rail shows which threads run and which are ready to land (see Outcome lines and Coordinator transcript rhythm), so the line never repeats it.
  - A thread's live line (`thread-working`): while it works, the weave and one sentence, led by the step it is on ("Checking supported devices · editing cart/…").

### The Cite chip
- **What:** selecting words in agent prose (a coordinator reply or a thread's reply) shows one floating chip, "Cite". It moves no focus and keeps the selection, so Cmd+C and the Copy menu still copy it. A press opens the Cite popover under the message.
- **Where:** centred just above the selection's first line, 8 pt from its line box (`prose::cite_spot`), so it reads as part of what it cites without touching adjacent descenders. When the first line has no room above it in the transcript's viewport, the chip sits under the last line. While no line of the selection is in sight, it hides, so it never floats over the header or the composer. It follows the selection as the transcript scrolls.
- **Look:** a Regular (24 pt) Contrast button with the drawn quote mark (`theme::QUOTE`) before "Cite", on the Floating lift: 11.8:1 on the page in dark and 15.7:1 in light. It is the one filled button of its floating layer. It enters on POPOVER timing from its edge nearest the selection.

### Navigation
- **Sidebar header:** "New project" (⌘N) and "Quick jump" (⌘K, the command palette). When a project is open, Quick jump shows a compact 2-segment `All | Messages` scope control (`Tab` toggles scope, footer `"↑↓ move · ↩ run · Tab scope · Esc close"`): `All` ranks commands, projects, and threads with a 14-day half-life in-tier frecency tiebreak (`0..=40`) and second-pass typo tolerance (`>= 5` chars, first letter kept); `Messages` searches the open project's local conversation and thread transcripts off the UI thread while holding modal height steady (`452 pt`, 0 px CLS, hiding `"0 results"` while searching), renders ~120-character snippets with `"{source} · {speaker} · {age}"` details (no redundant `"Message"` pill, never raw thread IDs), and jumps directly to the matching entry. When a single-word typo pass or multi-word drop-trailing-word fallback recovers results, a quiet `role("status")` note bar (`"palette-fallback-note"`) sits between the header and the scrolling listbox. From 8 projects (`sidebar::FILTER_FROM`), the filter field sits under them with the Sort button beside it; a shorter list shows the field only once ⌥⌘F (or Sort › Filter projects) asks for it, and an empty field that loses focus goes away again. The field reads "Filter projects", shows its clear button only with text, and matches every word against the name (any case or accent) or the start of a status word ("wait", "ready", "paused"). Return opens the top row, Down moves into the list, Escape empties the field, then leaves it. A filter nothing matches says so in Muted Ink with an Outline "Clear filter".
- **Sidebar groups:** the list opens with a group label in Caption Strong and Muted Ink, the group's count in Tech at its trailing edge, 30 pt tall with or without a button: "Pinned" over the pinned projects, when any are pinned, then "Projects" over the rest. Without the filter field, the Sort button (a Regular icon button, `theme::SORT`) ends the first label; there is one Sort button. Its menu sorts by Name (the default), Recent activity (the newest coordinator entry or thread change first), Needs you first (the status leads' urgency order below, then recent activity) or Date created (newest first), then offers Filter projects ⌥⌘F. Both groups follow the sort. Pins and the sort are saved (`UiPrefs`); the filter is not. A live sort (Recent activity, Needs you first) holds the drawn order while the pointer is over the sidebar and moves rows only once it leaves; a sort the user picks and a pin apply at once.
- **Pinning:** under the pointer a project row shows a Pin button (`theme::PIN`, filled `theme::PIN_FILLED` to unpin, named "Pin <project>") in place of its mark, pointer only like the kit's row controls. A secondary press, the Menu key or Shift+F10 opens the row's menu (Pin project or Unpin project, then Project Settings…), and the palette has Pin project or Unpin project for the open project. The same control undoes it.
- **Sidebar rows (Adaptive 2-Line Status-First):** a project row uses `min-h 54` (`sidebar::PROJECT_ROW_MIN_HEIGHT`), `py 10`, `row_gap 5` between rows, and a vertically centered 28 pt icon mark (`sidebar::PROJECT_MARK`) preserving the **One-Spine X = 28 pt** invariant (`8 pt` sidebar inset + `6 pt` row `pl` + `14 pt` half-icon). Two lines separated by a 3 pt gap eliminate dead vertical void on idle rows and prevent CLS when live status toggles:
  - **Line 1:** the project name in Label (Ink on the open project, Muted Ink on others). A paused project adds "Paused" in Faint.
  - **Line 2 (Status-First):** the live status whenever threads exist or a background project's Coordinator is busy (one line, cut at the end with full text on hover; Medium lead in one of the five state inks + Faint/Muted detail, ranked Waiting on you → Failed → No progress → Ready for review → N working → Coordinator → Parked on limit → N queued → Done). When a project has no live status, Line 2 falls back to its project goal (or "No threads yet" when empty). The static project goal always remains accessible in the row's tooltip.
  - **Mark:** a vertically centered 7 pt dot on the right (Waiting Amber, Failed Red, or Loom Indigo unread dot).

  The open project takes the selected tint (`theme::selected_fill`) and a filled project mark (no bottom `scope::focus_edge`).
- **Path:** while a thread is open, the toolbar's title is a path (`view::toolbar_path`): the project's name, a drawn 14 pt chevron in Faint Ink, then the thread's title, both in Geist Serif 20 pt. In Review, the same single-line path extends to `<project> › <thread title> › Review`, with both `<project>` and `<thread title>` clickable in Muted Ink (turning Ink on hover/focus) and `Review` in Ink at the trailing end. Only full-window Settings pages keep the plain title.
  - The project segment is the way back to the coordinator (from either Thread or Review). It is Muted Ink, and Ink under the pointer or keyboard focus, with no fill, so its words sit exactly where the coordinator's toolbar puts the name. It carries the unread dot. Its name caps at 180 pt (140 pt in Review) and never shrinks before the thread title: long thread titles truncate first.
  - In Thread view, the thread's title is Ink, one line, cut at the end with the whole title on hover. In Review, the thread's title is Muted Ink and returns to that thread on press (matching `Esc` and `⌘[`).
  - The queue's Coordinator row is the other way back to the coordinator.
- **Unread dot:** when the coordinator wrote since the user last saw its conversation, both ways back carry the unread dot. The dot is 7 pt in `bg_accent`, as on a sidebar row. On the path, it follows the project's name. The segment's accessible name then ends "new reply", and its tooltip says that the coordinator wrote. On the queue row, the dot and "New" show. Seeing the conversation clears the dot. A reply under the Overview sheet does not count as seen.
- **Thread strip:** 40 pt under the toolbar (`theme::STRIP`), its controls in the page's column. While a thread is actively working, a static 6 pt bottom Strand edge (`scope::focus_edge_progress`) in Loom Indigo quantized to determinate `TodoWrite` progress runs pane-wide along its floor, without a solid 2 pt top bar or Bayer mist. No hairline sits under it: the transcript's scroll fade separates the two.
  - Leading: the state pill, Steps, the Quiet badge, and the branch chip (`theme::inked_badge`: the branch icon and the branch in Value Path). The branch is whole when it fits; it gives way first, cut in the middle with the whole name on hover. A press on it copies the branch. A research thread says "research", and a thread without a worktree says "no worktree".
  - Trailing: the PR pill, Review (the strip's one filled button), and ⋯.
  - The app draws no id: the path title's tooltip ends with it, and the ⋯ menu has Copy thread id. The model and its effort are on the composer's action row.
  - The thread's notices go in the banner slot under the strip, as the coordinator's do (see Banners).
- **Review strip and Safeguards:** Review shares the same 40 pt strip height (`theme::STRIP`) with a quiet 1 pt bottom hairline (`k.c.border_weak`, kept mounted during diff loading for zero CLS), with uniform `px(16)` horizontal insets and `max_w(theme::WIDE)` (1,040 pt) caps on cards and banners above the diff.
  - Leading: the state pill (`Ready`, `Merged`, `Done · unmerged`), copyable `branch → base` chip in Value Path (`theme::inked_badge`), smart-collapse Safeguards chip, and tabular green/red diff counts (`theme::tech`).
  - Trailing: at most three visible controls plus a `⋯` overflow menu — clickable `PR #N ↗` chip (opens GitHub and refreshes PR state), contextual secondary button (`Push to PR` / `Open PR`, or `Merge` when `Ask to verify` is primary), primary Contrast commit (`Merge PR #N` / `Merge into <base>` / `Mark merged`, or `Ask to verify` while safeguards are unsettled), and `⋯` (`Add safeguard…`, `View on GitHub`, `Second opinion`, `Ask thread to fix` / `Ask thread to rebase`, `Copy merge command`, `Refresh diff`, and `Push to PR` / `Open PR` when `Ask to verify` occupies the strip).
  - Smart-collapse Safeguards: when all safeguards are verified or none exist, they collapse into the strip's Safeguards chip (`🛡 4/4 ▾` or `🛡 0 ▾`), opening a Floating popover (`HasPopup::Dialog`) to inspect or add. Whenever any safeguard is unsettled, an inline v2 `theme::lifted_card` (12 pt corners, zero 1 pt outer cage, 28 pt amber `state_tile`) auto-expands directly below the strip.
  - Diff comments: the summary comments bar hides at 0 comments and enters via `motion::appear` once a comment exists; saved comments and the inline comment draft render as borderless `theme::lifted_card` surfaces.
  - Error recovery and motion: PR push failures on an already-open PR report `"Push to PR #N failed: ..."` with an inline `Retry push` button (`"Pull request not opened: ..."` + `Retry` otherwise). Keyboard Review transitions (`⇧⌘D`, `⌘[`, `Esc`) and breadcrumb clicks use `tx.instant()`.
- **Steps:** a thread whose agent keeps a task list (TodoWrite, from Loom's bundled pi extension) has a Steps button in its strip. Its popover is the one place where the list shows in full.
  - The button shows "Steps" in Caption Strong and Muted Ink, the count in Tech ("2 of 5"), and a drawn down chevron. It has no bar, because the count says it.
  - The step in motion shows once, on the thread's live line ("Checking supported devices · editing cart/…"). The Steps button does not repeat it.
  - A press opens a Floating popover under it, 320 pt wide. A press outside it, or Escape, closes it, and the strip never grows. The popover lists every step by its subject ("Show it only on supported devices"), never by the running gerund. Each step has a drawn icon. Done is `theme::STEP_DONE` in Muted Ink, and its words are Muted too. Running is the indigo ring with a dot, only while its turn runs. To do is a ring in Faint.
  - The list stops at about six rows (18 pt each). It scrolls the rest inside itself with `theme::SCROLL_FADE`.
  - A step that an earlier turn left running does not show as running.
- **Thread links:** an `@t-0025` mention becomes a `loom-thread:` link that reads as the thread's title, never its id (a link whose words are only the id reads as the title too; words an agent wrote for a link stay). The title wraps with the sentence and is never cut. In prose, a known thread's link is Medium weight in its state ink, with an underline at 38% of that ink. A link to a thread in a neutral state is Ink with a `border_strong` underline. In a user message, the title is Ink Medium on a `border_strong` underline, with an 8 pt state dot before it. The tooltip is "Open · <Title> · <State> · <id>". An unknown id stays plain text. Plain text that names a thread (a queued message, a plan step, a reason, a notification) reads as its title too.
- **Thread chips:** in a composer, a thread picked from the `@` list is a chip (an atomic `Mark::Pill`): the thread icon and its title in its state ink on a 13% tint, or Ink on Lifted at rest, with 6 pt corners and Medium words. The caret steps over it and Delete takes it whole. It is sent, and copied, as `@t-0025`. A mention typed out in full stays as typed, in its thread's ink.
- **The `@` list:** each row is the thread's title (UI Small Medium in Ink, cut at the end) and its state pill. A search matches the title first and the id as the fallback (`t-0025`, `0025`, `25`); only a row found by its id shows the id, in Tech, before the pill.
- **Tabs:** a segmented control, 28 pt tall, with 12 pt side padding. The selected tab is a raised segment with Ink text. The others are Muted Ink. A segmented control sizes to its labels: never stretch one across a pane. The thread has no tabs: its checkpoints are a sheet (see Checkpoints sheet under Components).

### The queue (Needs you)
- **Coordinator anchor:** the queue's Coordinator row sits above "Needs you", outside the scrolling list, as a lifted card (or the calm `theme::selected_fill` tint while the conversation is in the centre).
- **Header:** fixed 40 pt (`RAIL_HEAD_HEIGHT`), inset 16 pt. While something needs the user (`needs_n > 0`), it renders "Needs you" in Caption Strong and Waiting Amber with the count in Tech at the trailing edge. When nothing needs the user and threads exist (`This project` or `All`), it transforms in place into a Muted Ink check icon (`theme::CHECK`) + "All clear" on the left and a truthful live Tech summary on the right (e.g. `1 ready · 2 working`, `3 done`, or `All quiet` when idle), so transitioning `0 → 1` urgent item causes zero layout shift. While the pointer is in the queue, new cards wait, so nothing moves under the pointer. A Ghost "N new" button before the trailing count or summary shows them. They also show when the pointer leaves.
- **Ranking:** most urgent first, and newest first inside each rank.
  1. Asks: Waiting on you, Failed, a usage-limit park that Loom does not resume by itself, and a stalled thread. Each is a card. A stalled thread ranks after every direct ask (a question, a permission, a failure), however old the ask: nothing waits on you there, so it never pushes one down.
  2. Ready to land (dedicated section between Needs you and In progress, in Ready Green with unheld count and "+N held"): threads with work to land in stable land order (`readiness::land_order`), with `After`-chain hairline elbow indentation for held cards, `Review` and `Land` buttons (respecting hard Safeguards landing gates D1), and a progressive-disclosure `Details` toggle opening the inline Safeguards / Rebase / Fix / Send comments / Remove link drawer anchored via `Tx::keep_on_screen`. Research Ready-for-review threads without branches stay in Needs you as Review cards.
  3. In progress: Working, Queued, auto-parked, and peer-waiting threads (`Slot::InProgressWaiting`, chain icon + inline `Stop waiting`). Always unfolded unconditionally on both Coordinator and Thread screens for direct 1-click thread opening: compact lifted-card rows under "In progress" in Loom Indigo, with a 20 pt state-dot (or chain) slot, title in UI Medium, steps ("1 of 3") or age in Tech, and one Muted line of what it does.
  4. Done: Stopped and Done. The three newest rows show under "Done".
- **Card head:** a concentric 28 × 28 pt semantic icon tile (`theme::state_tile`), the title (wrapped to two lines), and its state and age under it (omitting the state word when the section header above already names it, such as `Ready for review` cards keeping only age or `Ready to sign`/`Held`, and trimming repeated `Auto-pilot paused` prefixes from escalation card fallback bodies). There is no Open button: a press anywhere on the card opens the thread, with the kit hover and press fills, and the card's own buttons (answers, Allow and Deny, Review, Resume, the nudge) keep their actions. For the keyboard and screen readers the head is the card's one target, a button named "Open <title>". The card of the thread that is open in the centre is not pressable; it takes `theme::selected_fill` and a quiet "Viewing" chip instead of a border ring. Every card carries its thread's static 16 pt dot scope bar along its bottom edge (`needs-scope:<tid>`), its one state signal; there is no top mist on a card. Why: Open repeated what a press on the card should do, and cards without buttons (the rows) already opened from anywhere. <!-- 2026-12-04: queue card tweak -->
- **Ask cards answer in place:**
  - A decision shows its question and one Regular button per answer. The recommended answer is filled, and each answer's consequence is its tooltip. After a pick, a "Sent" row with an indigo edge shows until the thread moves on.
  - A tool request shows a verb-specific heading (`"Run command?"`, `"Write notes/spec.md?"`, `"Edit src/theme.rs?"`, or `"Allow <tool>?"` for MCP and other tools), the request in Mono (4 lines at most, with compact line/diff summaries on writes and edits), and Allow once, Allow for this thread and Deny. Permission cards use two button styles only: `Contrast` for the primary, and the secondary variant (Outline in dark, Neutral in light) for its peers. Deny is never Ghost. The buttons stack in two rows: Allow once and Deny, then a full-width Allow for this thread. Why: a bare-text Deny wraps alone onto a second line and mixes three button styles in one card. <!-- 2026-12-02: "write all" (judge-notes.md, atlas/queue-worst-dark.png) -->
  - A worker's question shows the question and "Open the thread to answer."
  - A failed turn shows one plain sentence, the raw error on one middle-cut Mono line, and Resume.
  - A manual park shows the reset time, or says that none was reported, and Resume now.
  - A stalled thread shows its cause line, one plain sentence and, when one helps, one nudge (Stop turn or Restart agent). While the thread is open in the centre, its stall banner carries the nudge instead.
- **Review cards:** the head, the last report in two lines, the readiness facts line, and Review. The facts line is the same line as the thread's Ready to land row in the right rail (`loom_core::readiness`), so the two never disagree.
- **Rows:** a lifted card with a 20 pt state-dot slot, the title (cut at the end) with the age (or the step count) in Tech at the trailing edge of its line, and a second line. The row draws no id; the title's tooltip ends with it. The second line is the live action or the reason. A row with neither has no second line: the dot and the section already say the state, so the row never repeats it. The same goes for a card's body under its head.
  - A thread with a task list says its current step, not its last tool call ("Checking supported devices · 1m 12s"). The exception is when the strip warns that the thread went quiet. Its count sits at the trailing edge in Tech ("2 of 5").
  - A working thread without a task list says its phase word, with the turn's time: "Exploring · 1m 12s", "Editing", "Testing", from `loom_core::activity::phase` over this turn's tool calls (`strip::settled_phase`). The word holds through a lone call of another kind and changes only after two phased calls in a row agree, so it never flickers; a call with no phase (a commit) is skipped. With no phased call it says "Working". A queued follow-up adds "· 2 queued".
  - A thread that planned a wait (a `loom-wait` fence) says "Waiting for the eval run until 14:30" until the clock passes it; an overdue wait becomes a stall card ("Wait ran over").
  - A stalled thread that is open in the centre says why on its row, "No progress · 25m" or "Wait ran over · 8m", in Waiting Amber (the existing ink; no sixth ink). Its card in Needs you gives way to the row, as before.
  - A thread that waits for its automatic retry reads "Retries at" with the clock time in Tech.
  - A Done row says what the thread got done, in the plan's words when the plan names it.
  - A press opens the thread in the centre. The open thread's row takes the calm selected tint (`theme::selected_fill`) in place of its lift — never `scope::focus_edge`, a thin edge bar, or a duplicate moving scope. In progress rows hold a fixed 64 pt height and pin a clean 3 pt static inset progress pill bar along the text rail only when active determinate `TodoWrite` progress exists (hiding stale completed lists from earlier turns while a new turn is starting).
- **Keyboard and announcements:** Tab visits the controls as before. With the keyboard already on a rail card or row, ↑ and ↓ step through the visible cards and rows (the Coordinator row first, then Needs you, Ready to land, In progress and Done), Return opens the focused head or row, and Esc gives the keyboard back to the centre composer (in the floating queue, Esc closes it). Instant, no hint bar, and no letter keys: a letter does nothing in the rail. A screen reader hears, politely, which Needs you cards arrived ("Needs you: Fix tests", "3 new items need you") and left ("Fix tests no longer needs you"); the first look at a project says nothing.
- **Coordinator row:** the anchor above "Needs you". It has the hub icon, "Coordinator" in UI Medium, and "Project conversation · <model>". It never shows the status sentence, which shows once above the composer. Its trailing word is "Viewing" in Faint Ink, or the unread dot and "New"; otherwise it has none, because the toolbar path is the way back. While the conversation is in the centre, it is the selected row, with `theme::selected_fill` (no bottom `scope::focus_edge`). While a thread is open, it sits as a neutral lifted row, and a press returns to the conversation.
- **Footer:** two equal-width Outline buttons, "Plan 2/6" and "Files N", with no hairline above them. "Plan 2/6" counts the done steps of all steps. With nothing to count, a label has no figure ("Plan", "Files"). Each button opens the Overview sheet on its tab.
- **Empty:** with no threads in a project, one row in Small Wrap: "No threads yet. Describe work in the conversation and Loom hands it to a thread." When threads exist and nothing asks, there is no empty row in the list (removing the redundant "Needs you / Nothing needs you" copy echo); the fixed 40 pt header itself displays the inline Muted Ink check icon (`theme::CHECK`) + "All clear" with the truthful live Tech summary (`1 ready · 2 working`, `3 done`, or `All quiet`) in both `This project` and `All` scopes.
- **Floating panel:** in narrow windows, the same queue sits in a 384 pt panel under the toolbar. The panel has the Floating lift and an 18 pt corner (`theme::PANE_RADIUS`). A press outside the panel closes it. The toolbar badge "Needs you N" opens and closes it. The badge is a 22 pt capsule. It is Waiting Amber at a 14% tint when something needs the user, and Muted Ink when nothing does.
- **Motion:** cards enter and leave through `theme::motion::appear` (CARD: 180 ms, scale 0.95 and opacity, with an exit 20% faster). Rows have no press scale, because the user presses them many times a day and the press fill is the feedback. Buttons keep the 0.97 press. Opening or switching a thread is instant (`tx.instant()`). The path, the focus edge and the counts do not animate. The floating panel fades in on POPOVER timing.
- **Numbers:** counts, ages, commit counts and ids use Tech (Geist Mono, fixed 600-unit width), so their figures never jitter horizontally. A card's state line keeps its words in Caption and puts the age in Tech ("Waiting on you · 15m"). Counts go through `words::number` ("Files 1,284").

### Outcome lines and Coordinator transcript rhythm
- **No centre-pane board (Jakob's Law, Option A t-0129):** the Coordinator conversation mounts no board between the newest message/reply and the composer. Messages and streaming replies land directly above the composer; live thread status lives in the right rail (`Needs you`, `Ready to land`, unfolded `In progress`, `Done`) and the Coordinator composer's 22 pt braided multi-thread Strand track.
- **Outcome lines:** the hub writes one `outcome` entry when any thread turn ends (append only). Each is a 24 pt line in the column: a 20 pt dot slot, the state word in Caption Strong ("Ready for review" in Success ink, "Failed" in Failed ink, "Waiting on you" in Ink, "Done", "Stopped" and "Parked on limit" Muted), the title in Caption Strong (cut at 45 % of the column; the id is in its tooltip), then the facts in Caption Muted ("+2 commits · 14m · 1 skipped test", "wrote repo-map.md", "asks: …"). A turn that messaged other threads ends its facts with one "told <title>" fact ("told A and B", "told A and 2 more"); the words it sent are in the line's tooltip, never on a line of their own. Adjacent lines are one list row, 4 pt apart (padding, never margins). Runs of four or more adjacent settled (`Done`/Merged) outcomes fold into one compact 24 pt `"Done · N threads"` disclosure row on the same 20 pt dot rail with a muted title preview and chevron; pressing it opens a Floating popover in the overlay layer (zero CLS on expand, Esc returns focus), while `Failed`, `Waiting on you`, and `Ready for review` outcomes stay always visible and break settled runs. A press opens the thread. They never use Waiting Amber, never set the Coordinator's unread dot, and the coordinator never reads them (its event has each result).
- **Dispatch cards stay static (R3.10):** a thread card in the transcript records what was started and what it was asked. Its live state lives in the right rail and the composer Strand, never on the card. A press opens the thread with the hover and press fills and no press scale: a 760 pt card would move too far.
- **Replaced suggestions:** a suggestions card that newer suggestions replaced folds to one Faint line, "Replaced by newer suggestions · 1 thread", with a chevron; a press opens the card, and its "Replaced by newer suggestions." note folds it again. Open or folded is kept while Loom runs.

### The fresh home
- **When:** the coordinator conversation before anything is said in it. The fresh-home hero heading renders in Geist Serif 28 pt (`theme::hero_heading`), followed by the goal in Body and Ink. On the first project ever made, the name materialises through the dither veil there. Before the first thread exists, a 48 pt reactive Strand ideation panel (`scope::fresh_home_scope`, `conv-welcome-strand`) sits above How Loom works: loose filaments at rest (`tension = 0`) that gather, brighten into Loom Indigo, and pull taut as the user types their first message (zero idle redraws).
- **How Loom works** (until the first thread): three equal columns. Each column is a drawn 16 pt icon in Muted Ink, centred over its words in Small Wrap. A drawn chevron sits halfway between two columns. The words are "Say what done looks like", "The coordinator starts threads" and "You step in only when needed". There are no tiles and no intro sheet. The home says it where the work starts.
- **Where things stand:** once threads exist, one line says where they stand. It shows only while the queue is out of sight, so it never repeats the queue beside it. Counts are in Tech, and words are in Small Wrap. The thread total is Muted. Each other part is in its state ink. "in progress" is the queue's word for Working, Merging and Queued, and it is Loom Indigo. For example: "6 threads · 1 waiting on you · 1 ready for review · 2 in progress".
- **Ways to start and Ask the coordinator:** one lifted card (`theme::lifted_card`) of plain text rows with the hover fill. A press fills the composer and focuses it. It never sends. Before the first thread, the card is "Ways to start". After it, the card is "Ask the coordinator". The goal decides which rows show, and the rows never quote it. With nothing to go on (no goal and no repository), there is no card.
- **No goal yet:** the composer reads "What should this project get done? Your first message becomes its goal.", and the first message becomes the goal.

### Banners
- **Waiting banner:** on the full-window Settings pages only (Project Settings, Loom Settings), under the page header. It has a 10% Waiting Amber tint and a 30% border, the warning icon, one sentence, and an Open button. On the main screen (Coordinator, Thread, and Review), the queue rail stays visible and says what waits on you, so the banner does not show there.
- **Paused, CLI missing, coordinator stuck, stalled thread:** the same banner form in the matching ink, in the one banner slot (`theme::banner_slot`): over the conversation, or under the thread strip. A thread's slot also holds a failed or stopped turn with Resume, a park with Resume now (and Switch model on pi), a legacy or imported thread's note, a model switch waiting for the turn to end, and why the thread waits. A stalled thread's banner is Waiting Amber, and it carries the thread's single nudge button while the thread is open.

### The plan
- **What it is:** the coordinator's own plan for the project, one Markdown document that it rewrites whole (`update_plan`). The sections are Goal, To do, Done and Decisions. There is no "Now" section, because what runs and what waits on you shows live beside each step and in the queue. The hub stamps when the plan changed, and drops the coordinator's own "Last updated" words. The plan lives in the Overview's Plan tab and nowhere else. The queue footer counts it ("Plan 2/6").
- **Head:** the progress in UI Medium ("2 of 6 done") on the left. The age line is Faint, on the right ("Updated 12 minutes ago · 2 changes since you looked"). An idea marked Later does not count toward the progress. There is no bar, because the count says it.
- **Sections:** in the file's order. Each section is a disclosure row. It has the drawn chevron (right when folded, down when open), the heading in UI Medium, and its count in Tech. Goal, a section whose steps are all done, and long prose start folded, unless they hold news since the last look. Open steps never fold. Everything under a heading is inset to its words (20 pt). Prose renders as the conversation's Markdown, and steps sit in a card.
- **Steps:** one card per checklist, with hairlines between rows. The steps are not checkboxes, because the coordinator ticks them. An open step has a 6 pt Faint dot. A done step has `theme::STEP_DONE` in Muted Ink. The words are UI, in Muted Ink when done. "Later" is a Faint word at the trailing edge, so the words keep one left edge. A step that names a thread ends with the thread's state dot and its title in Muted Ink, cut at the end (the thread takes 220 pt at most). The state's words follow only when it waits on you, failed, or is ready for review. A press opens the thread; the tooltip says so and ends with the id. Another thread the step's words name reads as its title.
- **Since you looked:** a step that is new since the last visit carries a small outlined tag, "New". A step newly done carries "Done since you looked". The tag is Caption Strong in Ink with a 1 pt `border_strong` edge. It has no wash and no accent. A first look marks nothing. The marks stay until the user leaves the tab.
- **Empty:** "The coordinator keeps its plan here." and a Ghost "Ask for a plan" that fills the composer. It never sends.

### The Files tab
- **Sections:** the library comes first: files that every thread can read. Then come the files each thread made. For a research thread, these are its work folder. For a code thread, these are its changed, new and deleted files against its base, never the whole checkout. Loom reads them off the UI thread when the tab opens, and again every 10 s while it shows.
- **File rows:** every file row is the same object, in the library and in a thread's section.
  - The kind tile is 34 × 28 pt. For a file that is not a picture, it is a drawn page with its corner folded (`theme::DOCUMENT` in Faint), like Finder's generic document. The extension sits on its lower half in Tech's face (`theme::kind_label`), at 6 pt, or 5 pt for five letters. An image shows its own picture, cropped to fill, through the shared thumbnail cache.
  - The first line is the document's title when it has one, else its name, in UI.
  - Under it is one Faint line, cut in the middle, in a fixed order. First comes how the file changed ("new", "changed", "deleted") or its size in Tech. Then comes where it is: its folder, or "from <the thread's title>" for what a thread kept in the library ("from t-0003", the id in Tech, only for a thread that is gone). Last comes its file name, only when a title replaced it.
  - The tooltip is the path and the first lines of the document.
  - A press on the row opens the file.
  - The row's controls show only while the pointer is on the row or focus is in it (`hover_group`, `group_opacity`). Reveal in Finder is on every row, always last. Library rows have Remove before it. Both are Regular icon buttons.
- **Origin:** the row says origin once, in words. There are no origin pills.
- **Thread sections:** a section head has the thread's state dot, title, count in Tech and an Outline Open button. A section folds at five rows, with "Show all N" under it. Its label starts under the names, and one row is never folded away.
- **Trailing edge:** every trailing item in the list ends on the sheet's content edge. These are the head's Add buttons, the library's note, each section's Open, and the ink of each row's Reveal.
- **Search:** it matches every word in names, titles and folders, in any case and with any accent. Once typing pauses (0.3 s), it also looks inside text files off the UI thread (up to 400 files, 512 KB per text file, skipping binaries). A file found only by its text shows the matching line as its second line. With no match, the tab says "No file name or text matches “q”."
- **New project:** the New project dialog calls these files "Repositories and files" and says they show in the Files tab. A chosen one is a File or a Folder.

### Decision and question cards
- **Decision card:** on the thread's report card. It has 2 to 4 option rows, each with a Label title and a Muted consequence. One row has a Recommended badge in Loom Indigo. In the queue, the same decision shows as answer buttons only (see The queue). A faint line under the options reads "Pick one, or reply in your own words."
- **Permission and question cards:** the full card is in the thread, a neutral lifted card anchored at top-left by a concentric 28 × 28 pt amber icon tile (`theme::state_tile`, lock for permission, ask for question — zero vertical edge bar). The thread permission card also includes an optional single-line note field under the buttons so the user can send a short reason with Deny (Enter denies with the note; pressing Deny with the field empty still denies in one click). The queue's ask card keeps Allow once, Allow for this thread and bare Deny compact without a text field. A question opens in the thread.
  - **Scope reason:** a call outside the worktree says why in one sentence under the request: Waiting Amber while the card waits on you, Muted once it is answered. It is a caution, not a failure, so it never takes the Failed ink. A call Loom always asks about adds "Loom asks every time for this. It can't be saved as a rule." in Muted, and offers no grant.
  - **Answered:** the card folds to one Faint receipt line, 24 pt tall: a check (allowed) or a cross (denied), the answer in words ("Allowed once", "Allowed for this thread", "Always allowed in this project", "Allowed by a project grant", "Denied: <note>", "No longer open"), "·", the request in Mono cut in the middle with the whole request on hover, and a chevron. A press opens the full record under it (the heading, the request, the scope reason in Muted) in a flat card; a second press folds it. Why: the record goes quiet once the decision is made, so the live card under it wins. <!-- 2026-12-05: t-0083, audit Q12–Q14 -->
- **Question card:** For one question with one answer, a press on an option sends it. For several questions or a multi-select one, the user picks and then presses Answer. Skip (Ghost) lets the thread use its judgment. A Faint "or type your own answer below" says that the thread composer answers too.

### The weave (signature)
- **Composer and card bars (the dot scope, `scope::bar`):** the one state signal on a surface that has a bottom edge. Three to four asymmetric digital filaments weave across a recessed dot bed (2.8 pt pitch) in a solid track along the surface's floor, with a hairline on top: 22 pt (seven rows, four filaments) on both composers (`composer-scope`, `thread-composer-scope`), and 16 pt (five rows, three filaments, always static) on `Needs you` queue cards (`needs-scope:<tid>`). **Single Focal Strand Rule:** at most one Strand moves on screen at a time—the active centre composer. Queue `In progress` rows carry no Strand bar (they already show their indigo dot, step count, and live phase, matching the calm density of `board.rs`, and take the static 6 pt `focus_edge` when open in the centre), and dispatch cards in the conversation stay static and carry none (R3.10). Built on Hex's `dot_scope` optics (CRT slope dimming, exact distance to each filament, two-speed phosphor at 0.15 s head / 0.60 s tail, variable dot radius, calibrated dark-mode crossing flares at `0.52` core / `0.11` halo, quiet unlit bed) with incommensurate filament frequencies so strands never form symmetric chain-link loops. The ink is the state's (`theme::state_color`). One physical lifecycle phase per state, from ideation to completion:
  - Queued (ideation): loose, fragmented raw filaments resting quietly on the dot bed.
  - Thinking (gathering): filaments lengthen and draw together with slow traveling surges (`speed: 0.52, energy: 0.68`) whenever the coordinator or open thread is starting, thinking, or writing prose.
  - Working (weaving): filaments pull taut and interlace rapidly, flaring at organic crossings (`speed: 1.05, energy: 1.02`) while actively executing tool calls or merging.
  - Waiting on you (suspended): frozen taut mid-weave, pinched around one luminous amber knot.
  - Parked on limit (paused): woven cleanly up to the stop point, trailing into loose wisps beyond.
  - Failed (severed): snapped mid-bar, fraying apart into whipping broken red filaments.
  - Ready for review (woven): all filaments converge into one calm, luminous unified green cord.
  - Done and stopped (settled): a quiet, low-intensity finished wire.
  - **Coordinator multi-thread braided Strand (`scope::coordinator_bar`):** while this project's Coordinator is actively busy, its 22 pt track yields to steady single-tone Coordinator Indigo (unaffected by background threads' tool calls, post-turn outcome lines, or other projects' coordinators). While the Coordinator is idle, up to 6 active/waiting/ready/failed/queued threads each weave as a colored lifecycle filament in that same 22 pt track (Indigo Working/Thinking, Amber frozen knot Waiting/Stalled, Green converged cord Ready, Red snapped Failed, Muted Queued), with stable per-thread filament slots (`fiber_slot`) and continuously integrated phases (`PhaseTracker`) so `Thinking ↔ Working` transitions and recency updates never jump phase or swap waves. Threads past the sixth are never silently dropped: a quiet "+N more" in Tech (`composer-scope-more`) sits at the track's end and the track's accessible label says "N more not shown". It adds no motion and no redraw.
  - Only Working and Thinking move, on one clock (`scope::animating`) that ticks only on `Screen::Main` when the mounted centre composer has a moving tone (Coordinator busy, open active thread, or braided Coordinator Strand with at least one Working/Thinking thread), and pauses on Review, Settings, Overview, Checkpoints, or when all woven threads are still; every other tone and static braided frame is cached across frames without eviction by moving frames. Under Reduce Motion all active tones freeze cleanly on a canonical still frame.
  - One signal per surface: a surface with a bar has no inline 48 × 14 field and no top mist. The thread's live line above its composer keeps a quiet dot beside its words. The bar is decoration (`a11y_hidden`); its surface always says the state in words.
- **Inline field:** 24 × 7 dots on a 2 pt pitch (48 × 14 pt), thresholded through an 8 × 8 Bayer matrix, for indeterminate waits with no surface of their own (loading a transcript, reading sessions, a handoff being prepared). It has six modes:
  - Quiet: near-empty and still.
  - Thinking: a slow density wave.
  - Tool: density rises with a soft pulse, and more threads make it denser.
  - Waiting: frozen at mid-density in the accent. The freeze is the signal.
  - Parked: drained, then refilled toward the reset.
  - Finished: it sweeps to a solid band, holds, then dissolves.
- **Bottom progress edge (`scope::focus_edge_progress`, static):** draws a still 6 pt settled Strand filament edge (two dot rows at 2.2 pt pitch, quantized to determinate `TodoWrite` progress when known) along the floor of actively working thread strips only. Sidebar rows, queue cards, Coordinator rows, and the Review strip do not draw `scope::focus_edge`; the Strand dot-scope lives in the composer field area so only the active centre composer's `Working` or `Thinking` bar signals live work.
- **Motion:** each parameter of the inline Bayer field (`dither::Field`) eases on a critically damped spring, so a mode change bends the motion and does not restart it; the dot scope (`scope::bar`) renders stateless lifecycle frames and snaps cleanly on tone changes. Under Reduce Motion, both show a still picture of their mode.

### Named Rules
**The Record and Queue Rule.** The conversation says what changed and what you can do next. The queue says what waits on you. The thread says what it is doing now. A fact has one home: the right rail never repeats the coordinator's status sentence, and the conversation never shows answer buttons for a thread's ask.

**The Words With the Weave Rule.** The animated dither field never stands alone. Every place it appears also says the state in words.

**The One Filled Button Rule.** A region has at most one Contrast-filled button (deep indigo `#1e2d8a` in light, pale indigo `#bed0ff` in dark), and it is the action that commits.

**The Still Surface Rule.** Apart from the weave, nothing moves at rest. Entrances use ease-out (0.23, 1, 0.32, 1) within 300 ms and never ease-in. Longer exceptions are the startup mark (280 ms), first project name (500 ms), completion band, and rail entry (360 ms and 448 ms). Put `.transition(...)` and `.transition_motion(...)` on the outermost mounted element (`needs-float-layer`, `overview-layer`), never only on a child. Never stagger groups inside a modal that already fades in. Why: Rune puts its default 0.30 s and 0.24 s fade on the mounted root. So child fades linger, and inner staggers double-draw past 300 ms. <!-- 2026-12-02: "write all" (steps 10, 26, motion_rules.rs) -->

## Do's and Don'ts

### Do:
- **Do** use Loom Indigo only for the uses listed under Primary (The One Thread of Colour Rule).
- **Do** take every state colour from `theme::state_color`, and keep to the five state inks (The Five Inks Rule).
- **Do** pair every animated dither field with words that name the state (The Words With the Weave Rule).
- **Do** separate surfaces with a neutral tonal step and soft Raised lift rather than heavy 1 pt card borders or thin edge bars.
- **Do** cut text only through `trunc.rs`: middle for paths and branches, end with hover for previews, and wrap for titles.
- **Do** make icon-only buttons only with `theme::icon_button`, so each one has a name and a tooltip.
- **Do** keep reading content and log cards inside the 760 pt column. Only table cards use the 1,040 pt lane.
- **Do** keep both centre views on the shared page: the same column, rhythm, banner slot, status slot and composer (The One Page Rule).
- **Do** let the queue yield before the centre. Below a 460 pt centre, it floats (The Centre First Rule).
- **Do** give a resting card the Raised lift through `theme::lifted_card` and anchor status cards with a 28 × 28 pt semantic icon tile (`theme::state_tile`).

### Don't:
- **Don't** use text glyphs, braille, block or box-drawing characters, spinners, loaders or indeterminate progress as visuals. The weave is the only "something is happening" picture.
- **Don't** use thin vertical accent bars, solid 2 pt top rules, or clipped corner borders to signal state or selection.
- **Don't** imitate a terminal: no green-on-black, no block-character art, and no fake TUI frames around transcripts or tool rows. The terminal pane is a real terminal styled as Loom: Loom's planes and inks, no blink, no frames.
- **Don't** turn the queue, the Overview sheet or Usage into a metrics dashboard: no gauges, KPI tiles or decorative charts. Usage stays a plain bar, a percentage and a reset time.
- **Don't** add a sixth state colour or a per-project status colour. Project marks are identity, not state.
- **Don't** fill more than one button per region with Contrast.
- **Don't** stretch a segmented control across a pane, or give a view tabs to reach a list that a sheet can hold.
- **Don't** tint the neutral planes. Indigo is an accent mark, never a surface colour.
- **Don't** retune the motion tokens (durations, curves, the 0.97 press, the 0.95 entrance) to get tactility.
- **Don't** use Geist Serif outside named places (20 pt) and the Fresh Home hero (28 pt).

## UX & Interaction Principles

Reference checklist for UI and UX work. Consult the relevant categories when designing or auditing a surface, cite the principles that apply (and any trade-offs) in the design brief, and turn the 2–4 principles most at risk into explicit Safeguards for the thread.

### Responsiveness and perceived speed
- **Perceived latency:** how fast an action feels matters more than wall time. Acknowledge input at once and keep the surface responsive.
- **Response time limits:** keep direct feedback under 100 ms, flow under 1 s, and show progress words past 1 s.
- **Doherty threshold:** keep system response under 400 ms so you stay in flow.
- **Optimistic UI:** show low-risk state changes at once (such as pinning a project) and roll back with a reason if saving fails.
- **Skeleton screen:** hold final geometry while content loads instead of flashing a blank void or spinner.
- **Stale-while-revalidate:** show the last known state at once and refresh in the background without blocking input.
- **Prefetch on intent:** warm cheap, side-effect-free data on hover or focus so clicks land at once.
- **Animate the result, not the wait:** spend motion on settled outcomes, not loading loops (only the weave moves while waiting).

### Motion
- **Frequency-gated motion:** reserve animation for infrequent transitions. High-frequency actions (switching threads, list rows, keyboard moves) stay instant (`tx.instant()`).
- **Ease-out vs ease-in:** use ease-out (`0.23, 1, 0.32, 1`) so transitions feel immediate. Never use ease-in (The Still Surface Rule).
- **Interruptible animation:** users must be able to reverse, retarget, or cancel mid-transition without waiting for a timer to finish.
- **Spatial continuity / transform-origin:** popovers, chips, and sheets originate from the control or selection that triggered them, and moving items preserve spatial orientation.
- **Rubber-banding:** overscroll and drag limits resist smoothly rather than hitting a hard wall, returning cleanly to rest.
- **Reduced motion:** honour macOS Reduce Motion everywhere—swap in place, show a still frame for active weaves, and disable entrance blurs, pops, pulses, and sweeps.
- **Hitstop / juice:** use tactile restraint—micro-feedback (like the settled 0.97 button press at 120 ms) should confirm contact without slowing work or adding visual noise.

### Information and navigation
- **Progressive disclosure:** show the decision-critical facts first and tuck secondary details, full logs, and infrequent actions behind disclosures, popovers, or `⋯` menus.
- **Information scent:** labels, paths, and row previews should tell the user what lies behind a click before they commit to it.
- **Affordance / signifier:** interactive controls must look interactive (clear hover/press fills, cursor, focus ring) and static labels must not masquerade as buttons.
- **Recognition over recall:** show thread titles, readable states, and concrete options instead of forcing users to remember IDs, flags, or syntax (The Title, Not the Id Rule).
- **Hick's law:** keep visible choices few and ranked. Cap strip actions and group overflow into `⋯`.
- **Fitts's law:** keep frequent targets generous (at least 24 pt, full-row click areas) and close to the pointer.
- **Jakob's law:** follow native macOS conventions (shortcuts, toolbar paths, menus, Escape to dismiss).
- **Mental model:** match projects, coordinator, threads, and review. Keep one home per fact (The Record and Queue Rule).
- **Empty state:** explain what belongs in the space and offer one clear next step instead of a blank view.
- **Keyboard-first / command palette:** every frequent action works from the keyboard (`⌘K`, `⌘J`, `⇧⌘D`, `⌘[`, `Esc`).

### Error tolerance and trust
- **Undo over confirm:** apply reversible removals at once with an Undo toast. Reserve confirmation dialogs for irreversible actions.
- **Poka-yoke:** make wrong actions hard to trigger. Name the composer target, disable invalid commits with tooltips, and gate merges on Safeguards.
- **Error prevention / recovery:** state failures in plain words, keep user input intact, and place the recovery action beside it.
- **Complete state coverage:** design and check every state (empty, loading, partial, error, stalled, offline, worst-case content).
- **Graceful degradation:** when a dependency, CLI, or remote check is unavailable, keep the rest of the workspace usable and state clearly what is degraded.
- **Idempotency:** repeated clicks, retries, or refreshes must be safe and converge on the same state without duplicating work or corrupting records.
- **Autosave / no lost work:** preserve drafts, preferences, and in-flight state automatically so switching views or restarting never discards user work.
- **Local-first:** keep state readable and actionable on disk without waiting on the network, syncing remote status (such as GitHub PRs) asynchronously.

### Visual consistency and stability
- **Layout shift (CLS):** keep containers, strips, and controls at stable sizes. Never shift rows under a pointer or jump columns across views (The One Page Rule).
- **Stable identity:** keep element keys, list ordering, and anchor positions stable across updates so selections, scroll positions, and focus never jump.
- **Visual hierarchy:** establish clear focal order through type scale, weight, tonal contrast, and one filled button per region (The One Filled Button Rule).
- **Design tokens:** pull every colour, spacing, radius, shadow, and motion value from `theme.rs` tokens rather than ad-hoc literals.
- **Optical alignment:** align icons, text baselines, and glyphs by eye as well as geometry so rows and buttons feel balanced.
- **Concentric radius:** match nested corner radii to their container (`outer - padding`, via `theme::concentric_radius`) so inner tiles and controls nest cleanly (The Concentric Corner Rule).
- **Tabular numerals:** render live counts, ages, durations, and diff totals in Geist Mono (`theme::tech`) or Allo with `'tnum' 1` so changing figures never jitter horizontally.
- **Information density:** keep Mac-productivity density—compact chrome with a generous 760 pt reading measure—adding data only when it informs a decision.

### Copy
- **Microcopy:** make every tooltip, placeholder, helper line, and empty-state sentence specific, plain, and useful at the moment of action.
- **Verb-first labels:** lead buttons and menu items with the action verb (`Merge PR #12`, `Ask to verify`, `Copy branch`) rather than vague labels like `OK` or `Submit`.
- **One verb per action:** keep each control's label consistent across buttons, tooltips, menus, and receipts so the same action never wears two names.
- **Let the layout explain:** use placement, grouping, and visual hierarchy to carry structure instead of writing explanatory paragraphs or redundant headings.
- **Front-loading:** put the decisive word first in titles, badges, and status lines so the user gets the point even when text is scanned quickly or cut at the end.

### Product judgment
- **Job to be done:** anchor every surface in the concrete user job it serves (decide, review, unblock, land) rather than mirroring internal architecture.
- **Time to value / aha moment:** get a new project from first message to useful running work with minimal setup and zero ceremony.
- **Pit of success:** make the safe, intended workflow the easiest path by default so users fall into good outcomes without reading docs.
- **Sensible defaults:** choose defaults that work out of the box for daily use, exposing overrides only where projects genuinely differ.
- **Escape hatch:** always leave a clean way out when automation or structure gets in the way (copy merge command, open in Terminal/Rex, reply in your own words).
- **Low floor, high ceiling:** stay immediately legible on a first project while rewarding daily power users with keyboard flows, Safeguards, and multi-thread orchestration.
- **Paper cuts:** treat small recurring annoyances (truncated tooltips, focus loss, stale badges, awkward wrapping) as first-class defects worth fixing.
- **Friction log:** capture moments of hesitation, confusion, or extra clicks during real use so recurring rough edges turn into targeted fixes.
- **Kano model (delighter):** nail reliability and speed first. Add craft touches only when they reinforce calm and clarity.
- **Peak-end rule:** make the highest-stakes moments (unblocking an ask, reviewing a diff) and endings (landing a thread cleanly) feel calm, clear, and decisive.
- **Dogfooding:** build and test Loom by using Loom daily for its own development, letting real workflow pain guide priorities.
