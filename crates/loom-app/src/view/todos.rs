//! The project's todo list in the UI: the list in the Context tab (add, check off, flag "blocks
//! merge", delete), the blockers on the Review page (checking the last one there enables the
//! same Merge button), and the coordinator's suggested-todos card.

use crate::state::{ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::ConvEntry;
use loom_core::todos::{self, Todo, TodoPatch};
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Kit, TextInput};

fn set(s: &mut UiState, id: u64, patch: TodoPatch) {
    if let Some(slug) = s.current.clone() {
        s.send(Command::UpdateTodo { slug, id, patch });
    }
}

fn add(s: &mut UiState) {
    let Some(slug) = s.current.clone() else { return };
    let text = s.todo_edit.text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    s.send(Command::AddTodo { slug, text, blocks_merge: s.todo_blocks });
    s.todo_edit = rune::TextEdit::new("");
    s.todo_blocks = false;
}

/// The "blocks merge" toggle on a row: words, not a glyph.
fn blocks_toggle(k: &Kit, t: &Todo, key: String) -> El {
    let (id, on) = (t.id, t.blocks_merge);
    Button::new(if on { "Blocks merge" } else { "Doesn't block" })
        .variant(if on { ButtonVariant::Outline } else { ButtonVariant::GhostFaint })
        .control_size(ControlSize::Mini)
        .help(if on { "The merge is refused until this is checked off. Press to stop it blocking." } else { "Press to make the merge wait for this" })
        .on_press(move |s: &mut UiState| set(s, id, TodoPatch { blocks_merge: Some(!on), ..TodoPatch::default() }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

/// The kit's standard control height (a Regular button): a checkbox's hit area is at least this
/// square, whatever the size of the box it draws.
pub const CONTROL_HIT: f32 = 24.0;

/// One todo row. `uniform`: every row has the same two lines, the second the file reference and
/// thread when the todo has them, otherwise the words "no file reference" in the same slot (the
/// merge-refused banner, where rows are read side by side).
fn row_for(k: &Kit, t: &Todo, prefix: &str, with_controls: bool, uniform: bool) -> El {
    let (id, done) = (t.id, t.done);
    let check = Checkbox::new(done)
        .label(t.text.clone())
        .hide_label()
        .on_toggle(move |s: &mut UiState| set(s, id, TodoPatch { done: Some(!done), ..TodoPatch::default() }))
        .build(k)
        .size(CONTROL_HIT, CONTROL_HIT)
        .justify_center()
        .key(format!("{prefix}:{id}:done"));
    let mut words = col().grow(1.0).shrink().gap(1.0).child(text(t.text.clone()).font(k.ty.small).color(if done { k.c.text_faint } else { k.c.text_base }).wrap());
    if let Some(src) = &t.source {
        let said = format!("{} · {}", src.reference(), src.thread);
        words = words.child(trunc::middle(text(said.clone()).key(format!("{prefix}:{id}:ref")).font(k.ty.mono).color(k.c.text_faint), said));
    } else if uniform {
        words = words.child(text("no file reference").key(format!("{prefix}:{id}:ref")).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    let mut r = row()
        .key(format!("{prefix}:{id}"))
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .items_start()
        .radius(k.radius.md)
        .hover(k.c.hover)
        .hover_group()
        .role("group")
        .label(format!("Todo: {}", t.text))
        .child(check)
        .child(words);
    if with_controls {
        r = r.child(blocks_toggle(k, t, format!("{prefix}:{id}:blocks"))).child(
            theme::icon_button(k, &theme::TRASH, format!("Delete todo {}", t.text))
                .small()
                .help("Delete todo")
                .on_press(move |s: &mut UiState| {
                    if let Some(slug) = s.current.clone() {
                        s.send(Command::DeleteTodo { slug, id });
                    }
                })
                .build()
                .key(format!("{prefix}:{id}:delete")),
        );
    }
    r
}

/// The todo list, at the top of the Context tab.
pub fn section(s: &UiState, k: &Kit, v: &ProjectView) -> El {
    let input = TextInput::new(&s.todo_edit)
        .label("New todo")
        .placeholder("Add a todo")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.todo_edit)
        .on_submit(|s: &mut UiState, _: &mut Tx| add(s))
        .build(k)
        .key("todo-input");
    let blocks = Checkbox::new(s.todo_blocks).label("Blocks merge").on_toggle(|s: &mut UiState| s.todo_blocks = !s.todo_blocks).build(k).key("todo-blocks");
    let add_btn = Button::new("Add").variant(ButtonVariant::Outline).control_size(ControlSize::Small).disabled(s.todo_edit.text.trim().is_empty()).on_press(add).build(k).press_scale(theme::motion::PRESS_SCALE).key("todo-add");
    let mut c = col()
        .key("todos")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(6.0)
        .role("group")
        .label("Todos")
        .child(row().w_full().center_y().gap(8.0).child(text("Todos").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::faint(k, todos::count_text(&v.todos)).key("todos-count")).child(spacer()))
        .child(input)
        .child(row().w_full().gap(8.0).center_y().child(blocks).child(spacer()).child(add_btn));
    if v.todos.is_empty() {
        c = c.child(theme::faint(k, "Todos flagged \"blocks merge\" hold the merge until they are checked off. Make one from a diff comment on the Review page too.").wrap().key("todos-empty"));
    } else {
        let mut list = col().key("todo-list").w_full().gap(1.0);
        // Open first, in the order they were added; done ones after.
        let mut ordered: Vec<&Todo> = v.todos.iter().filter(|t| !t.done).collect();
        ordered.extend(v.todos.iter().filter(|t| t.done));
        for t in ordered {
            list = list.child(row_for(k, t, "todo", true, false));
        }
        c = c.child(col().w_full().max_h(260.0).min_h(0.0).scroll(ScrollSpec::default()).child(list));
    }
    c.border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
}

/// The Review page's blockers: the refusal naming each unchecked blocking todo, with their
/// checkboxes. Checking the last one enables the same Merge button.
pub fn review_blockers(s: &UiState, k: &Kit) -> Option<El> {
    let v = s.view()?;
    // The rows below name each blocker, so the sentence says only how many and what to do.
    let refusal = todos::refusal_headline(&v.todos)?;
    let mut c = col()
        .key("review-todo-blockers")
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.warning.icon.alpha(0.5))
        .role("group")
        .label("Blocking todos")
        .child(row().w_full().gap(8.0).items_start().child(rune::icon(&theme::WARN, 16.0).color(k.c.warning.icon)).child(text(refusal).key("review-todo-refusal").font(k.ty.small).color(k.c.text_base).wrap().grow(1.0).shrink()));
    for t in todos::blockers(&v.todos) {
        c = c.child(row_for(k, t, "review-todo", false, true));
    }
    Some(col().w_full().px(20.0).pb(10.0).child(theme::motion::appear(c, theme::motion::CARD)))
}

/// The coordinator's suggested todos: nothing is added until accepted.
pub fn suggestion_card(k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let open = e.status == "open";
    let pending = e.items.iter().filter(|i| i.started.is_none()).count();
    let mut head = row().w_full().px(14.0).pt(12.0).pb(6.0).gap(8.0).center_y().child(text("Suggested todos").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer());
    if open {
        let (a, d) = (slug.to_owned(), slug.to_owned());
        head = head.child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::DismissTodos { slug: d.clone(), entry: n })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("todosug:{n}:dismiss")));
        if pending > 1 {
            head = head.child(Button::new("Accept all").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::AcceptTodos { slug: a.clone(), entry: n, index: None })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("todosug:{n}:accept-all")));
        }
    }
    let mut card = theme::card(k).key(key).child(head).child(row().w_full().px(14.0).pb(4.0).child(theme::faint(k, match e.status.as_str() {
        "open" => "Added to the project's todo list only if you accept them.",
        "accepted" => "Added to the project's todo list.",
        _ => "Dismissed. Nothing was added.",
    }).wrap()));
    for (i, item) in e.items.iter().enumerate() {
        let sl = slug.to_owned();
        let trailing = match (&item.started, open) {
            (Some(_), _) => theme::pill(k, "Added", k.c.success.icon),
            (None, true) => Button::new("Accept").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::AcceptTodos { slug: sl.clone(), entry: n, index: Some(i) })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("todosug:{n}:accept:{i}")),
            (None, false) => theme::pill(k, "Not added", k.c.text_faint),
        };
        card = card.child(
            row()
                .key(format!("todosug:{n}:item:{i}"))
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(text(item.title.clone()).font(k.ty.ui).color(k.c.text_base).wrap().grow(1.0).shrink())
                .children(item.blocks_merge.then(|| theme::pill(k, "Blocks merge", k.c.warning.icon)))
                .child(trailing),
        );
    }
    card
}
