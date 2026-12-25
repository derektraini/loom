# Rune API cheat sheet (rev 58a7e243)

Source-verified against `rune-src/crates/{rune,rune-kit,rune-notify,rune-edit,rune-core}/src`.
Signatures are copied from source. Builder methods written `name(args)` take `mut self` and return
`Self` unless a return type is shown. `UNVERIFIED` = not read in source. Where README and source
differ, the source is given and the difference noted.

Imports used below:

```rust
use rune::{App, AppSpec, Chrome, Cx, El, Env, Key, KeyEvent, Mods, TextEdit, Tx, Waker,
           GrowthSpec, ScrollSpec, Icon, Color, oklch, col, row, el, text, text_input, memo, spacer};
use rune_kit::{Kit, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, glyphs};
use rune_kit::shell::{self, SplitView, PaneState, Sidebar, SidebarRow, RowStatus, Toolbar, Page};
```

---

## 1. App wiring

### `AppSpec<S>` (`rune/src/tooling.rs`), all fields public

```rust
pub struct AppSpec<S: 'static> {
    pub title: &'static str,
    pub size: (f32, f32),
    pub min_size: Option<(f32, f32)>,            // None: 420×400
    pub init: fn() -> S,
    pub view: fn(&S, &mut Cx<S>) -> El,
    pub scenes: &'static [(&'static str, fn(&mut S))],
    pub fonts: &'static [&'static [u8]],          // empty keeps built-in Inter
    pub families: (&'static str, &'static str),   // default ("Inter", "ui-monospace")
    pub setup: Option<fn(&mut S, Waker)>,
    pub poll: Option<fn(&mut S, f64, &mut Tx) -> bool>,
    pub on_key: Option<fn(&mut S, &KeyEvent, &mut Tx) -> bool>,
}
pub fn new(title: &'static str, size: (f32, f32), init: fn() -> S, view: fn(&S, &mut Cx<S>) -> El) -> Self
```

All of `init`/`view`/`setup`/`poll`/`on_key`/scene fns are **`fn` pointers**, not closures (no
captures). Capture startup data with `App::init(closure)` instead.

```rust
fn main() {
    let chrome = Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true };
    rune::App::new(AppSpec { on_key: Some(on_key), ..AppSpec::new("Shell", (1040.0, 640.0), init, view) })
        .chrome(chrome)
        .run();
}
```

- `pub fn run<S: 'static>(spec: AppSpec<S>)` is exactly `App::new(spec).run()`.
- `App::run(self)`. `App::try_run(self) -> Result<(), String>`.

### `App<S>` builder (all `mut self -> Self`)

```rust
pub fn new(spec: AppSpec<S>) -> Self
pub fn init(f: impl FnOnce() -> S + 'static)            // replaces AppSpec::init; may capture
pub fn args(argv: impl IntoIterator<Item = String>)     // Rune flags from argv (no program name)
pub fn handle(&self) -> AppHandle<S>                    // for other threads; usable before run()
pub fn chrome(chrome: Chrome)
pub fn titlebar(titlebar: Titlebar)
pub fn window_options(options: WindowOptions)           // fields incl. min_size, max_size, resizable, borderless, visible, position, transparent, always_on_top
pub fn color_scheme(scheme: ColorScheme)                // ColorScheme::{System (default), Light, Dark}
pub fn keep_running()                                   // closing the window keeps the app + event loop
pub fn windowless()                                     // start without a window; implies keep_running
pub fn modifier_keys()                                  // deliver Key::Modifier{..} presses
pub fn media_keys()
pub fn tab_visits_controls(on: bool)
pub fn standard_menus()                                 // macOS: standard menu items
pub fn accessory()                                      // macOS menu-bar app, no Dock icon
pub fn menu_item(item: MenuItem<S>)                     // rune::MenuItem (native menu), impl App (native_menu/mod.rs:446)
pub fn maximized(maximized: bool) / full_screen(full_screen: bool) / open_inactive()
pub fn playground(playground: Playground<S>)
pub fn settle_ready(timeout: Duration, ready: impl FnMut(&S) -> bool + 'static)
// hooks — note fn pointers vs closures
pub fn on_ready(f: impl FnMut(&WindowHandle) + 'static)       // first frame drawn; start slow work here
pub fn on_window(f: impl FnMut(&WindowHandle) + 'static)
pub fn on_close_request(f: fn(&mut S, &mut Tx) -> CloseResponse) // CloseResponse::{Close, Defer}
pub fn on_quit_request(f: fn(&mut S, &mut Tx) -> QuitResponse)   // macOS; QuitResponse::{Quit, Defer}
pub fn on_close(f: fn(&mut S, &mut Tx))
pub fn on_quit(f: fn(&mut S, &mut Tx))
pub fn on_focus(f: fn(&mut S, bool, &mut Tx))
pub fn on_visibility(f: fn(&mut S, bool, &mut Tx))
pub fn on_modifiers(f: fn(&mut S, Mods, &mut Tx))
pub fn on_rest(f: fn(&mut S, &mut Tx) -> bool)
pub fn on_reopen(f: fn(&mut S, bool, &mut Tx) -> bool)          // macOS Dock click
pub fn on_open_url(f: fn(&mut S, &str, &mut Tx))                // macOS
pub fn on_open_files(f: fn(&mut S, &[std::path::PathBuf], &mut Tx)) // macOS
pub fn on_popup_menu(f: fn(&mut S, PopupMenuRequest, &mut Tx))  // fallback where no native popups
pub fn on_field_menu(f: fn(&mut S, FieldMenuRequest, &mut Tx))
```

There is no `App::min_size` or `App::menus`: use `AppSpec::min_size` / `WindowOptions::min_size`,
and `App::menu_item` + `AppHandle::set_menu`.

Native menu (`rune::MenuItem<S>`):

```rust
MenuItem::new(title: impl Into<String>, action: fn(&mut S, &mut Tx)) -> Self
MenuItem::with_action(title, action: impl Fn(&mut S, &mut Tx) + Send + Sync + 'static) -> Self
MenuItem::submenu(title, items: impl IntoIterator<Item = MenuItem<S>>) -> Self
MenuItem::about(title, action: fn(&mut S, &mut Tx)) -> Self;  MenuItem::separator() -> Self
.id(id) .menu(title /*top-level menu name*/) .dock() .after(anchor) .key_equivalent(Shortcut)
.keys_first() .enabled(bool) .checked(bool)
pub fn set_menu(&self, items: impl IntoIterator<Item = MenuItem<S>>) -> Result<(), MenuError>  // impl AppHandle; replaces all custom items
```

### `Chrome`

```rust
pub struct Chrome { pub full_size_content: bool, pub traffic_lights: Option<(f32, f32)>, pub drag_regions: bool }
pub const DEFAULT: Chrome = Chrome { full_size_content: true, traffic_lights: None, drag_regions: false };
pub fn titlebar_inset(&self) -> f32      // what Cx::titlebar_inset reports headless
```

With `drag_regions: true` only elements marked `.window_drag()` move the window
(`.no_window_drag()` carves controls out).

### `AppHandle<S>` (Clone-able, any thread)

```rust
pub fn update(&self, f: impl FnOnce(&mut S, &mut Tx) + Send + 'static)          // runs on UI thread, in call order, even with no window
pub fn update_if(&self, f: impl FnOnce(&mut S, &mut Tx) -> bool + Send + 'static) // return whether view-visible state changed
pub fn wake(&self)  pub fn open(&self)  pub fn show(&self)  pub fn hide(&self)  pub fn focus(&self)
pub fn close(&self)  pub fn minimize(&self)  pub fn quit(&self)  pub fn relaunch(&self)
pub fn activate(&self, token: impl Into<String>)
pub fn set_color_scheme(&self, scheme: ColorScheme)
pub fn is_visible(&self) -> bool
```

```rust
let app = rune::App::new(spec).keep_running();
let handle = app.handle();
std::thread::spawn(move || loop {
    std::thread::sleep(std::time::Duration::from_secs(1));
    handle.update(|s, _| s.ticks += 1);
});
app.run();
```

### `Waker`, `setup`, `poll`

```rust
pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;   // rune-core/src/lib.rs
```

There is **no method**: a background thread wakes the UI by *calling* it: `waker()`.

```rust
spec.setup = Some(|s: &mut State, waker| s.rx_waker = Some(waker));   // called once, before first frame
spec.poll  = Some(|s: &mut State, _clock: f64, tx: &mut Tx| {
    let mut changed = false;
    while let Ok(msg) = s.rx.try_recv() { s.apply(msg); changed = true; }
    changed          // true => view re-runs; false => nothing redraws
});
// worker: tx.send(msg).ok(); waker();
```

`poll` contract (doc on `AppSpec::poll`): called at the start of every frame with seconds since
start (virtual when headless). After queued input/handlers run, if a non-`live_only` handler ran,
`poll` runs again at the same clock before the view commits (up to 4 follow-up rounds). Idle and
animation-only frames run no extra poll. Return `true` only when state the view reads changed.
`false` leaves the last frame as is. `Tx::request_poll()` asks for another poll.
`Tx::wake_after(Duration)` / `Tx::wake_at(due_secs)` wake `poll` later (timers).

Headless: `App::headless_runtime` gives `setup` a **no-op waker** (`Arc::new(|| {})`), so a
worker's `waker()` does nothing. `rt.frame(dt)` itself calls `poll`, so a test drains background
data by calling `rt.frame(..)` (or injects it with `rt.update(..)`). CLI headless runs
(`--snap`, `--script`…) use a real internal wake. `rune::Latest<T>` (`set_waker(waker)`,
`request(key, closure)`, `take()`) is the built-in "latest result from a worker" helper
(`examples/fetch`). Details UNVERIFIED.

### Args, scenes, headless detection

```rust
pub fn extra_args() -> &'static [String]            // args Rune didn't recognise; callable before run()
pub fn is_headless() -> bool                         // rune::is_headless
pub fn rune::tooling::headless_run() -> Option<&'static HeadlessRun>   // None in a window
// HeadlessRun: script() -> Option<&Path>, events() -> &[TimedEvent], marks(), mark(name) -> Option<f64>,
//   scale() -> f32, fps() -> f64, size() -> (f32, f32), start() -> f64, frames() -> usize, end() -> f64
pub fn scene_clock() -> SceneClock                   // { now: f64, dt: f64 }
```

Scenes: `scenes: &[("empty", |s: &mut State| s.messages.clear())]`. `--scene NAME` builds the
state with `App::init`'s closure if set, else `AppSpec::init`, **then** applies the scene fn to it
(`App::into_parts` → `with_scene(&spec, init(), scene)`). `App::headless_runtime` passes no scene.
`on_ready` is skipped in headless CLI runs unless `--realtime`. `headless_runtime` never runs it.

---

## 2. Elements (`El`)

### Constructors (free fns in `rune`)

```rust
pub fn el() -> El        pub fn row() -> El        pub fn col() -> El        pub fn spacer() -> El
pub fn text(content: impl Into<String>) -> El
pub fn rich(content: impl Into<String>, spans: Vec<Span>) -> El
pub fn icon(i: &'static Icon, size: f32) -> El
pub fn hairline(c: Color) -> El        pub fn rule(width: f32, c: Color) -> El
pub fn canvas(shape: Shape) -> El
pub fn canvas_with(build: impl Fn([f32; 2], f32) -> Shape + 'static) -> El
pub fn text_input(edit: &TextEdit, style: TextStyle) -> El
pub fn auto_grow(field: El, min_lines: usize, max_lines: usize) -> El
pub fn memo(id: impl Into<String>, version: impl Hash, build: impl FnOnce() -> El) -> El
```

`memo`: everything the closure reads that can change must be in `version`.

### Children & identity

```rust
key(key: impl Into<String>)                    // unique among siblings; dup => renamed key#dup1 + warning
child(child: El)
children(children: impl IntoIterator<Item = El>)   // Option<El> works: .children(cond.then(|| el()))
push_child(&mut self, child: El) -> &mut Self
extend_children(&mut self, children: impl IntoIterator<Item = El>) -> &mut Self
```

No `child_if` exists. Conditional: `.children(opt_el)` or build with `let mut e = col(); if x { e = e.child(..) }`.
Most builders also have in-place `set_*(&mut self, ..) -> &mut Self` twins (`set_w`, `set_padding`…).

### Sizing & layout

```rust
w(w: f32) h(h: f32) size(w: f32, h: f32) w_full() h_full() w_frac(f: f32) h_frac(f: f32) w_fit() h_fit()
min_w(w) max_w(w) min_h(h) max_h(h) aspect_ratio(ratio: f32) aspect_fit(ratio: f32)
grow(g: f32)            // flex: g 1 0 (basis 0!)
shrink()                // flex-shrink: 1 and lowers automatic min-width
padding(p) px(p) py(p) pt(p) pb(p) pl(p) pr(p)      mx(m) my(m) mt(m) mb(m) ml(m) mr(m)
gap(g: f32) gaps(row: f32, column: f32) flex_wrap()
center()                // both axes
center_y()              // "Centre children on the cross axis"
items_start() items_end() items_center() items_stretch()
self_start() self_center() self_end() self_stretch() self_auto()
justify_start() justify_center() justify_end() justify_between() justify_around() justify_evenly()
equal_columns(n: usize) auto_fit_columns(min_width: f32) auto_fill_columns(min_width: f32) grid_cell(column: usize)
absolute(left: f32, top: f32)
pin(left: Option<f32>, top: Option<f32>, right: Option<f32>, bottom: Option<f32>)   // out of flow, pinned to edges
offset(x: f32, y: f32)  raise()  paint_order(order: i16)
sticky_top(inset: f32) sticky_bottom(inset: f32) sticky_left(inset: f32)
anchored(key: impl Into<String>, side: Side, align: Align, gap: f32)   // overlay beside a keyed element
```

Not present in source: `center_x`, `inset`, `overflow`, plain `clip()`. Use
`justify_center()`/`items_center()`, `pin(..)`, and the clip family below.

### Paint

```rust
fill(c: Color) radius(r: f32) corners(r: [f32; 4]) continuous_corners()
border(width: f32, c: Color) border_sides(widths: [f32; 4] /*top,right,bottom,left*/, c: Color) border_layout()
shadow(y: f32, blur: f32, color: Color) box_shadow(s: Shadow) outline(width: f32, offset: f32, color: Color)
gradient(top: Color, bottom: Color) linear_gradient(angle: f32, stops: impl AsRef<[(f32, Color)]>)
opacity(o: f32) layer_opacity(alpha: f32) dim(alpha: f32) blur(sigma: f32) scale(k: f32) rotate(radians: f32)
hover(c: Color) press(c: Color)              // overlays over the fill
hover_fill(c: Color) press_fill(c: Color)    // replacement fills
hover_border(c) press_border(c) press_scale(scale: f32) press_color(c: Color)
hover_group() group_opacity(rest: f32, hovered: f32) group_color(c: Color)   // reveal-on-row-hover
cursor(cursor: Cursor)                        // Cursor variants UNVERIFIED
clip_rounded(radius: f32) clip_corners(radii: [f32; 4]) clip_soft(fade: f32)
clip_fade(left: f32, top: f32, right: f32, bottom: f32)
window_drag() no_window_drag() inert() cache()
```

### Text styling

```rust
font(s: TextStyle) color(c: Color) align(a: Align) align_y(a: Align) text_case(case: TextCase)
wrap() nowrap() wrap_anywhere()
truncate() truncate_middle() truncate_head() truncate_fade() max_lines(lines: usize)
selectable(on: bool) selection_group(on: bool) selection_color(color: Color) selection_enabled(on: bool)
spans(spans: impl Into<Vec<Span>>) link(link: Link)
on_link<S: 'static>(f: impl Fn(&mut S, &str, &mut Tx) + 'static)
reveal(word_fade: f32)          // streaming word reveal
```

No `El::mono()`: use `.font(k.ty.mono)`. `text()` does not wrap unless `.wrap()` is set.
`.selection_group(true)` on a container makes the selectable texts inside one selection.

### Identity & accessibility

```rust
role(role: &'static str) label(label: impl Into<String>) description(text: impl Into<String>)
focusable(enabled: bool) tab_index(order: i32) focus_group() autofocus() no_focus_ring()
focus_ring(width: f32, offset: f32, color: Color)
checked(on: bool) expanded(open: bool) disabled(disabled: bool) busy(busy: bool) invalid(invalid: bool)
current(current: Current) level(level: u32) live_region(live: LiveRegion) a11y_hidden()
help(text: impl Into<String>) help_keys<K: Into<HelpKey>>(keys: impl IntoIterator<Item = K>) help_side(side: Side)
default_button() press_on_return()
```

No `El::selected`. `focus_selected(selected: bool)` exists (focus-group roving), semantics UNVERIFIED.

### Events (exact closure shapes)

```rust
on_press<M>(self, handler: impl IntoPressHandler<M>)   // Fn(&mut S), Fn(&mut S, &mut Tx), or Fn(&mut Tx)
on_background_press<S: 'static>(self, f: impl Fn(&mut S) + 'static)
on_double_press<S: 'static>(self, f: impl Fn(&mut S) + 'static)
on_double_press_tx<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
on_secondary_press<S: 'static>(f: impl Fn(&mut S, PointerPress, &mut Tx) + 'static)   // PointerPress { x, y }
on_hover<S: 'static>(f: impl Fn(&mut S) + 'static)                       // once on enter
on_hover_change<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
on_drag<S: 'static>(f: impl Fn(&mut S, &mut Drag, &mut Tx) + 'static)   // Drag { phase: Phase::{Down,Move,Up}, x, y, w, h, start_x, start_y, .. }
on_key<S: 'static>(f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static)          // focused element or inside; true consumes
on_key_preview<S: 'static>(f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static)  // capture phase, runs even with a field focused
on_focus_change<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
on_focus_within_change<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
on_paste<S: 'static>(f: impl Fn(&mut S, &str, &mut Tx) + 'static)                       // root, no field focused
on_layout<S: 'static>(f: impl Fn(&mut S, [f32; 4]) + 'static)                           // [x, y, w, h] window points
on_layout_tx<S: 'static>(f: impl Fn(&mut S, [f32; 4], &mut Tx) + 'static)
on_visible<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
on_mount<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
modal<S: 'static>(click_outside: bool, dismiss: impl Fn(&mut S) + 'static)              // focus trap + Escape
modal_tx<S: 'static>(click_outside: bool, dismiss: impl Fn(&mut S, &mut Tx) + 'static)
// file drops (el/drop.rs)
on_drop_files<S: 'static>(f: impl Fn(&mut S, &[std::path::PathBuf], &mut Tx) + 'static)
accepts_files(accepts: impl Fn(&std::path::Path) -> bool + 'static)
accepts_extensions(self, extensions: &[&str])
accepts_drag<S: 'static>(accepts: impl Fn(&S, &[std::path::PathBuf]) -> bool + 'static)
on_drop_hover<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
on_drop_hover_within<S: 'static>(f: impl Fn(&mut S, bool, &mut Tx) + 'static)     // passive, for window-wide drop highlight
on_drop_rejected<S: 'static>(f: impl Fn(&mut S, &[std::path::PathBuf], &mut Tx) + 'static)
```

```rust
// examples/drop-files
el().key("drop").on_drop_files(move |s: &mut State, files, _| dropped(s, key, files))
    .on_drop_hover(move |s: &mut State, over, _| s.over = over)
```

All handler closures are `'static`: clone ids into them (`let id = id.clone(); move |s: &mut App, _| ..`).
The state type `S` is inferred from the closure's first parameter, so annotate it (`|s: &mut App|`).

### Motion / presence (short)

`motion(s: Spring)` sets the spring for a subtree's layout/colour changes (inherited).
`Spring::new(0.3, 0.0)` is (duration, bounce) as used in `rune-kit/examples/shell.rs`. Elements animate
layout between commits by key. Presence: `transition(t: Transition)` is how an element enters/exits
when mounted/removed after the first frame, `child_exit(t: Transition)` overrides it for removed
children, `enter_delay(seconds: f32)` delays entrance, `matched(id)` is shared-element motion.
`Transition` constructors UNVERIFIED. Per-change control from handlers: `tx.instant()`,
`tx.animated()`, `tx.motion(spring: Spring)`, `tx.settle()`.

---

## 3. Scrolling & long lists

```rust
scroll(spec: ScrollSpec)     // vertical viewport over its children
scroll_x()  scroll_xy()
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollSpec { pub stick_bottom: bool }
pub const fn stick_bottom() -> Self      // ScrollSpec::stick_bottom() == ScrollSpec { stick_bottom: true }
```

`ScrollSpec` has **no other builder methods**. `stick_bottom` semantics (field doc): while scrolled to the bottom, growth keeps the bottom in
view. A new viewport opens at the bottom on its first frame. With a growth stack, room gained at the bottom (composer shrinking) is held under the last
row and closes on the stack's spring. Scrolling up un-sticks (follow resumes at bottom).

Viewport modifiers:

```rust
on_at_bottom<S: 'static>(self, f: impl Fn(&mut S, bool) + 'static)   // once after first layout, then on change only (within 1pt)
on_far_from_bottom<S: 'static>(self, min: f32, f: impl Fn(&mut S, bool) + 'static)
scroll_edge_fade(self, width: f32)  scroll_fade(fade: ScrollFade)  scroll_margin(pts: f32)
scroll_anchor()  no_scroll_anchor()  wheel_scrolls(key: impl Into<String>)
on_scroll_offset(f: impl Fn(ScrollPos) + 'static)
```

`Tx` scroll requests (key = viewport key or a key inside it):

```rust
pub fn scroll_into_view(&mut self, key: impl Into<String>)          // works for unrealized virtual rows
pub fn scroll_into_view_in(&mut self, scope: impl Into<String>, key: impl Into<String>)
pub fn scroll_center(&mut self, key: impl Into<String>)
pub fn scroll_to_bottom(&mut self, key: impl Into<String>)           // glide; pair with on_at_bottom for "jump to latest"
pub fn scroll_to_bottom_instant(&mut self, key: impl Into<String>)
pub fn scroll_to(&mut self, key: impl Into<String>, x: f32, y: f32)  // also scroll_to_instant / scroll_to_y / scroll_page(key, pages: i32)
pub fn stop_scroll(&mut self, key: impl Into<String>)
pub fn follow_edge(&mut self)   pub fn grow_visible_tail(&mut self, stack: impl Into<String>)
```

### Layout traps (doc on `El::scroll` + README "Three gotchas")

- A viewport needs a **bounded height**: fixed `.h(..)`, or `.grow(1.0)` inside a parent whose
  height is bounded (`.h_full()` chain from the root).
- `.grow(g)` is `flex: g 1 0`: in an auto-height column there is no free space, so a grown
  viewport collapses to 0 pt.
- Flex items default to min-content. Put **`.min_h(0.0)` on every flex column between the
  bounded ancestor and the viewport**, or it never scrolls.
- Debug builds warn once per call site when a viewport in a `.grow()` container is 0 pt tall.

```rust
col().w_full().h_full()                               // bounded root
    .child(header)
    .child(col().grow(1.0).min_h(0.0)                 // middle column
        .child(col().key("transcript").grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom())
            .child(rows)))
    .child(composer)
```

### Virtual lists

```rust
pub fn virtual_rows<S: 'static>(mut self, count: usize, estimated_row_height: f32,
    key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static) -> Self
virtualize(estimated_row_height: f32)          // eager keyed children of a growth stack
virtual_rows_version(version: impl std::hash::Hash)
virtual_rows_append_only()
virtual_overscan(overscan: f32, edge: f32)
on_visible_rows<S: 'static>(f: impl Fn(&mut S, std::ops::Range<usize>) -> bool + 'static)
growth(spec: GrowthSpec)                        // GrowthSpec::default(); REQUIRED on the same element
virtual_items(source: Rc<dyn VirtualItems>)     // app-windowed items; trait shape UNVERIFIED
```

Rules: the `virtual_rows` element needs `.growth(GrowthSpec)`, must sit inside a `.scroll(..)`
viewport, and holds no other children. A row's key is `key(s, i)`. Handlers in a row must find
their item by key/id, **never by `i`**. Rows outside the window have no elements (not in
`rt.elements()`, a11y, Tab order).

```rust
// doc example on El::virtual_rows
col().scroll(ScrollSpec { stick_bottom: true }).grow(1.0).child(
    col().key("rows").growth(GrowthSpec::default()).virtual_rows(s.messages.len(), 72.0,
        |s: &App, i| s.messages[i].id.as_str().into(),
        |s: &App, i| {
            let m = &s.messages[i];
            let id = m.id.clone();
            memo(&m.id, m.revision, || message(m).on_press(move |s: &mut App| s.open(&id)))
        }),
)
```

Growth-row helpers for chat: `.streaming(on: bool)` (row still streaming), `.arrives_whole()`
(sent message), `.fold_glide(spring)`.

### Kit scroll bars

Source differs from the requested `.scroll_bar(&k)`:

```rust
impl Kit { pub fn scroll_bar(&self, viewport: El) -> El }                  // k.scroll_bar(col().scroll(..))
pub fn rune_kit::scroll_bar(k: &Kit, area: &str, key: &str, viewport: El) -> El   // explicit keys
```

Sizing of the wrapper returned by `k.scroll_bar(..)` (whether to put `grow`/`min_h` on it or on the
viewport) UNVERIFIED. `TextArea`, `DiffView`, `Table` have their own `.scroll_bar(on: bool)`.

---

## 4. State handles

### `Cx<S>` (view context, `&mut Cx<S>`)

```rust
pub fn env(&self) -> Env                    // Env { system_dark: bool, scale: f32 }
pub fn system_dark(&self) -> bool
pub fn titlebar_inset(&self) -> f32         // width the traffic lights take
pub fn chrome_insets(&self) -> ChromeInsets
pub fn is_maximized(&self) -> bool          pub fn is_full_screen(&self) -> bool
pub fn accent(&self) -> Color               pub fn focus_color(&self) -> Color
pub fn is_reduced_motion(&self) -> bool     pub fn system_reduced_motion(&self) -> bool
pub fn system_text_scale(&self) -> f32      pub fn locale(&self) -> Option<&str>
pub fn foreground(&mut self, color: Color)  // default text colour for the view
pub fn focus_ring(&mut self, width: f32, offset: f32, color: Color)
pub fn zoom(&mut self, k: f32)              pub fn reduced_motion(&mut self, on: bool)
pub fn caret(&self, key: &str) -> Option<[f32; 4]>
// tracked layout reads (re-run the view when they change)
pub fn layout(&self, key: &str) -> Option<[f32; 4]>
pub fn layout_size(&self, key: &str) -> Option<[f32; 2]>     // prefer over layout()
pub fn layout_with<T: PartialEq + 'static>(&self, key: &str, f: impl Fn([f32; 4]) -> T + 'static) -> Option<T>
pub fn window_layout(&self, key: &str) -> Option<[f32; 4]>
pub fn retype<T>(&self) -> Cx<T>            pub fn absorb<T>(&mut self, other: Cx<T>)
```

No window-size getter and no focus query on `Cx` were found (read the root's size with
`cx.layout_size("kit-root")`, focus state lives in `TextEdit::focused` / `Tx::focused()`).

### `Tx` (handler/poll transaction)

```rust
// focus
pub fn focus(&mut self, key: impl Into<String>, ring: bool)
pub fn focus_when_shown(&mut self, key: impl Into<String>, ring: bool)
pub fn blur(&mut self)
pub fn focused(&self) -> Option<&str>       pub fn focus_within(&self, key: &str) -> bool
pub fn mods(&self) -> Mods                  pub fn key_repeat(&self) -> bool
pub fn hovered(&self) -> Option<&str>       pub fn is_hovered(&self, key: &str) -> bool
// time
pub fn clock(&self) -> f64                  pub fn wake_after(&mut self, duration: std::time::Duration)
pub fn wake_at(&mut self, due: f64)         pub fn request_poll(&mut self)
// motion
pub fn instant(&mut self)  pub fn animated(&mut self)  pub fn settle(&mut self)
pub fn motion(&mut self, spring: Spring)    pub fn live_only(&mut self)
// clipboard
pub fn copy(&mut self, text: impl Into<String>)
pub fn copy_then<S: 'static>(&mut self, text: impl Into<String>, on_result: impl FnOnce(&mut S, Result<(), CopyError>, &mut Tx) + 'static)
pub fn request_paste(&mut self)
pub fn read_clipboard<S: 'static>(&mut self, f: impl FnOnce(&mut S, &ClipboardContent, &mut Tx) + 'static)
// OS
pub fn open_url(&mut self, url: &str) -> Result<(), OpenUrlError>
pub fn open_path(&mut self, path: impl AsRef<Path>) -> Result<(), OpenPathError>
pub fn reveal_path(&mut self, path: impl AsRef<Path>) -> Result<(), OpenPathError>
// file dialogs — FileDialogResult = Result<Option<PathBuf>, FileDialogError>; Ok(None) = cancelled
pub fn open_file<S: 'static>(&mut self, options: FileDialogOptions, on_answer: impl FnOnce(&mut S, FileDialogResult, &mut Tx) + 'static)
pub fn open_files<S: 'static>(&mut self, options: FileDialogOptions, on_answer: impl FnOnce(&mut S, FileDialogFilesResult, &mut Tx) + 'static) // Result<Option<Vec<PathBuf>>, _>
pub fn save_file<S: 'static>(&mut self, options: FileDialogOptions, on_answer: impl FnOnce(&mut S, FileDialogResult, &mut Tx) + 'static)
pub fn open_folder<S: 'static>(&mut self, options: FileDialogOptions, on_answer: impl FnOnce(&mut S, FileDialogResult, &mut Tx) + 'static)
// window / app
pub fn quit(&mut self)  pub fn close_window(&mut self)  pub fn minimize(&mut self)  pub fn relaunch(&mut self)
pub fn toggle_maximized(&mut self)  pub fn toggle_full_screen(&mut self)
pub fn set_title(&mut self, title: impl Into<String>)
pub fn set_color_scheme(&mut self, scheme: ColorScheme)
pub fn resize_window(&mut self, size: (f32, f32))
pub fn window_visible(&self) -> bool
pub fn announce(&mut self, text: impl Into<String>, how: LiveRegion)      // LiveRegion::{Off, Polite, ..}
pub fn send_key(&mut self, ev: KeyEvent)
// native popup menu (macOS/Windows; elsewhere App::on_popup_menu fallback)
pub fn popup_menu<S: 'static>(&mut self, menu: PopupMenu, anchor: impl Into<PopupAnchor>, on_pick: impl FnOnce(&mut S, Option<&str>, &mut Tx) + 'static)
// deferred reads
pub fn read_layout<S: 'static>(&mut self, key: impl Into<String>, f: impl FnOnce(&mut S, Option<[f32; 4]>, &mut Tx) + 'static)
pub fn select_all_text(&mut self, key: impl Into<String>)  pub fn clear_text_selection(&mut self)
pub fn text_selection(&self) -> Option<&TextSelection>
```

```rust
pub struct FileDialogOptions { pub title: String, pub directory: Option<PathBuf>, pub file_name: Option<String>, pub filters: Vec<(String, Vec<String>)> }
pub fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self
// doc example
.on_press(|_: &mut App, tx: &mut Tx| {
    let options = FileDialogOptions { title: "Import".into(), ..Default::default() }.filter("Export", &["json"]);
    tx.open_file(options, |s: &mut App, result, _| match result {
        Ok(Some(path)) => s.import(path),
        Ok(None) => {}
        Err(e) => s.error = Some(e.to_string()),
    });
})
```

Native dialogs sit behind rune's `native-file-dialog` cargo feature (`file_dialog.rs`
`#[cfg(feature = "native-file-dialog")] Native`). Behaviour of `Tx::open_file` without it UNVERIFIED.
`PopupMenu::new().item(PopupItem::new(id, title).enabled(b).checked(b)).separator().submenu(title, menu)`.
`PopupAnchor` is `From<&str>` (element key) and `From<PointerPress>` (point).

---

## 5. Text editing

```rust
#[derive(Clone, Default, PartialEq)]
pub struct TextEdit { pub text: String, pub anchor: usize, pub focus: usize, pub focused: bool, /* private.. */ }
pub fn new(text: impl Into<String>) -> TextEdit
pub fn rich(mut self) -> Self                      // ⌘B/⌘I/⌘U marks, lists…
pub fn clear(&mut self)                            // clears draft + history after submit
pub fn replace_text(&mut self, text: impl Into<String>)   // replace whole draft, discard history
pub fn insert(&mut self, s: &str)                  // replaces the selection
pub fn range(&self) -> (usize, usize)              // ordered selection bytes
pub fn selected(&self) -> &str
pub fn set_caret(&mut self, byte: usize)
pub fn set_selection(&mut self, anchor: usize, focus: usize)
pub fn undo(&mut self)   pub fn redo(&mut self)
pub fn is_composing(&self) -> bool
```

- Read text: `edit.text` (public field). Caret = `edit.focus` (byte offset). `anchor`..`focus` is the selection.
- No `select_all()` method found: `edit.set_selection(0, edit.text.len())`.
- Focus a field from state: `edit.focused = true` (as `rune-kit/examples/shell.rs` rename), or `tx.focus(key, false)`.

```rust
text_input(&s.draft, k.ty.ui)                       // core element
    .key("draft")
    .on_edit(|s: &mut App| &mut s.draft)            // REQUIRED to route edits back
    .on_submit(|s: &mut App, tx: &mut Tx| s.send(tx))
    .placeholder("Ask anything…", k.c.text_faint)   // placeholder(s: impl Into<String>, c: Color)
    .caret(k.c.text_base, k.selection())            // caret(caret: Color, selection: Color)
```

```rust
on_edit<S: 'static>(f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static)
on_submit<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
on_input_key<S: 'static>(f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static)   // before the editor; true consumes
on_input_change<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
on_input_paste<S: 'static>(f: impl Fn(&mut S, &ClipboardContent, &mut Tx) -> bool + 'static)
single_line()   secure()   spellcheck(on: bool)   read_only(read_only: bool)
pub fn edit_access<S, F: for<'a> Fn(&'a mut S) -> &'a mut TextEdit>(f: F) -> F   // wrap capturing closures: edit_access(move |s: &mut App| &mut s.rows[i].edit)
```

**Multi-line is the default** (`.single_line()` opts out). Enter (doc on `El::on_submit`): in a
multi-line field **Shift+Return and Option+Return insert a newline** (as does plain Return inside a
list/quote/code block of a rich field). **Plain Return in a paragraph calls `on_submit`**, or
presses the window's `default_button()` when the field has no `on_submit`. So "Enter submits,
Shift+Enter newline" needs only `.on_submit(..)`. Plain Return with neither `on_submit` nor a
default button presumably inserts a newline (UNVERIFIED). To intercept other keys first (e.g. Up
for history, Escape) use `on_input_key`.

### Key routing (README "Key routing", l.336, consistent with `AppSpec::on_key` doc)

First taker wins. Global shortcuts and native menu key equivalents come before all of it.

1. Return/Escape during IME composition → the composition.
2. `El::on_key_preview` on focused element's ancestors, outermost first (runs even with a field focused).
3. `El::on_key` / `on_key_any` on focused element and ancestors, innermost first (**skipped while a text field has focus**).
4. Unmodified Return presses the `default_button()` unless the focused element takes Return.
5. Nothing focused: `AppSpec::on_key` with `tx.focused() == None`.
6. Focused field's `on_input_key`.
7. Focus navigation (Escape dismisses modal, Tab, focus_group arrows, Space presses, sliders…).
8. The focused text field's editor.
9. `AppSpec::on_key` again, with `tx.focused()` naming the focused element.
10. Selected text's copy keys (Cmd+A / Cmd+C).

### Keys

```rust
pub struct KeyEvent { pub key: Key, pub mods: Mods }
pub fn is_command(&self, c: char) -> bool        // Cmd (Ctrl off macOS) + c, either case; check mods.shift yourself
pub fn is_command_chord(&self) -> bool
pub struct Mods { pub shift: bool, pub cmd: bool /*⌘ mac, Ctrl elsewhere*/, pub alt: bool, pub ctrl: bool, pub logo: bool }
pub fn primary(self) -> bool                     // == cmd
pub enum Key { Text(String), Enter, Backspace, Delete, Left, Right, Up, Down, Home, End, PageUp, PageDown,
    Insert, PrintScreen, ScrollLock, Pause, Escape, Tab, Command(char) /*lowercased*/, Function(u8),
    ContextMenu, Modifier { modifier: Modifier, pressed: bool }, Media(MediaKey), BrowserBack, /* more after BrowserBack UNVERIFIED */ }
```

```rust
fn on_key(s: &mut App, ev: &KeyEvent, _: &mut Tx) -> bool {     // rune-kit/examples/shell.rs
    if shell::is_sidebar_toggle(ev) { s.sidebar.toggle(); return true; }
    if ev.is_command('i') && ev.mods.alt { s.inspector.toggle(); return true; }
    false
}
```

---

## 6. Headless testing

```rust
impl<S: 'static> App<S> { pub fn headless_runtime(mut self, size: (f32, f32), env: Env) -> Runtime<S> }  // rune/src/playground/testing.rs
impl<S: 'static> Runtime<S> { pub fn new(state: S, view: fn(&S, &mut Cx<S>) -> El, viewport: (f32, f32), env: Env) -> Self }
pub struct Env { pub system_dark: bool, pub scale: f32 }
pub const fn new(system_dark: bool, scale: f32) -> Self      // Env::default() == Env::new(true, 1.0)
```

`headless_runtime` wires `init` (or `App::init`), `setup` (no-op waker), fonts, `poll`, `on_key`,
chrome. It reads nothing from the command line, never runs `on_ready`, and applies no scene.
`Runtime::new` (used by all rune-kit tests) takes a bare state + view and has **no** `poll`/`on_key`.

`Runtime<S>` methods a test needs:

```rust
pub state: S                                                   // public field
pub fn frame(&mut self, dt: f64) -> bool                       // runs poll, queued handlers, view (if stale), animation
pub fn update(&mut self, f: impl FnOnce(&mut S, &mut Tx))      // like AppHandle::update, runs now
pub fn update_if(&mut self, f: impl FnOnce(&mut S, &mut Tx) -> bool) -> bool
pub fn invalidate(&mut self)   pub fn settle_all(&mut self)
pub fn find(&self, key: &str) -> Option<(f32, f32)>            // centre of element by key or key-path suffix ("row-3/more")
pub fn presented(&self, key: &str) -> Option<([f32; 4], f32)>  // drawn rect + effective opacity
pub fn elements(&self) -> Vec<ElementInfo>
pub fn presented_focus_key(&self) -> Option<&str>
pub fn element_at(&self, x: f32, y: f32) -> Option<Picked>
pub fn pointer_move(&mut self, x: f32, y: f32)  pub fn pointer_down(&mut self, x: f32, y: f32)  pub fn pointer_up(&mut self, x: f32, y: f32)
pub fn pointer_leave(&mut self)
pub fn secondary_down(&mut self, x: f32, y: f32)  pub fn secondary_up(&mut self, x: f32, y: f32)
pub fn wheel(&mut self, x: f32, y: f32, dy: f32)  pub fn wheel_xy(&mut self, x: f32, y: f32, dx: f32, dy: f32)
pub fn key(&mut self, ev: KeyEvent)  pub fn key_up(&mut self, ev: KeyEvent) -> bool
pub fn paste(&mut self, text: impl Into<String>)
pub fn drag_files(&mut self, paths: Vec<PathBuf>, at: Option<(f32, f32)>)  pub fn drop_files(&mut self, paths: Vec<PathBuf>, at: Option<(f32, f32)>)
pub fn window_focus(&mut self, focused: bool)
pub fn set_viewport(&mut self, viewport: (f32, f32), scale: f32)  pub fn set_system_dark(&mut self, dark: bool)
pub fn popup_menu(&self) -> Option<&PopupMenu>
pub fn resolve_popup(&mut self, picked: Option<&str>) -> Result<(), PopupMenuError>
pub fn file_dialog(&self) -> Option<(FileDialogKind, &FileDialogOptions)>       // pending Tx::open_file etc.
pub fn file_dialog_multiple(&self) -> bool
pub fn resolve_file_dialog(&mut self, path: Option<PathBuf>) -> Result<(), FileDialogError>
pub fn resolve_file_dialog_files(&mut self, paths: Option<Vec<PathBuf>>) -> Result<(), FileDialogError>   // callback runs on the NEXT frame
pub fn use_clipboard(&mut self, clipboard: &rune::clipboard::MemoryClipboard)   // rune::clipboard::memory()
pub fn take_url_requests(&mut self) -> Vec<String>              // what Tx::open_url asked for
pub fn take_path_requests(&mut self) -> Vec<PathRequest>        // Tx::open_path / reveal_path
pub fn accessibility_json(&self) -> serde_json::Value   pub fn a11y_json(&self) -> String
pub fn wake_deadline(&self) -> Option<f64>
```

`ElementInfo` public fields: `key: Option<String>`, `path: String`, `role: &'static str`,
`label: Option<String>`, `description: Option<String>`, `text: Option<String>`, `help: Option<String>`,
`rect: [f32; 4]`, `target: [f32; 4]`, `visible: [f32; 4]`, `opacity: f32`, `layer_opacity: f32`,
`scale: f32`, `radius: f32`, `fill: Color`, `border_color: Option<Color>`, `text_color: Option<Color>`,
`text_size: Option<[f32; 2]>`, `wrap: bool`, `truncate: bool`, `text_cut: bool`, `clips: bool`,
`scroll_axes: [bool; 2]`, `scrolled: [f32; 2]`, `scrolling: bool`, `focusable: bool`, `focused: bool`,
`focus_visible: bool`, `inert: bool`, `exiting: bool`, `hover: f32`, `press: f32`, `moving: bool`,
`parent: Option<usize>`, `expanded: Option<bool>`, `selected: Option<String>`, `item_selected: bool`,
`level: Option<u32>`, `caret: Option<[f32; 4]>`, `edit_range: Option<[usize; 2]>`, …

```rust
let mut spec = AppSpec::new("My app", (800.0, 500.0), State::default, view);
spec.on_key = Some(on_key);
let mut rt = App::new(spec).headless_runtime((800.0, 500.0), Env::new(false, 1.0));
rt.frame(0.0);                                   // first frame builds + lays out
let (x, y) = rt.find("search").unwrap();
rt.pointer_down(x, y); rt.pointer_up(x, y); rt.frame(0.0);
rt.key(KeyEvent { key: Key::Text("hello".into()), mods: Mods::default() });
rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
rt.frame(0.0);
let label = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("status")).and_then(|e| e.text);
if rt.file_dialog().is_some() { rt.resolve_file_dialog(Some("/tmp/a.json".into())).unwrap(); rt.frame(1.0 / 60.0); }
```

- `rt.frame(0.0)` commits immediately. `rt.frame(1.0 / 60.0)` advances animations/timers.
- **`rt.frame()` calls `poll`** (start of every frame). Simulate a background wake by pushing
  into the channel then `rt.frame(..)`, or `rt.update(|s, tx| ..)`.
- Typing: `Key::Text("…")` goes to the focused field.

### CLI flags (`tooling/flags.rs`, debug builds, or release with rune feature `tooling`)

| flag | value |
|---|---|
| `--snap` | `OUT.png` |
| `--tree` | `OUT.json` |
| `--scene` | `NAME` |
| `--list-scenes` | none |
| `--size` | `WxH` |
| `--scale` | `N` (default 2) |
| `--theme` | `dark\|light` |
| `--settle` | none |
| `--at` | `SECONDS` |
| `--script` | `FILE.json` |
| `--strip` | `OUT.png` |
| `--frames` | `N` |
| `--every` | `K` |
| `--fps` | `N` (default 60) |
| `--out` | `DIR` |
| `--duration` | `SECONDS\|auto` |

Also present, among others (values UNVERIFIED): `--start`, `--video`, `--keys`, `--crop`, `--cols`, `--html`,
`--playground`, `--variant`, `--scroll-bars`, `--window`, `--realtime`, `--chrome`.
Example from `rune-kit/examples/shell.rs`: `-- --snap demo/kit/shell-light.png --theme light --size 1040x640`.

Script events (`tooling/script.rs`, each has `"t"` seconds, `"type"` defaults to `"tap"`,
top-level file shape (JSON array) UNVERIFIED):

```json
{"t": 0.1, "type": "tap", "key": "send"}                 // or "x": 10, "y": 20; "button": "secondary"; "wait_s": N waits for the key
{"t": 0.2, "type": "type", "text": "hello", "every": 0.035}
{"t": 0.5, "type": "key", "name": "Enter", "mods": "cmd+shift"}   // one-char name + cmd => Key::Command; key-name table UNVERIFIED
{"t": 0.6, "paste": "text"}
{"t": 0.7, "type": "file-dialog", "path": "/tmp/a.json"}  // or "paths": ["/a", "/b"]; "file-dialog-cancel" cancels
{"t": 0.8, "type": "menu-pick", "id": "copy"}            // "menu-cancel"
{"t": 0.9, "type": "mark", "name": "sent"}
{"t": 1.0, "focus": false}
```

Other types: `move`, `down`, `up`, `click` (= tap), `key-up`, `wheel`, `scroll`, `resize`,
`shortcut`, `drag_files`.

---

## 7. rune-kit tokens

```rust
pub struct Kit { pub dark: bool, pub c: Palette, pub elevation: Elevation, pub glyph: Glyphs, pub ty: Type,
                 pub radius: Radius, pub motion: Motion, pub metrics: Metrics, /* + blend_over, ring, invalid_text, forced */ }
pub fn neutral(dark: bool) -> Kit                         // Kit::neutral(cx.system_dark())
pub fn from_palette(seed: PaletteSeed) -> Kit             // pub struct PaletteSeed { pub bg: Color, pub fg: Color, pub accent: Color } (Clone, Copy)
pub fn from_palette_focus(seed: PaletteSeed, focus: PaletteFocus) -> Kit
pub fn selection(&self) -> Color                          // text-selection highlight for El::selection_color / caret(..)
pub fn interactive(&self, e: El) -> El                    // kit hover + press look on any El
pub fn interactive_with(&self, e: El, hover: Color, pressed: Color) -> El
pub fn elevate(&self, e: El, layers: &[Shadow]) -> El     // k.elevate(e, &k.elevation.floating)
pub fn alpha(&self, c: Color, a: f32) -> Color
pub fn caption(&self) -> TextStyle
pub fn scroll_bar(&self, viewport: El) -> El
```

`Kit` is `Clone` (`let kit = k.clone()` into `'static` row closures). There is no spacing scale.

- **`Palette` (`k.c`)**: `page, bg_base, bg_deep, layer_01, layer_02, layer_03, layer_04, bg_inverse,
  bg_contrast, bg_button_neutral, bg_icon_button_contrast, bg_accent, submit_highlight, submit_hover,
  submit_fg, submit_icon, text_base, text_muted, text_faint, text_inverse, text_contrast, text_accent,
  icon_base, icon_muted, icon_faint, icon_inverse, icon_contrast, icon_accent, border_muted,
  border_base, border_strong, border_focus, hover, pressed, contrast_hover, contrast_pressed, scrim,
  depth_top, depth_bottom, white, black, knob, knob_on, success, warning, danger, info`
  (those four are `StateColors { bg, fg, border, icon }`), `surface_base, surface_weak,
  surface_hover, surface_raised, surface_raised_base, surface_raised_hover, surface_float,
  surface_disabled, border_weak, border_hover, border_active, border_disabled, text_strong,
  text_weak, text_invert_strong, icon_weaker, std_border, std_icon, std_icon_invert,
  std_icon_strong, std_text`.
- **`Type` (`k.ty`, all `TextStyle`)**: `ui, ui_medium, ui_compact, small, small_medium, body,
  body_medium, text_small, text_small_medium, text_xsmall, text_xsmall_medium, mono`.
- **`Radius` (`k.radius`, f32)**: `xs, sm, md, lg, xl`.
- **`Motion` (`k.motion`)**: `control: Spring, overlay: Spring, disclosure: Spring, hover: Option<(Anim, Anim)>, press: Option<(Anim, Anim)>`.
- **`Elevation` (`k.elevation`, `Vec<Shadow>`)**: `raised, floating, overlay, button_neutral, button_contrast, elements, switch_off, switch_on, md, knob`.
- **`Glyphs` (`k.glyph`, `&'static Icon`)**: `check, check_small, chevron_down, chevron_up, caret_right, triangle_down, triangle_right, close, clear, copy, search, lock, eye, eye_off, circle_x, dash`.

Colours: `oklch(l, c, h) -> Color`, `oklcha(l, c, h, a)`, `Color::hex("#rrggbb") -> Option<Color>`
(`#rgb`/`#rrggbb`/`#rrggbbaa`), `Color::TRANSPARENT/WHITE/BLACK`, `c.alpha(a) -> Color`,
`c.mix(other, t) -> Color`. `Color { r, g, b, a }` is **linear** sRGB. No `Color::rgb` found.

### Root & overlay layer

```rust
pub fn rune_kit::root(base: El, overlays: impl IntoIterator<Item = El>) -> El   // keyed "kit-root", fills window
```

Convention: the view owns `let mut layer: Vec<El> = Vec::new();`. Overlay builders take
`&mut layer` and push their floating part into it. The view returns `rune_kit::root(body, layer)`.

```rust
fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let mut layer = Vec::new();
    let body = shell_body(s, cx, &k, &mut layer);
    rune_kit::root(body, layer)
}
```

### Glyphs & custom icons

`rune_kit::glyphs::{CHECK, CHECK_SMALL, CHEVRON_DOWN, CHEVRON_UP, CARET_RIGHT, TRIANGLE_DOWN,
CLOSE, COPY, SEARCH, CIRCLE_X, LOCK, EYE, EYE_OFF, TRIANGLE_RIGHT, DASH, EYEDROPPER, MIC, KEYBOARD,
CURSOR_TEXT, ARROW_RIGHT, SPARKLE, STAR, STAR_FILLED, MINUS, PLUS, FIT, FOLDER, FOLDER_OPEN, FILE,
FILE_CODE, FILE_TEXT, FILE_IMAGE}` (statics, used as `&glyphs::LOCK`, plus a `DEFAULT` item).
Shell icons: `shell::SIDEBAR`, `shell::INSPECTOR`. No send/stop/trash/settings/paperclip glyphs.
Define your own:

```rust
static PLUS: Icon = Icon {                 // pub struct Icon { pub name: &'static str, pub view: f32, pub body: &'static str }
    name: "shell-plus",
    view: 16.0,                            // square viewBox side
    body: r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#,
};
rune::icon(&PLUS, 16.0).color(k.c.icon_muted)
```

---

## 8. rune-kit controls

Every control ends with `.build(&k) -> El`. **Key the built El** (`.build(&k).key("send")`).
`.disabled(true)` drops the handlers (`Acts::apply(e, enabled)`). `.state(State)` forces a look
(`State::{Rest, Hover, Pressed, Focus, Disabled}`). `ControlSize::{Mini, Small, Regular, Large, ExtraLarge}`.

### Button / IconButton

```rust
Button::new(label: impl Into<String>) -> Button
.variant(v: ButtonVariant)   // Neutral(default), Danger, Warning, Outline, Contrast, Submit, Ghost, GhostMuted, GhostFaint, Loading
.control_size(s: ControlSize) .icon(i: &'static Icon) .disabled(d: bool) .expanded(on: bool)
.help(text: impl Into<String>) .shortcut(s: impl Into<String>) .show_shortcut()
.label_with(f: impl FnOnce(TextStyle, Color) -> El + 'static)
.on_press<M>(handler: impl IntoPressHandler<M>)
.build(self, k: &Kit) -> El

IconButton::new(i: &'static Icon) -> IconButton
.variant(v: IconButtonVariant)   // Neutral, Contrast, Submit, Ghost, GhostMuted
.control_size(s) .label(l: impl Into<String>) /*a11y name*/ .help(..) .shortcut(..) .disabled(d) .expanded(on)
.on_press(..) .build(self, k: &Kit) -> El
```

```rust
Button::new("Back").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
    .on_press(|s: &mut App| s.page = false).build(&k).key("back");
IconButton::new(&glyphs::LOCK).variant(IconButtonVariant::GhostMuted).help("Lock").shortcut("⌘L").build(&k).key("lock");
```

### Switch / Checkbox / RadioGroup

```rust
Switch::new(checked: bool).label(l).hide_label().description(d).control_size(s).disabled(d)
    .on_toggle<S: 'static>(f: impl Fn(&mut S) + 'static)      // you flip your own bool
    .on_toggle_tx<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static).build(&k)
Checkbox::new(checked: bool).label(l).hide_label().description(d).indeterminate(on).disabled(d).on_toggle(..).on_toggle_tx(..).build(&k)
RadioGroup::new().label(l).description(d).item(RadioItem::new(label, checked: bool).on_select(|s: &mut S| ..)).build(&k)
// Switch::new(s.auto).label("Auto-approve").on_toggle(|s: &mut App| s.auto = !s.auto).build(&k)
```

### TextInput (single line) / TextArea / Field

```rust
TextInput::new(edit: &TextEdit)
.placeholder(p) .label(l) .description(d) .large() .height(points: f32) .text_style(style: TextStyle)
.width(w: Option<f32>)          // default 280; None fills
.leading_icon(i: &'static Icon) .trailing(e: El) .plain() .copy_button() .clear_button()
.invalid(i: bool) .read_only(b) .disabled(d) .secure() .spellcheck(on)
.on_edit<S: 'static>(f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static)
.on_submit<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
.on_change<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
.on_key<S: 'static>(f: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static)
.on_blur<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static) .on_focus_change(f: impl Fn(&mut S, bool, &mut Tx) + 'static)
.on_action<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)    // trailing copy/clear press
.build(self, k: &Kit) -> El

TextArea::new(edit: &TextEdit)
.placeholder(p) .label(l) .description(d)
.width(w: Option<f32>)                    // None fills
.rows(r: usize)
.auto_grow(min_rows: usize, max_rows: usize)   // grows per wrapped line up to max_rows, then scrolls inside
.max_height(h: f32)                       // cap + scroll; with auto_grow also stops growth at h points
.plain()                                  // borderless, for sitting inside your own container
.trailing(e: El) .scroll_bar(on: bool) .wrap_anywhere() .animate_edit_layout()
.invalid(i) .read_only(b) .disabled(d) .spellcheck(on)
.on_edit(..) .on_submit(..) .on_key(..) .on_change(..)      // same shapes as TextInput
.build(self, k: &Kit) -> El
```

Composer (gallery story `rune-textarea--composer`, `examples/kit-gallery/src/stories/inputs.rs:193`):

```rust
col().key("plain-composer").role("textbox").w_full()
    .fill(k.c.layer_01).border(1.0, k.c.border_base).radius(k.radius.lg)
    .child(
        TextArea::new(&s.edits[8]).label("Message").placeholder("Ask anything…")
            .plain().width(None).auto_grow(1, 4).scroll_bar(true)
            .on_edit(|s: &mut G| &mut s.edits[8])
            // .on_submit(|s: &mut G, tx| ..)   // Enter submits; Shift/Option+Enter newline (§5)
            .build(k).key("composer-plain"),
    )
    .child(row().w_full().px(8.0).pb(8.0) /* accessory row: buttons, spacer(), send */)
```

`Field::new().label(l).info().prefix(p).suffix(s).control(c: El).build(&k)` wraps a control with a label.
`TextField::new(label, edit)` is a labelled single field (`.multiline()`, `.error(e)`, `.ghost()`).

### Select

```rust
Select::new<S: AsRef<str>>(key: impl Into<String>, options: &[S]) -> Select
Select::grouped(key, options: &[(&str, &str)]) -> Select                    // (group, option)
.current(c: Option<&str>) .placeholder(p) .label(l) .open(o: bool) .highlighted(o: Option<&str>)
.width(w: f32) .fill() .menu_width(w: f32) .appearance(a: SelectAppearance /*Inline | Field*/) .placement(p) .disabled(d)
.on_toggle<S: 'static>(f: impl Fn(&mut S) + 'static)            // open/close the listbox (you own `open`)
.on_close<S: 'static>(f: impl Fn(&mut S) + 'static)             // outside press / Escape
.on_choose<S: 'static>(f: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static)   // f(state, option, tx)
.build(mut self, k: &Kit, layer: &mut Vec<El>) -> El            // returns trigger; list goes into layer
```

```rust
Select::new("model", &["Fable", "Opus", "Sonnet"]).current(Some(s.model.as_str())).open(s.open == Some("model"))
    .on_toggle(|s: &mut App| s.open = if s.open == Some("model") { None } else { Some("model") })
    .on_close(|s: &mut App| s.open = None)
    .on_choose(|s: &mut App, opt, _| { s.model = opt.to_owned(); s.open = None; })
    .build(&k, &mut layer)
```

(Whether `on_choose` auto-closes is UNVERIFIED. Close in the handler as above.)

### SegmentedControl / Slider

```rust
SegmentedControl::new<S: AsRef<str>>(labels: &[S], selected: Option<usize>) -> SegmentedControl
.label(l) .width(w: Option<f32>) /*default 232; None fills*/ .fit()
.icon(i: usize, icon: &'static Icon) .icons(icons: &[Option<&'static Icon>])
.trailing(i: usize, el: El)          // per-segment trailing element (badge/count)
.help(i: usize, text) .shortcut(i: usize, s) .controls(i: usize, key)
.as_tabs()                           // tablist/tab roles instead of radio group
.on_pick<S: 'static>(f: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static)
.build(self, k: &Kit) -> El
// SegmentedControl::new(&["Chat", "Diff"], Some(s.tab)).as_tabs().on_pick(|s: &mut App, i, _| s.tab = i).build(&k)

Slider::new(key: impl Into<String>, value: f32).range(range: RangeInclusive<f32>).step(step: f32).label(l).width(w: f32)
    .on_change<S: 'static>(self, f: impl Fn(&mut S, f32, bool /*done*/) + 'static).build(&k)
```

---

## 9. rune-kit overlays & feedback

All overlays are **controlled**: the app owns the open flag and closes it in `on_close`.

### Dialog

```rust
Dialog::new(key: impl Into<String>, title: impl Into<String>)
.open(open: bool) .description(description) .child(body: El) .width(width: f32) .fit()
.click_outside(close: bool) .close_label(label) .close_button(shown: bool) .close_disabled(disabled: bool)
.on_close<S: 'static>(f: impl Fn(&mut S) + Clone + 'static)    // header close, Escape, outside press
.build(self, k: &Kit, layer: &mut Vec<El>)                     // returns (); pushes into layer
```

No `footer`/`actions` builder: put an actions row in `.child(..)`.

```rust
// gallery stories.rs dialog_fit
let actions = row().w_full().padding(16.0).gap(8.0).justify_end()
    .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(close).build(k))
    .child(Button::new("Delete").on_press(close).build(k));
Dialog::new("dialog-fit", "Delete item?").description("This cannot be undone.").width(400.0).fit()
    .open(is_open(s, "dialog-fit")).on_close(close).child(actions).build(k, layer);
```

### Menu / MenuItem / context_menu

```rust
Menu::new(key: impl Into<String>) -> Menu
.label(l) .trigger(t: El) .item(i: MenuItem) .separator() .group_label(l) .open(o: bool)
.placement(p: Placement) .gutter(g: f32) .min_width(w: f32) .at(x: f32, y: f32) .standard()
.on_close<S: 'static>(self, f: impl Fn(&mut S) + 'static) .on_close_tx<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
.build(mut self, k: &Kit, layer: &mut Vec<El>) -> El           // returns the trigger
pub fn context_menu(key: impl Into<String>, trigger: El, point: Option<PointerPress>) -> Menu   // open iff point is Some

MenuItem::new(label: impl Into<String>) -> MenuItem
.key(k) .icon(i: &'static Icon) .lead(e: El) .shortcut(s) .badge(b) .description(d) .danger(on: bool) .checked(on: bool)
.submenu(entries: Vec<MenuEntry>, open: bool) .on_submenu<S: 'static>(f: impl Fn(&mut S, bool) + 'static) .disabled(d: bool)
.on_select<S: 'static>(self, f: impl Fn(&mut S) + 'static) .on_select_tx<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
```

```rust
// context menu: store the press point in state
let trigger = row_el.on_secondary_press(|s: &mut App, p, _| s.ctx = Some(p));
context_menu("row-menu", trigger, s.ctx)
    .item(MenuItem::new("Rename").on_select(|s: &mut App| s.start_rename()))
    .separator()
    .item(MenuItem::new("Delete").danger(true).on_select(|s: &mut App| s.delete()))
    .on_close(|s: &mut App| s.ctx = None)
    .build(&k, &mut layer)
```

`Placement::{Top, TopStart, TopEnd, Bottom, BottomStart, BottomEnd, Left, ..}` (rest UNVERIFIED). Whether picking an item calls
`on_close` automatically: doc says "Picking an item …" (truncated). UNVERIFIED. Clear your flag in `on_select` too.

### Popover / Tooltip

```rust
Popover::new(key).trigger(t: El).title(t).label(l).description(d).child(c: El).open(o: bool).padding(p: f32)
    .placement(p: Placement).gutter(g: f32)
    .on_close<S: 'static>(f: impl Fn(&mut S) + Clone + 'static).on_close_tx(f: impl Fn(&mut S, &mut Tx) + 'static)
    .build(self, k: &Kit, layer: &mut Vec<El>) -> El
Tooltip::new(key).trigger(t: El).text(k: &Kit, s).label(s).child(c: El).open(o: bool).placement(p).build(self, k: &Kit, layer: &mut Vec<El>) -> El
```

Simple tooltips: `El::help("text")` (+ `.help_keys(["⌘", "K"])`), or `Button::help(..)`.
Helpers: `rune_kit::body_text(k: &Kit, s) -> El`, `overlay_text(k, s) -> El`,
`scrim<S: 'static>(key, close: impl Fn(&mut S) + 'static) -> El`.

### Toast / ToastRegion

```rust
Toast::new(key: impl Into<String>, title: impl Into<String>) -> Toast
.description(d) .icon(k: &Kit, i: &'static Icon) .lead(e: El)
.action<S: 'static>(mut self, k: &Kit, label: &str, primary: bool, f: impl Fn(&mut S, &mut Tx) + 'static)
.on_close<S: 'static>(f: impl Fn(&mut S) + 'static)     // shows the close button
.closable() .build(self, k: &Kit) -> El
ToastRegion::new().toast(t: El).build(self, _k: &Kit) -> El       // push the region into `layer`
```

The app owns the toast list and timeouts: keep e.g. `Vec<(id, title, due: f64)>` in state, set
`due = tx.clock() + 4.0` and `tx.wake_at(due)` when adding, drop expired entries in `poll`
(return `true`). `rune_kit::ToastStack` (`step(&mut self, event: ToastEvent<O>) -> Effects<ToastEffect>`,
`entries()`, `next_due() -> Option<f64>`, `place(..)`) is a ready state machine. Its event/effect
variants are UNVERIFIED.

```rust
if let Some(t) = &s.toast {
    let t = Toast::new("saved", t.title.clone()).description("Copied to clipboard")
        .on_close(|s: &mut App| s.toast = None).build(&k);
    layer.push(ToastRegion::new().toast(t).build(&k));
}
```

### Small pieces (all `.build(&k) -> El`)

```rust
Badge::new(label).variant(v: BadgeVariant /*Neutral | Accent | Subtle*/).standard().high_contrast()
Divider::horizontal() / Divider::vertical()
Spinner::new().size(s: f32).color(c: Color)           // dots
Loader::new().size(s: f32).color(c: Color)            // ring
Progress::new(value: Option<f32> /*0..=1; None indeterminate*/).label(l).show_value()
ProgressCircle::new(value: f32).size(s: f32).label(l)
Card::new().accent(c: Color).title(t, i: Option<&'static Icon>).description(d).action(a: El).child(c: El)
Collapsible::new(title, open: bool).ghost().arrow_always().arrow_end().trailing(e: El).child(c: El)
    .on_toggle<S: 'static>(f: impl Fn(&mut S) + 'static).on_toggle_tx(f: impl Fn(&mut S, &mut Tx) + 'static)
Keybind::new<S: AsRef<str>>(keys: &[S]).variant(v: KeybindVariant /*Neutral | Ghost*/).keep_case()
List::new().item(ListItem::new(label).group(g).selected(b).on_select(|s: &mut S, tx| ..))
    .search(edit: &TextEdit, placeholder).on_search_edit(|s: &mut S| &mut s.q).active(i: Option<usize>).empty_message(m)
```

---

## 10. rune-kit shell

### PaneState (`Clone, Copy, Debug, PartialEq`, keep it in app state)

```rust
pub fn new(width: f32) -> PaneState          // open, `width` wide (also its reset default)
pub fn range(mut self, min: f32, max: f32) -> Self     // defaults PaneState::MIN = 160.0, MAX = 480.0
pub fn collapsed(mut self) -> Self           // starts closed
pub fn with_width(mut self, width: f32) -> Self        // restore a saved width
pub fn width(&self) -> f32      pub fn is_open(&self) -> bool    pub fn shown_width(&self) -> f32   // 0 when closed
pub fn min_width(&self) -> f32  pub fn max_width(&self) -> f32   pub fn default_width(&self) -> f32
pub fn is_resizing(&self) -> bool   pub fn is_peeking(&self) -> bool
pub fn set_width(&mut self, width: f32)   pub fn set_open(&mut self, open: bool)   pub fn toggle(&mut self)
pub fn reset_width(&mut self)   pub fn peek(&mut self)   pub fn end_peek(&mut self)
```

No serde impl seen: persist `width()` + `is_open()` yourself and restore with
`PaneState::new(260.0).range(200.0, 420.0).with_width(saved)` then `.collapsed()` / `set_open(false)`.

### SplitView

```rust
SplitView::new(main: El) -> SplitView
.sidebar<S: 'static>(state: &PaneState, access: impl for<'a> Fn(&'a mut S) -> &'a mut PaneState + 'static, content: El)
.inspector<S: 'static>(state: &PaneState, access: impl for<'a> Fn(&'a mut S) -> &'a mut PaneState + 'static, content: El)
.toolbar(t: Toolbar)                 // band above main (and inspector)
.titlebar_inset(points: f32)         // pass cx.titlebar_inset()
.hide_sidebar_toggle() .sidebar_toggle(t: SidebarToggle)
.frame_inset(points: f32) .flat_main(on: bool) .toolbar_in_panel() .sidebar_padding(start: f32, end: f32)
.pane_motion(m: PaneMotion) .sidebar_peek(p: SidebarPeek) .reduced_motion(reduced: bool)
.grip_tab_stop(on: bool) .grip_step(fine: f32, coarse: f32) .grip_labels(sidebar, inspector)
.build(self, k: &Kit) -> El
// SidebarToggle::new().size(ControlSize).past_lights(f32).edge(f32).gap(f32).in_header().unread(bool).shortcut(&'static str).labels(show, hide)
```

```rust
// rune-kit/examples/shell.rs
let toolbar = Toolbar::new().title(title).trailing(
    IconButton::new(&shell::INSPECTOR).variant(IconButtonVariant::GhostMuted)
        .expanded(s.inspector.is_open())
        .label(if s.inspector.is_open() { "Hide inspector" } else { "Show inspector" })
        .on_press(|s: &mut App| s.inspector.toggle())
        .build(&k).key("inspector-toggle"),
);
SplitView::new(main)
    .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, sidebar(s, &k))
    .inspector(&s.inspector, |s: &mut App| &mut s.inspector, inspector)
    .toolbar(toolbar)
    .titlebar_inset(cx.titlebar_inset())
    .frame_inset(8.0)
    .toolbar_in_panel()
    .sidebar_padding(18.0, 10.0)
    .reduced_motion(cx.is_reduced_motion())
    .build(&k)
```

Pair with `Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true }`.
`pub fn shell::is_sidebar_toggle(ev: &KeyEvent) -> bool`. ⇧⌘B (Ctrl+… off macOS).
Constants: `shell::TOOLBAR_HEIGHT = 48.0`, sidebar `ROW_HEIGHT = 28.0`, `TWO_LINE_ROW_HEIGHT = 40.0`,
`INDENT = 16.0` (exact module paths of the sidebar constants UNVERIFIED).

### Sidebar / SidebarRow / SidebarSection / SidebarHeader

```rust
Sidebar::new().label(l).inset(points: f32).header_gap(points).header_padding(top: f32, bottom: f32).row_gap(points).row_height(points)
.header(e: El)                       // above the list, outside its scrolling (repeatable)
.footer(e: El)                       // below the list
.section(self, s: SidebarSection) .child(self, e: El)
.virtual_rows<S: 'static>(mut self, count: usize, key: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static, build: impl Fn(&S, usize) -> El + 'static)
.build(self, k: &Kit) -> El

SidebarRow::new(label: impl Into<String>)
.icon(i: &'static Icon) .avatar(e: El) .subtitle(s) .detail(d) .badge(b) .trailing(e: El)
.status(s: RowStatus)                // RowStatus::{Busy /*spinner*/, Attention /*warning dot*/, Unread /*accent dot*/, Other(El)}
.selected(s: bool) .depth(d: u8) .height(points: f32) .select_only()
.title_style(style: TextStyle) .subtitle_style(style) .subtitle_color(color: Color)
.on_select<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
.on_double_click<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)
.on_close<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static)   // close button replaces status on hover
.renaming<S: 'static>(self, edit: &TextEdit, access: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
                      commit: impl Fn(&mut S, &mut Tx) + 'static, cancel: impl Fn(&mut S, &mut Tx) + 'static)
.reorder<S: 'static>(self, state: &Reorder, index: usize, count: usize, access: impl for<'a> Fn(&'a mut S) -> &'a mut Reorder + 'static, drop: impl Fn(&mut S, usize, usize) + 'static)
.build(self, k: &Kit) -> El          // then .key(id)

SidebarSection::new(title).key(k).collapsed(c: bool).count(n: usize).action(e: El)
    .on_toggle<S: 'static>(f: impl Fn(&mut S, &mut Tx) + 'static).row(e: El).rows(rows: impl IntoIterator<Item = El>).build(&k)
SidebarHeader::new(title).collapsed(c: bool).count(n).action(e: El).on_toggle(f: impl Fn(&mut S, &mut Tx) + 'static).build(&k)
```

```rust
let id = session.id.clone();
let mut r = SidebarRow::new(session.title.clone()).height(45.0).subtitle(project)
    .selected(s.selected == session.id)
    .on_select({ let id = id.clone(); move |s: &mut App, _| s.selected = id.clone() })
    .on_close({ let id = id.clone(); move |s: &mut App, _| s.sessions.retain(|x| x.id != id) });
if busy { r = r.status(RowStatus::Busy); }
r.build(k).key(session.id.clone())

Sidebar::new().label("Sessions")
    .header(SidebarRow::new("New session").icon(&PLUS).detail("⌘N").height(32.0).build(k).key("new"))
    .footer(SidebarRow::new("Settings").icon(&SLIDERS).height(32.0).on_select(|s: &mut App, _| s.page = true).build(k).key("settings"))
    .child(row_el).build(k)
```

### Toolbar / Page

```rust
Toolbar::new().leading(e: El).trailing(e: El).center(e: El).title(t).material(m: SystemMaterial).build(self, k: &Kit) -> El
Page::new(main: El).title(t).center(e: El).leading(e: El).trailing(e: El).toolbar(t: Toolbar)
    .titlebar_inset(points: f32).past_lights(past_lights: f32, edge: f32).frame_inset(points: f32)
    .flat_main(on: bool).toolbar_in_panel().build(self, k: &Kit) -> El       // a single framed pane (settings page)
```

`leading`/`trailing` are repeatable. Also exported: `TabStrip`, `WindowTitlebar`, `Reorder`.

---

## 11. rune-kit Markdown (feature `markdown`)

```rust
Markdown::new(src: impl Into<String>) -> Markdown
.streaming(on: bool)             // source still arriving: open emphasis/code draws styled, trailing table row waits
.reveal(word_fade: f32)          // streaming word reveal, seconds; 0 = at once
.selectable(on: bool) .copy_source(on: bool)
.on_link<S: 'static>(self, f: impl Fn(&mut S, &str) + 'static)
.on_link_tx<S: 'static>(mut self, f: impl Fn(&mut S, &str, &mut Tx) + 'static)
.on_link_secondary<S: 'static>(mut self, f: impl Fn(&mut S, &str, PointerPress, &mut Tx) + 'static)
.autolink(on: bool)              // bare URLs, default true
.hard_breaks(on: bool)           // single newline => line break
.wrap_anywhere(on: bool) .scroll_wide(on: bool) .wrap_code(wrap: bool)
.block_keys<I, K>(keys: I) where I: IntoIterator<Item = (usize, K)>, K: Into<String>
.style(style: MarkdownStyle)
.code_frame(f: impl Fn(El, &CodeFrame<'_>) -> El + 'static) .quote_frame(..) .diff_frame(..)
.highlight(self, f: impl Fn(Option<&str>, &str) -> Vec<rune_kit::syntax::Highlight> + 'static)
.images(f: impl Fn(&str) -> Option<Image> + 'static)
.on_task<S: 'static>(self, f: impl Fn(&mut S, &str, usize, bool) + 'static) .tasks_read_only()
.build(mut self, k: &Kit) -> El          // .render(self, style: &MarkdownStyle) -> El without a Kit
```

- **No `Markdown::key`** (`markdown/highlight.rs:79` `key` belongs to `Highlight`). Key the result:
  `Markdown::new(&m.text).streaming(m.streaming).selectable(true).on_link_tx(open).build(&k).key(format!("md-{}", m.id))`.
- Block identity: top-level blocks get index keys `b{index}` by default. `block_keys` takes
  `(source_byte_offset_of_block_start, stable_id)` pairs for stable ids across edits (unmatched
  offsets ignored, duplicates fall back to `b{index}`). For an append-only stream the default index
  keys already keep earlier blocks mounted (inferred from the `block_keys` doc, not tested). The
  requirement is a **stable key on the Markdown element itself** and on its row.
- ```` ```diff ```` fences render as diffs (`diff_frame`).
- `MarkdownStyle::from_kit(k: &Kit) -> MarkdownStyle`, `MarkdownStyle::neutral(dark: bool) -> MarkdownStyle`
  (`markdown/style.rs`). Its fields are UNVERIFIED. Passing none uses the kit-derived style.
- Open links: `.on_link_tx(|_: &mut App, url, tx| { let _ = tx.open_url(url); })`.

---

## 12. rune-kit diff (`rune_kit::diff`)

```rust
pub fn parse(patch: &str) -> Vec<FileDiff>                       // unified/git patch text
FileDiff::from_texts(path: impl Into<String>, old: &str, new: &str) -> FileDiff     // 3 lines context
FileDiff::from_texts_with_context(path, old, new, context: u32) -> FileDiff
FileDiff::between(old_path: Option<String>, new_path: Option<String>, old: &str, new: &str) -> FileDiff
// FileDiff: path() -> &str, additions() -> usize, deletions() -> usize, language() -> Option<&str>, patch() -> String

DiffState::new(files: Vec<FileDiff>) -> DiffState               // also Default
pub fn set_files(&mut self, files: Vec<FileDiff>)   pub fn files(&self) -> &[FileDiff]
pub fn mode(&self) -> DiffMode   pub fn set_mode(&mut self, mode: DiffMode)     // DiffMode::{Unified, Split}
pub fn wrap(&self) -> bool       pub fn set_wrap(&mut self, wrap: bool)
pub fn collapsed(&self, file: usize) -> bool   pub fn set_collapsed(&mut self, file: usize, collapsed: bool)
pub fn file_index(&self, path: &str) -> Option<usize>
pub fn selection(&self) -> Option<LineRange>   pub fn selected_text(&self) -> Option<String>
pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool      // call from AppSpec::on_key: j/k hunks, ]/[ files, Escape clears selection, Cmd-C copies

DiffView::new(get: impl Fn(&S) -> &DiffState + 'static, get_mut: impl Fn(&mut S) -> &mut DiffState + 'static) -> DiffView<S>
.key(key: impl Into<String>)          // "diff" by default; unique per diff on screen
.scroll_bar(on: bool) .fold_row(fold_row: FoldRow)
.file_header(f: impl Fn(&S, usize, bool) -> El + 'static) .header_actions(f: impl Fn(&S, usize) -> El + 'static)
.on_select(f: impl Fn(&mut S, Option<LineRange>, &mut Tx) + 'static)
.on_comment(f: impl Fn(&mut S, LineRange, &mut Tx) + 'static)
.on_visible_file(f: impl Fn(&mut S, usize) + 'static)
.build(self, s: &S, k: &Kit) -> El
```

Sizing (struct doc): "**It fills the height it's given and scrolls**". It is its own scroll
viewport, so give it a bounded-height parent (`grow(1.0).min_h(0.0)` chain / fixed `.h`), not an
auto-height column. Whether to size the returned El or its wrapper UNVERIFIED.

```rust
// state: diff: DiffState::new(rune_kit::diff::parse(&patch))
DiffView::new(|s: &App| &s.diff, |s: &mut App| &mut s.diff).scroll_bar(true).build(s, &k)
```

---

## 13. Table and Tree / FileTree

```rust
TableState::new() -> TableState      // .key(key) ("table" default) .multi_select(on: bool); select(id), selected(), is_selected(id), sort(), set_sort(col, SortDir)
Table::new(get: impl Fn(&S) -> &TableState + 'static, get_mut: impl Fn(&mut S) -> &mut TableState + 'static,
           len: impl Fn(&S) -> usize + 'static, row_id: impl for<'a> Fn(&'a S, usize) -> Cow<'a, str> + 'static)
.column(c: TableColumn) .cell(f: impl Fn(&S, usize, &str /*column id*/) -> Cell + 'static)
.row(f: impl Fn(&S, usize, El) -> El + 'static) .zebra(on: bool) .style(s: TableStyle)
.on_sort(f: impl Fn(&mut S, &str, SortDir, &mut Tx) + 'static) .on_select(f: impl Fn(&mut S, &str, &mut Tx) + 'static)
.on_open(f: impl Fn(&mut S, &str, &mut Tx) + 'static)
.build(self, s: &S, k: &Kit) -> El
TableColumn::new(id, title).width(w: f32).flex(weight: f32).min(w).max(w).align(a: Align).sortable().resizable(on: bool)
Cell::text(t: impl Into<String>) -> Cell   Cell::el(e: El) -> Cell   .mono() .muted() .color(c: Color)
```

```rust
Table::new(|s: &App| &s.table, |s: &mut App| &mut s.table, |s: &App| s.rows.len(),
           |s: &App, i| Cow::Borrowed(s.rows[i].id.as_str()))
    .column(TableColumn::new("name", "Name"))
    .column(TableColumn::new("size", "Size").width(80.0).align(rune::Align::End))   // Align::End variant UNVERIFIED (doc mentions Align::Start)
    .cell(|s: &App, i, col| match col { "name" => Cell::text(s.rows[i].name.clone()), _ => Cell::text(s.rows[i].size.to_string()).mono().muted() })
    .build(s, &k)
```

Tree:

```rust
TreeModel::<T>::new()  // .key(key) .multi_select(on); insert(&mut self, parent: Option<&str>, id, data: T) -> bool; insert_branch(..);
                       // set_expanded(id, open), toggle(id), expand_to(id), selected(), is_selected(id), children(id: Option<&str>)
Tree::new(get: impl for<'a> Fn(&'a S) -> &'a TreeModel<T> + 'static,
          get_mut: impl for<'a> Fn(&'a mut S) -> &'a mut TreeModel<T> + 'static,
          label: impl for<'a> Fn(&'a T) -> &'a str + 'static)
.row(f: impl for<'a> Fn(&T, &TreeRow<'a>) -> TreeItem + 'static)
.on_select(f: impl Fn(&mut S, &str, &mut Tx) + 'static) .on_open(f: impl Fn(&mut S, &str, &mut Tx) + 'static)
.on_toggle(f: impl Fn(&mut S, &str, bool, &mut Tx) + 'static) .on_menu(f: impl Fn(&mut S, &str, PointerPress, &mut Tx) + 'static)
.build(self, s: &S, k: &Kit) -> El
FileTree::new().build<P: AsRef<str>, D>(self, files: impl IntoIterator<Item = (P, D)>) -> TreeModel<FileNode<D>>   // paths -> folder tree
```

`FileNode` fields and `rune_kit::file_icon` signature UNVERIFIED.

---

## 14. rune-notify

```rust
pub fn available() -> bool                      // macOS: true only from a .app bundle with a bundle id
pub fn permission(cb: impl FnOnce(Permission) + Send + 'static)          // reads permission without prompting
pub fn request_permission(cb: impl FnOnce(Permission) + Send + 'static)  // prompts without posting
pub fn post(n: &Notification) -> bool           // macOS: asks permission first time; dropped until allowed
pub fn remove(ids: &[&str])
pub fn on_click(f: impl Fn(Click) + Send + Sync + 'static)     // called from any thread
pub fn app_focused() -> bool                    // skip notifying when the user is looking
pub fn bring_to_front()
pub fn register(identity: &Identity) -> Result<(), String>     // Windows (AppUserModelID) / Linux naming; first thing in main
Notification::new(id: impl Into<String>, title: impl Into<String>)   // same id replaces
    .body(body) .info(key, value) .action(id, label) .reply(id, placeholder, label) .sound(enabled: bool)   // silent by default
pub struct Click { pub id: String, pub info: Vec<(String, String)> }
// Click: get(key) -> Option<&str>, action() -> Option<&str>, input(id) -> Option<&str>
Identity::new(id /*reverse-DNS*/, name).icon(path).activation(scheme)
```

- **macOS: an unbundled binary cannot post** (crate doc: "Only a bundled app can post
  (`available`)"). `available()` is false under `cargo run`, and `post` returns `false`. Guard with
  `available()` and fall back to an in-app toast.
- Permission: `permission(cb)` reads `Permission::{Allowed, Provisional, NotDetermined, Denied, Unavailable}` without prompting. `request_permission(cb)` (or the first `post`) prompts.
- Linux: first call connects over D-Bus (up to ~2.5 s). Call after first frame (`on_ready`).

```rust
rune_notify::on_click({ let h = app.handle(); move |c| { let id = c.id.clone(); h.update(move |s, _| s.open_thread(&id)); h.focus(); } });
if rune_notify::available() && !rune_notify::app_focused() {
    rune_notify::post(&rune_notify::Notification::new(thread_id, "Agent finished").body(summary).info("thread", thread_id));
}
```

---

## 15. Gotchas

- **Sibling keys must be unique.** Duplicates are renamed `key#dup1`, … with a one-time warning
  (`El::key` doc). `rt.find(key)` then hits the first. `--tree` enables key warnings.
- **`AppSpec` takes `fn` pointers**. Element handlers take `'static` closures. Clone ids/strings
  into each closure. Never capture `&S` data or a row index `i` for virtual rows.
- **Annotate `S`** in handler closures (`|s: &mut App, tx: &mut Tx|`). A wrong `S` type is a
  runtime downcast, not a compile error (handlers downcast `S`: `downcast::<S>(s)`).
- **Scroll viewports need bounded height + `.min_h(0.0)`** on every column in between (§3).
  `.grow()` in an auto-height column gives 0 pt.
- **`virtual_rows` requires `.growth(GrowthSpec::default())` on the same element**, inside a
  `.scroll(..)`, with no other children.
- **Text does not wrap by default**: add `.wrap()` (and give it a width, e.g. `w_full()` in a
  column or `grow(1.0).shrink()` in a row). `.truncate()` for one-line ellipsis.
- **`text_input` needs `.on_edit(..)`** or typing goes nowhere. Kit `TextInput`/`TextArea` too.
- **`El::on_key` is skipped while a text field has focus**. Use `on_key_preview`, the field's
  `on_input_key`/kit `.on_key`, or `AppSpec::on_key` (step 9) for shortcuts in the composer.
- **Kit controls: key the built El**, not the builder (`.build(&k).key("id")`). Disabled kit
  controls attach no handlers.
- **Overlays are controlled** and must be built every frame with `open(flag)` so they can animate
  out. They mount via `&mut layer` → `rune_kit::root(body, layer)`. Forgetting `root` = nothing shows.
- **`poll` returns `true` only when visible state changed**. An idle window must draw nothing. A
  streaming loop must stop requesting frames when done.
- **No file I/O (read/stat/write/rename) on the UI thread** during frames/handlers/poll (Rune's
  performance rule). Do it on a worker, land results via `AppHandle::update` or channel + `waker()` + `poll`.
- **Never block the main thread** on a native dialog (Rune README). Use `Tx::open_file` callbacks.
- Start slow work from **`App::on_ready`** (after first frame). Land early-arriving state with
  `tx.instant()` so startup does not animate.
- Read sizes with `Cx::layout_size`/`layout_with`, not whole rects, so scrolling doesn't re-run the view.
- `memo(id, version, ..)`: stale UI if `version` omits something the closure reads.
- `Color` is linear sRGB. Build colours with `oklch(..)` / `Color::hex("#..")`, not raw `Color { r, g, b, a }` from sRGB bytes.
- Headless/tooling flags are parsed by `run()`. Release builds need rune's `tooling` feature. Read
  your own flags from `rune::extra_args()`.
- `Dialog::build` returns `()`. `Menu`/`Popover`/`Select`/`Tooltip::build` return the trigger El.
- Conditional elements: `.children(Option<El>)`. Removing a keyed element plays its exit transition.
- macOS-only hooks: `on_open_files`, `on_open_url`, `on_reopen`, `on_quit_request`, `standard_menus`.
