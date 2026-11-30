# Loom phase 4: design critique fixes (R1-R6)

The working design for phase 4. Part 1 is where the brief and the critique live and which rules
bind. Part 2 is how the work is organised. Part 3 is the design each milestone is built to, with
the decisions the brief left open already taken. Part 4 is the definition of done every
milestone shares. If something here turns out to be wrong once you are in the code, say so in
your report with the reason and what you did instead; do not quietly build something else.

## Part 1. Sources and standing rules

- The brief: `~/loom-briefs/BUILD-BRIEF-PHASE4.md`. The critique it answers:
  `~/loom-briefs/design-critique.md` (the evidence behind every item: which screenshot, which
  source line). Read both before touching code. Derek's instruction is that **every finding is
  addressed**; nothing in the critique is optional.
- All Phase 1-3 decisions in `STATUS.md` stand, except where the brief supersedes one. The
  supersessions are listed with each milestone below and logged as numbered decisions in
  `STATUS.md` ("Phase 4: decisions").
- **No ASCII or text glyphs as visuals anywhere** (`scripts/check_no_glyph_visuals.py`). The
  dither field is the state language; an indeterminate visual is always paired with words.
- Process spawns stay behind the spawn lock (`loom_engine::proc::spawn_locked`). Dispatch
  idempotency, persist-first and no auto-replay are load-bearing: phase 4 is a UI phase and
  touches none of them. The 2-worker ceiling (4 during a fan-out) is unchanged.
- Motion tokens in `theme.rs` are settled (graded A- by the critique). Do not retune them. The
  only token change in this phase is `MATERIALIZE` (R4.16).
- **Limit flows are verified against the fake CLI only.** Never run a real CLI to provoke a
  limit. Workers do not run real-CLI checks at all (`LOOM_REAL` stays unset; never invoke
  `claude` or `pi` from a shell).
- **The 272-check PASS baseline must not drop.** Where the brief changes a surface that an
  earlier check describes (a key that no longer exists, a hint line that is deleted, a state
  that is renamed), the earlier check keeps its id and is re-pointed at the new truth: its
  test or key list is updated so it still proves what it was there to prove. Never delete an
  earlier check, never weaken one to make it pass, and say in your report which ones you
  re-pointed and why.

## Part 2. How the work is organised

Fable orchestrates (scope, this document, the verify harness, review of every diff and render,
integration, tags, `STATUS.md`, the report, the windowed screenshots). Each milestone is
implemented by an Opus worker thread. Milestones run **one at a time, in order, in the one
worktree** `~/Developer/Worktrees/loom/phase4-polish` on branch `phase4/polish`: R1-R6 all edit
the same view files (`view/thread.rs`, `view/conversation.rs`, `theme.rs`, the scenes), so
lanes would buy merge conflicts, not time.

A worker:

- works only in that worktree, on `phase4/polish`; never touches `main`, never merges, never
  tags (Fable tags `r1`…`r6` after the milestone verify run), never pushes;
- sources the toolchain with `. scripts/env.sh` (the worktree's own build folder is named in
  `.loom-target`; nothing else may use it while a worker builds);
- commits its work in a small number of commits with plain messages, ending each with the
  trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`;
- does not edit `STATUS.md`, `REPORT.md` or `evidence/` (the harness and Fable write those),
  except that renders it wants reviewed go under `evidence/phase4/scenes/` through
  `scripts/scene_assert.py`;
- ends with a report: what changed per brief item, each decision it took, each earlier check
  it re-pointed, the output of its milestone's checks, and anything it could not do with the
  reason.

### The harness (already in place)

- `scripts/verify.py`: milestones `R1..R6` are 21..26; `scripts/verify.sh r3` runs everything
  up to R3. Each milestone's checks go directly above its `# ---- R<n> … : end ----` line in
  `CHECKS`, new scenes above its `# ---- R<n> scenes: end ----` line in `SCENE_KEYS`. Features
  are `V1`…`V6` (one per milestone).
- `LOOM_ONLY='^R1\.' scripts/verify.sh r1` runs only matching checks (it writes no
  `verify.json`); use it while iterating.
- `scripts/scene_assert.py SCENE [--size WxH] [--name NAME] ASSERTION…` renders a fixture scene
  in light and dark into `evidence/phase4/scenes/` and asserts on its element tree: `has:`,
  `absent:`, `count:KEY=N`, `text:KEY~WORDS`, `says:WORDS=N` (the words are on screen exactly N
  times), `help:KEY` (every match has a tooltip), `inside:KEY<OUTER`, and `expr:` for anything
  else. Use it as a `cmd` check for acceptance a key list cannot state. What the JSON tree
  does not carry (whether a text was cut, for one) is asserted in a Rust driven test through
  the headless runtime, as the phase 2 and 3 UI tests do.
- Fixture scenes are in `crates/loom-app/src/scenes.rs` and `scenes/`. New phase 4 scenes go
  in `crates/loom-app/src/scenes/phase4.rs` (create it in R1; later milestones add to it).
  Driven UI tests go in `crates/loom-app/tests/ui_phase4.rs`; pure logic gets unit tests next
  to the code.
- Every new or changed key is recorded in `docs/keys.md` (a "Phase 4" block of rows; remove
  keys that no longer exist from the old rows).

## Part 3. The design

Item numbers are the brief's. "Check" lines name what must be machine-checked; the worker
chooses the check ids (`R<n>.<slug>`) and adds a scene check for every new scene.

### R1. Truth on the surface

**1. One live permission card.** A thread's request has one home: the thread panel
(`view/thread.rs::permission`). `view/conversation.rs::approvals` stops building cards: for each
open request it draws one **mirror line**, "Bash wants permission in <thread title>: waiting on
your answer in the thread", in the warning tone, with no Allow or Deny. The line is one
pressable row that opens that thread (navigation, not a decision), so the answer is one click
away. The same holds for anything else a thread asks that carries live controls (audit for
question cards: a thread's question is answered in the thread; the conversation mirrors it as
"<thread> has a question: waiting on your answer in the thread"). The mirror and the card are
both derived from the same `TranscriptItem` (same request id, same status), never from a copy.

The one live card should also look like the most consequential thing on screen (critique §3.3,
"one grey weight"): different in kind, not a warmer grey. Give it a solid warning rule on its
leading edge and the raised surface, in both themes, and keep the mirror line visibly lighter
than the card.

Supersedes Phase 2's "approvals above the composer, answerable in place" (P1). Keys:
`cperm:<req>:*` and `approval:<req>` go; `approvals` stays as the mirror list; new
`mirror:<req>`. Re-point the P1 scene keys (`strip-waiting`) and the P1/M3 driven tests that
pressed `cperm:` buttons: they answer in the thread and assert the mirror line disappears in
the same update.
Check: a scene with a pending permission and the thread open: `perm:req-1:allow` count 1,
`cperm:*` absent, mirror text present, "Allow once" on screen once; a driven test that the
mirror and the card track one request (answer in the thread: both close; a second request:
both appear).

**2. Compare honesty and shape** (`view/fanout.rs`). The card already predicts refusal
(`compare-card:<tid>:merge-note`). Make the prediction one function returning `Option<reason>`
(uncommitted changes; blocking todos; the attempt is still working; anything else the merge
guard refuses that the card can know) and drive both the note and the button from it: when it
is `Some`, "Pick as winner" is disabled and the reason sits directly above it in the same
visual group, in the button's row group, worded as the cause ("Uncommitted changes: the merge
would refuse", "Still working", "2 blocking todos unchecked"). Never an enabled button under a
line that says it will fail.

Cards size to their content (no full-height stretch; the row of cards aligns to the top; a
card's height is at most about 1.4 times its content). Each card gains a one-line diff summary
under the stat line: "<n> files changed · mostly <top file by lines changed>" (plus "+a −b" for
that file when the data has it), so Open diff deepens rather than gates.
Check: the 3-attempt compare scene (one refusal-predicted, one working): disabled state and
reason asserted by key; a tree assertion that no card is taller than 1.4x the extent of its
children; the summary line present per card. A driven test that an enabled Pick is only ever
shown when the prediction is `None`.

**3. Strip overflow** (`strip.rs` decides, `view/strip.rs` draws). The model gains a pure
fitting step: segments are ordered by priority (waiting on you; parked; working, with a stall
first and fresh notes such as finished / resumed / handed off counted here; coordinator;
queued), each has a measured width, and `fit(segments, budget)` keeps whole segments in
priority order until the next would not fit, then replaces everything dropped with one summary
segment, "+2 more" (pressable: opens the Overview). The strip draws segments in that same
priority order, so what drops is always the tail. The waiting segment never drops. A single
segment that cannot fit alone end-truncates its thread title (R2's component), never its verb.
The right-edge fade mask stays as the last resort, and nothing may be cut by it in a fitted
strip. Measure with Rune's text measurement or the laid-out rects from the previous frame; a
character-count estimate is acceptable only with a safety margin and the fade behind it.

Critique §1 row 7 (the strip's dither field reads as a QR code at 48 px) has no ladder item of
its own; it is addressed here: at strip size the field draws coarser cells (density blocks
large enough that density, not texture, is what reads). The dither language, its modes and its
motion are unchanged; only the cell size at strip scale. Show before/after crops in the report.
Check: unit tests of `fit` (order, never drops waiting, summary count, exact-fit edge); a scene
with 5+ simultaneous segments at 1280 and the same scene at `--size 900x600`: every
`strip-chip:*`/`strip-more` element lies inside `strip-line`, "+N more" present at 900, and a
driven test that no strip text is cut at either width.

Windowed (Fable): pending permission with buttons in one place; 3-attempt compare; strip at
standard width with 4+ segments; strip at ~900 px.

### R2. Text integrity (one truncation system)

**4. One component**, `crates/loom-app/src/trunc.rs`, with exactly three modes:

- `middle`: values that differ at the end (branch names, session ids, paths). Kit middle
  truncation, full value as tooltip.
- `end`: previews (thread subtitles, prompt descriptions, queued-message text, checkpoint
  summaries). One line by default, `lines(n)` for a short clamp; the full value is reachable
  by tooltip (`.help`) or by opening the item.
- `wrap`: identity text in its own detail surface. Wraps to two lines (thread title in the
  thread header, project goal in the sidebar); past two lines it ends with an ellipsis and
  carries the full text as tooltip.

Every text cut in `crates/loom-app/src` goes through it. A lint, `scripts/check_truncation.py`
(a `cmd` check), fails on `.truncate()`, `.truncate_middle()`, `.truncate_head()`,
`.truncate_fade()`, `.max_lines(` or `model::clip(` anywhere in the app crate outside
`trunc.rs`. Hard character clipping of display strings (`clip(&t.title, 36)` in the strip and
sidebar) is a fourth truncation style and goes too: pass the full string and let the component
cut it to the space there is. (`clip` stays in loom-core for prompt assembly.)

Found while reviewing R1, all R2's to fix through the component: the strip clips thread
titles at 36 characters in the model (`clip(&t.title, 36)`, also inside whole sentences) and
its squeezed segments call `.truncate()` directly; compare cards cut branches and file names
with `.truncate_head()`; the Overview's thread rows end-truncate branches (they differ at the
end: middle); the toolbar's project title is cut with no tooltip at narrow widths; the
conversation's system lines ("Saved to memory: …") do not wrap and run past the pane edge at
900 px.

**5. Paths relative to the project root.** One pure function (`trunc::display_path` or beside
it) takes a path or a tool-detail string and the project's roots (its repositories and the
thread's worktree) and returns the path relative to the root that contains it; outside every
root it abbreviates the home directory to `~`. Used by tool rows, the import list and context
chips. Absolute paths appear only in the import list's folder-difference warning,
middle-truncated.

**6. Thread header meta**: the title (wrap mode), then "t-0002 · opus · <branch>" where the id
and model never shrink and the branch is middle-truncated. The repository name is dropped (the
project establishes it). A thread without a worktree says "no worktree"; a research thread
"research".

**7. Context chips** in the New project dialog: a max width, middle truncation, and a remove
control that never shrinks or clips.

**8. Counts and plurals.** One helper (`plural(n, "thread")` and friends) used by every counted
phrase; generated tests render group headers, strip segments, the coordinator's "waiting on n
threads", waiting counts and the checkpoint "files changed" pill at 0, 1, 2 and 100+. A group
header's count is a separate element from its label, and the header's accessible label reads
as words ("Waiting on you, 2 threads"). Fix whatever the tests expose.

Check: a `long-values` fixture scene (a 90-character thread title, a deep path in a tool row,
a 60-character branch, a long goal, a long prompt description, long context chips in a second
scene `long-values-dialog`) rendered light and dark; a driven test per mode (middle keeps head
and tail; end has the full text in its tooltip; wrap occupies two lines); the lint; the count
tests.

### R3. Say it once

**9. The strip is the canonical activity surface.**
- Sidebar (`view/sidebar.rs`): a project row's second line is always the project's goal, wrap
  mode (two lines; rows get the height that needs, the same for every row; a project without a
  goal shows its open-thread count as now). It never shows live activity text, and the row's
  wordless dither mark goes with it (a dither field without words breaks the pairing rule).
  The attention dot (something waits on you) and the unread dot stay: they are navigation
  between projects, and the strip names what they are about. "Paused" stays visible as a
  status word on the row, not in place of the goal.
- Conversation (`view/conversation.rs`): no "Coordinator is thinking…" line and no dither
  field. While the coordinator works and nothing has streamed, the conversation shows nothing
  new; the composer shows Stop (R4.12) and the strip carries the sentence. Streamed reply text
  still renders live (`conv-stream` exists only while there is text).
- Thread panels keep their in-panel status (`thread-working`): the thread's home surface.

Supersedes Phase 2 decision 5 (the sidebar says what is busy). Check: in the thinking scene,
`says:Coordinator is thinking=1` and the only dither field outside a thread panel is
`strip-field`; a sidebar scene where a busy project shows its goal.

**10. Conversation thread cards are dispatch records** (`thread_card`): icon, title, thread id,
and one line of what was asked (the thread's first request, end mode). No state pill, no branch
line. Still one press to open the thread. Live state is in the rail only. Fan-out cards and
suggestion cards are not dispatch records and keep their controls; if a fan-out card repeats
per-attempt live state that the rail shows, reduce it to the record plus Compare.
Check: scene assertion that `thread-card:<tid>` contains no state label while `thread:<tid>`
in the rail does.

**11. Handoff packet card**: titled "Handoff packet", subline "From claude to pi · written by
pi (haiku), one call, no tools" (assembled from the event's own fields; when the summary was
assembled from the record instead, the subline says that). The "Continued as a new thread"
variant keeps its own honest wording in the same two-line shape.

Windowed (Fable): the thinking state with the sentence in one place.

### R4. Interaction rules

**12. One Enter rule per composer, carried by the button.** `compose.rs` stops producing hint
paragraphs and instead returns, for each composer and state, the send control's label and its
tooltip. Both `composer-hint` and `thread-composer-hint` are deleted.

| Composer | State | Button | Tooltip |
|---|---|---|---|
| Coordinator | idle | Send | "Enter sends · Shift+Enter adds a line" |
| Coordinator | mid-turn | Queue | "Enter queues this behind the coordinator's turn · Cmd+Enter stops the turn and sends" |
| Thread | idle | Send | "Enter sends to this thread · Shift+Enter adds a line" |
| Thread | mid-turn, provider steers | Steer | "Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for after" |
| Thread | mid-turn, provider cannot steer | Queue | says so, as now |
| either | paused / archived / read-only | disabled, label unchanged | the reason (the placeholder already says it) |

The send control becomes a labelled button (word plus the send icon). The label depends only
on the composer's state, never on whether text is typed. While the coordinator is mid-turn the
Stop control sits beside it (icon button with a tooltip), so Stop and Queue are both visible.
What a read-only imported thread says under its composer moves into the read-only composer
card itself. No state changes what Enter does without the button saying so: a unit test walks
every state and asserts label and `SendMode` agree.
Re-point the P3 checks that tested the hint lines at the labels and tooltips.

**13. Checkpoints** (`view/thread.rs::checkpoints`): one "Revert" button per checkpoint
(`checkpoint:<id>:revert`), opening a kit `Menu` anchored to it with "Revert files", "Revert
chat", "Revert both" (`checkpoint:<id>:files|chat|both`; "Revert both" in the warning colour;
an option that cannot apply is disabled with its reason). The menu uses the kit overlay motion
(the `POPOVER` token) and opens from its trigger. The Start checkpoint has no revert control.
The outside-changes banner is one sentence plus the action, "Files changed outside this thread
since its last turn. Commit or move them, then revert.", with the hub's full explanation and
the file names behind an expandable "Details" line.
Check: scene `thread-checkpoints` with 4 checkpoints: exactly 4 `checkpoint:*:revert` (the
fixture has no Start row among the 4, plus a Start row with none), and a second scene with
the menu open showing the three options; the existing revert driven tests re-pointed through
the menu.

**14. Tooltips.** Rune has them (`El::help`, `Button::help`, `IconButton::help`, look and timing
through `Cx::help_look` / `HelpLook`). Set one house look once in `view::view` (`HelpLook`
from the theme: layer fill, small type, `POPOVER` fade with the entrance scale, a short delay,
instant on the next hover while one is showing). Every icon-only control gets its label as a
tooltip through one constructor, `theme::icon_button(k, icon, label)`, which sets both the
accessible label and the tooltip; a lint (`scripts/check_tooltips.py`) fails on a bare
`IconButton::new(` outside it. Custom icon-only pressables (strip field, dots, avatar picker
tiles) get `.help` directly. Deliver the inventory as a table in your report (control, key,
label): Fable copies it into `STATUS.md`.
Check: the lint; `help:` assertions over the main scenes for every icon-only key.

**15. Prompt picker anchors to the composer** (`view/prompts.rs`): opened by the library
button it is anchored to the edge of the composer that summoned it (`.anchored(…)`), directly
above it, and enters with the house appear motion scaling from that edge. Opened from the
keyboard it is anchored the same way and appears instantly (settled Phase 3 behaviour).
Check: tree assertion that the picker's bottom edge meets the summoning composer's top edge
(within the gap) and shares its horizontal extent, for both composers.

**16. `MATERIALIZE` is 0.5 s** (the ease stays). Update the token test.

Windowed (Fable): both composers idle and mid-turn; the checkpoints tab and its open menu; one
visible tooltip.

### R5. Language, settings, icons, light

**17. State taxonomy.** The engine's `ThreadState` and what is on disk do not change. One
mapping in `loom-core` (`model.rs`: `DisplayState` and `ThreadMeta::display_state()`), used by
the app and by the coordinator's prompt, gives the seven user-facing states:

| Display state | From | Dot |
|---|---|---|
| Waiting on you | `WaitingOnYou` without a limit park | warning |
| Ready for review | `ReadyForReview` | success |
| Parked on limit | `WaitingOnYou` with a limit park (auto or manual) | neutral (warning when resume is manual) |
| Working | `Working` | accent |
| Queued | `Queued` | neutral |
| Merging | `Landing` | accent |
| Done | `Idle`, `Resolved` | neutral |

Four dot colours in all (accent, warning, success, neutral). `theme::state_color` takes the
display state and is the only place a state gets a colour. The Overview rail groups by display
state, in the order of the table, empty groups hidden; group keys become
`group:<display_state>` (`waiting_on_you`, `ready_for_review`, `parked_on_limit`, `working`,
`queued`, `merging`, `done`). A resolved thread still offers Reopen and an idle one still takes
a message; both read "Done". The coordinator's prompt-facing state names (its thread table and
any prose about states) use the same seven names; envelope actions and stored values keep
their identifiers. This supersedes Phase 2's "a parked thread stays in the Waiting on you
group": it gets its own group. Counting rules elsewhere (strip, Dock, sidebar dot) are
unchanged.
Check: a `cmd` check that no string literal in `crates/loom-app/src` or the prompt text
contains the words Landing or Idle as a state name; unit tests of the mapping; the Overview
scene with the reduced set; the prompt tests updated.

**18. Settings: one save model** (`view/settings.rs`). Everything applies immediately. Text
fields (name, goal, instructions, environment, setup command, memory edits) commit on blur and
on Enter (Cmd+Enter in multi-line fields) and show a brief inline "Saved" beside the field;
pickers and switches already apply at once and get the same confirmation. Every floating or
per-section Save and Discard button is deleted (Escape in a field restores the last saved
value). Copy is rewritten in the user's terms: each setting says what the user decides. The
Coordinator Provider description in particular says what choosing each provider means for the
user, not how the reply is parsed.
Check: scene `settings-general` without any save key and with the new copy; a driven test:
edit name, blur, the hub has it and "Saved" shows; Escape restores.

**19. Icons** (`icons.rs`, `loom-core/src/icons.rs`). The four dither tiles are redesigned to
differ in structure and density range at 24 px (for example: a sparse diagonal, a dense
gradient, a ring, a coarse check), not in pattern phase. A unit test renders each tile at
sidebar size to a coverage grid and requires every pair to differ by a stated margin. If two
still read the same in the 24 px render, ship fewer tiles (existing projects on a removed id
fall back to the default, as an unknown id already does). The six letter-mark colours keep
their hues with chroma pulled toward the app's accent family (state the oklch values).
Supersedes the Phase 3 tile designs. Check: the pairwise test; scene `sidebar-icons` at
sidebar size, light and dark.

**20. Light theme pass** (`theme.rs::kit`). Measured, not eyeballed: a unit test computes, for
light and for dark, the contrast of base, muted and faint text on the page and on a card, the
lightness step between page / sidebar / card / raised layers, and the contrast of a card
border against its surround; light must be at least equal to dark on each (and faint text at
least dark's effective contrast). Adjust the light palette (and only light) until it holds.
Check: that test; the standard scene set rendered light and dark (the scene checks already do
both; Fable builds the side-by-side sheet for the report).

**21. Merge-refused banner** (`view/review.rs`): spans the content width; every todo row has
the same shape (text, then `file:line` and thread id when it has them, otherwise the words "no
file reference" in the same slot); checkboxes meet the kit's standard control hit size.
Check: tree assertion on banner width against the content column and on each checkbox's rect.

### R6. Space and navigation

**22. Thread panel width.** At the standard window (1280 wide) the inspector opens wide enough
for about 45 characters of body text per line and has that as its minimum; when space is
tight the coordinator pane yields first (down to its own minimum) before the thread panel
does. Inline code never splits: thread prose stops using break-anywhere wrapping for ordinary
text, and a code span wraps whole to the next line (a single token longer than the line may
still break, and only then).
Check: a driven test measuring characters per line of a known paragraph in `thread-open` at
1280x800; a scene with an inline code span near the line end asserting its rect is on one
line.

Found while reviewing R1 (the 900x600 renders in `evidence/phase4/scenes/strip-crowded-900x600-*`):
at the minimum window width the coordinator composer's action row pushes its last control past
the composer's border. Whatever the panes yield to each other, nothing may overflow its own
container at 900x560 (the app's minimum size); add that as a tree assertion.

**23. Empty rail collapses.** A project with no threads opens with the right rail hidden and
the conversation using the width. The toolbar toggle still opens it (Context and Scheduled
live there). It opens by itself when the project's first thread is created, unless the user
has closed it by hand in this session.
Check: a driven test (fresh project: hidden; first thread: shown) and a scene.

**24. Consistent chrome.** Compare, Review and Settings keep the standard titlebar row (the
same toolbar arrangement as the main screen, traffic-light inset untouched, no control in the
traffic-light row). Back and the surface's title sit in a content header row below it, the
same component on all three. Escape still goes back.
Check: tree assertion on all three scenes that `*-back` is below the titlebar inset and that
the titlebar row's element set matches the main screen's.

Windowed (Fable): a fresh project using the reclaimed width.

## Part 4. Done, for every milestone

1. Every item of the milestone is built as designed above, or the report says what was built
   instead and why.
2. `cargo build --workspace` has no warnings from the phase's changes; `cargo test` for the
   crates touched passes; `python3 scripts/check_no_glyph_visuals.py` passes.
3. The milestone's checks are in `scripts/verify.py` above its "end" line, each PASS under
   `LOOM_ONLY='^R<n>\.' scripts/verify.sh r<n>`; and `scripts/verify.sh r<n>` as a whole shows
   FAIL 0 with no earlier check removed.
4. Every changed surface has a light and a dark render under `evidence/phase4/scenes/` (through
   `scene_assert.py`) or in the milestone's scene checks, and you have opened each PNG and
   looked at it: no clipped text, no overlap, the acceptance in the brief visibly met.
5. `docs/keys.md` matches the keys that exist.
6. Work is committed on `phase4/polish`; the tree is clean; the report is written.
