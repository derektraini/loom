//! The New project dialog: name, goal, context (local repositories, files, folders).

use crate::state::{NewProject, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use rune::{El, FileDialogOptions, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Dialog, Field, IconButton, IconButtonVariant, Kit, TextArea, TextInput};

fn close(s: &mut UiState) {
    s.new_project = NewProject { explore: true, ..NewProject::default() };
}

fn create(s: &mut UiState) {
    let name = s.new_project.name.text.trim().to_owned();
    if name.is_empty() {
        s.new_project.error = "Give the project a name.".into();
        return;
    }
    let np = std::mem::replace(&mut s.new_project, NewProject { explore: true, ..NewProject::default() });
    s.creating = true;
    s.send(Command::CreateProject { name, goal: np.goal.text.trim().to_owned(), repos: np.repos, files: np.files, explore: np.explore });
}

pub fn dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let np = &s.new_project;
    let name = Field::new().label("Name").control(TextInput::new(&np.name).label("Project name").placeholder("Checkout redesign").width(None).invalid(!np.error.is_empty()).on_edit(|s: &mut UiState| &mut s.new_project.name).on_change(|s: &mut UiState, _: &mut Tx| s.new_project.error.clear()).on_submit(|s: &mut UiState, _: &mut Tx| create(s)).build(k).key("np-name"));
    let name = if np.error.is_empty() { name } else { name.suffix(np.error.clone()) }.build(k);
    let goal = Field::new().label("What do you want to work on?").control(TextArea::new(&np.goal).label("Goal").placeholder("Optional. One or two sentences Claude keeps in mind for every thread.").width(None).rows(3).on_edit(|s: &mut UiState| &mut s.new_project.goal).build(k).key("np-goal")).build(k);

    let pick = |label: &str, key: &str, kind: u8| {
        Button::new(label)
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .icon(&theme::PLUS)
            .on_press_tx(move |_: &mut UiState, tx: &mut Tx| match kind {
                0 => tx.open_folder(FileDialogOptions { title: "Add a repository".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                    if let Ok(Some(p)) = r {
                        if !s.new_project.repos.contains(&p) {
                            s.new_project.repos.push(p);
                        }
                    }
                }),
                1 => tx.open_files(FileDialogOptions { title: "Add files".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                    if let Ok(Some(ps)) = r {
                        s.new_project.files.extend(ps);
                    }
                }),
                _ => tx.open_folder(FileDialogOptions { title: "Add a folder".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                    if let Ok(Some(p)) = r {
                        s.new_project.files.push(p);
                    }
                }),
            })
            .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
            .key(key.to_owned())
    };
    let mut context = col().w_full().gap(6.0).child(text("Context").font(k.ty.small_medium).color(k.c.text_base)).child(row().gap(6.0).flex_wrap().child(pick("Repository", "np-add-repo", 0)).child(pick("Files", "np-add-files", 1)).child(pick("Folder", "np-add-folder", 2)));
    // The chosen repositories are the project's roots-to-be: a file inside one reads relative
    // to it; anything else has the home folder as "~".
    let roots: Vec<trunc::Root> = np.repos.iter().map(|p| trunc::Root::new(p.display().to_string(), (np.repos.len() > 1).then(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))).collect();
    let home = trunc::home(s.fixture);
    for (i, p) in np.repos.iter().enumerate() {
        let full = p.display().to_string();
        context = context.child(chosen(k, "Repository", &trunc::display_path(&full, &[], &home), &full, format!("np-repo:{i}"), move |s: &mut UiState| drop(s.new_project.repos.remove(i))));
    }
    for (i, p) in np.files.iter().enumerate() {
        let full = p.display().to_string();
        context = context.child(chosen(k, "Library", &trunc::display_path(&full, &roots, &home), &full, format!("np-file:{i}"), move |s: &mut UiState| drop(s.new_project.files.remove(i))));
    }
    if !np.repos.is_empty() {
        context = context.child(Checkbox::new(np.explore).label("Have Claude look at the repository and suggest starting threads").description("Suggestions only; nothing starts until you say so.").on_toggle(|s: &mut UiState| s.new_project.explore = !s.new_project.explore).build(k).key("np-explore"));
    }

    // Amendment A6: say plainly what leaves this Mac.
    let disclosure = text("Projects, threads and memory stay on this Mac. Prompts and project text are sent to the model provider through your own signed-in CLI.").key("np-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap();
    let actions = row().w_full().gap(8.0).center_y().child(spacer()).child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("np-cancel")).child(Button::new("Create project").variant(ButtonVariant::Contrast).on_press(create).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("np-create"));
    let body = col().w_full().padding(16.0).gap(14.0).child(name).child(goal).child(context).child(disclosure).child(actions);
    Dialog::new("new-project", "New project").open(np.open).width(520.0).fit().on_close(close).child(body).build(k, layer);
}

/// The widest a context chip grows: a deep path is cut in the middle within it.
pub const CHIP_MAX: f32 = 420.0;

/// One chosen repository or file: its kind, the path as shown (cut in the middle, the whole
/// path as tooltip), and a remove control that never shrinks or clips.
fn chosen(k: &Kit, kind: &str, shown: &str, full: &str, key: String, remove: impl Fn(&mut UiState) + 'static) -> El {
    row()
        .key(key.clone())
        .w_full()
        .max_w(CHIP_MAX)
        .min_w(0.0)
        .h(30.0)
        .pl(8.0)
        .pr(2.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(k.c.layer_02)
        .role("group")
        .label(format!("{kind}: {full}"))
        .child(theme::pill(k, kind, k.c.text_muted))
        .child(trunc::middle(text(shown.to_owned()).key(format!("{key}:path")).font(k.ty.text_xsmall).color(k.c.text_base), full.to_owned()).grow(1.0).shrink())
        .child(IconButton::new(&rune_kit::glyphs::CLOSE).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label("Remove").on_press(remove).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("{key}-remove")))
}
