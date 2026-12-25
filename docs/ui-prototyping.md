# Pre-Rust HTML UI Prototyping Kit

Loom UI/UX threads prototype layout, navigation, and interaction changes in offline HTML before writing Rust. This kit gives every prototype Loom's exact Warm Linen & Cobalt-Indigo tokens and a lightweight, zero-dependency feedback loop inspired by TasteLab.

## Kit files

| File | Purpose |
|---|---|
| [prototypes/loom-tokens.css](prototypes/loom-tokens.css) | Generated CSS custom properties (`--loom-*`) from [../DESIGN.md](../DESIGN.md) for Light and Dark themes (`prefers-color-scheme` plus `[data-theme="light"\|"dark"]`). |
| [prototypes/loom-feedback.js](prototypes/loom-feedback.js) | Self-contained offline feedback dock (~60 LOC): spatial DOM pin comments, inline `data-copy-slot` copy diffs, outcome-named actions, and one-click thread copy. |
| [prototypes/sample.html](prototypes/sample.html) | Working offline sample showing Light/Dark theme switching, a single-axis A/B pair, editable copy slots, and spatial pins. |
| [../scripts/gen_prototype_tokens.py](../scripts/gen_prototype_tokens.py) | Stdlib-only generator that keeps `loom-tokens.css` synchronized with `DESIGN.md`. |

## Token sync contract

Tokens flow one way:

`crates/loom-app/src/theme.rs` → `DESIGN.md` → `docs/prototypes/loom-tokens.css`

- After updating tokens in `DESIGN.md`, regenerate the CSS preamble:
  ```sh
  python3 scripts/gen_prototype_tokens.py
  ```
- `scripts/check_design_drift.py` (run automatically by `./bin/agent-cli checks` and `./bin/agent-cli gate`) verifies that `docs/prototypes/loom-tokens.css` matches `DESIGN.md` byte-for-byte.

## Building a standalone `$LOOM_OUTBOX` prototype

All prototypes must work completely offline (`file://`) with zero external fonts, CDNs, or network requests.

1. Start from [prototypes/sample.html](prototypes/sample.html).
2. Inline `docs/prototypes/loom-tokens.css` inside `<style>` and `docs/prototypes/loom-feedback.js` inside `<script>` if the prototype will be shared as a single file in `$LOOM_OUTBOX`.
3. Wrap the interactive surface in `data-proto-canvas` so pin coordinates (`x_pct`, `y_pct`) stay stable relative to the prototype frame.
4. Mark editable microcopy with `data-copy-slot="<slot-name>"` (for example `card-title`, `primary-cta`, `empty-state-body`).
5. Cite the 2–3 applicable [../DESIGN.md](../DESIGN.md) UX & Interaction Principles (and any trade-offs) in your thread brief, and verify them before writing Rust.

## Feedback mechanics (`loom-feedback.js`)

- **Spatial DOM pin comments:** Click **Pin** (or hold `Alt` and click anywhere on `data-proto-canvas`), type a short note, and press `Enter`. Each pin records `{ x_pct, y_pct, target, note }`. Click any numbered pin marker to remove it.
- **Click-to-edit inline copy diffs:** Every `[data-copy-slot]` element is `contenteditable`. Editing text highlights the slot and records `{ slot, before, after }` automatically.
- **Outcome-named actions:** Choose the next step directly instead of writing prose boilerplate:
  - **Keep going** — direction is right; refine details on the next pass.
  - **I can't say why** — something feels off, but the reason is hard to articulate (triggers the single-axis A/B pattern below).
  - **Try something different** — discard this structural approach and explore an alternative.
  - **Build this** — lock the prototype and move to Rust implementation.
- **Copy feedback for thread:** One click copies a structured Markdown block (outcome, active `theme`/`variant`, copy diffs, and spatial pins) to the clipboard, with an offline `execCommand('copy')` fallback for `file://`.

## Breaking deadlocks: the `"I can't say why"` single-axis A/B pair pattern

When a user selects **I can't say why** (or says "something feels off" without knowing which knob is wrong), **do not** ask them to write a design critique and **do not** redesign five variables at once.

Instead, run focused single-axis binary rounds:

1. **Pick one hypothesis axis.** Change *only* one visual or interaction variable between **A** and **B** while holding every other token (copy, spacing, colour, typography, and content) identical. Good axes:
   - **Action hierarchy:** inline secondary buttons vs. single Contrast CTA + `⋯` overflow (see [prototypes/sample.html](prototypes/sample.html)).
   - **Density:** Comfortable (`14.5/23.5 pt`, `28 pt` controls) vs. Compact (`14/21 pt`, `24 pt` controls).
   - **Surface separation:** tonal lift (`--loom-bg-card` + `--loom-shadow-raised`) vs. hairline border (`--loom-border`).
   - **Disclosure depth:** summary inline vs. progressive disclosure popover.
   - **Copy register:** verb-first terse label vs. explanatory helper line.
2. **Expose a fast toggle (`data-variant="A"|"B"`).** Let the user flip in place without scrolling so visual differences pop immediately (eliminating layout shift and honouring Hick's law and recognition over recall).
3. **Ask one question:** *"Which feels closer — A or B?"* (and invite a pin if one spot pulls their eye).
4. **Lock the winner and test the next axis.** Two or three single-axis binary rounds converge faster and with less cognitive load than open-ended feedback, and produce exact token decisions ready for Rust.
