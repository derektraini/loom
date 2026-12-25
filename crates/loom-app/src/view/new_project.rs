//! The New project dialog: name, goal, repositories and files (the project's library, shown in
//! the Overview's Files tab).

use crate::state::{NewProject, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use rune::{El, FileDialogOptions, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Field, Kit, TextArea, TextInput};
use super::dialog::Dialog;

fn close(s: &mut UiState) {
    s.new_project = NewProject { explore: true, ..NewProject::default() };
}

pub(super) fn create(s: &mut UiState) {
    let name = s.new_project.name.text.trim().to_owned();
    if name.is_empty() {
        s.new_project.error = "Give the project a name.".into();
        return;
    }
    let np = std::mem::replace(&mut s.new_project, NewProject { explore: true, ..NewProject::default() });
    let repo_git = std::mem::take(&mut s.onboarding.repo_git);
    let (mut repos, mut files) = (Vec::new(), np.files);
    for p in np.repos {
        if repo_git.get(&p) != Some(&None) { repos.push(p); } else if !files.contains(&p) { files.push(p); }
    }
    s.startup.create_phase = crate::state::CreatePhase::Creating;
    s.send(Command::CreateProject { name, goal: np.goal.text.trim().to_owned(), repos, files, explore: np.explore });
}

fn pick_context_button(k: &Kit, label: &str, key: &str, kind: u8) -> El {
    Button::new(label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .icon(&theme::PLUS)
        .on_press(move |_: &mut UiState, tx: &mut Tx| match kind {
            0 => tx.open_folder(FileDialogOptions { title: "Add a repository".into(), ..Default::default() }, |s: &mut UiState, r, _| if let Ok(Some(p)) = r { crate::cli_install::inspect_new_project_repo(s, &p); if !s.new_project.repos.contains(&p) { s.new_project.repos.push(p); } }),
            1 => tx.open_files(FileDialogOptions { title: "Add files".into(), ..Default::default() }, |s: &mut UiState, r, _| if let Ok(Some(ps)) = r { s.new_project.files.extend(ps); }),
            _ => tx.open_folder(FileDialogOptions { title: "Add a folder".into(), ..Default::default() }, |s: &mut UiState, r, _| if let Ok(Some(p)) = r { s.new_project.files.push(p); }),
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key(key.to_owned())
}

pub fn dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let np = &s.new_project;
    let name = Field::new().label("Name").control(TextInput::new(&np.name).label("Project name").placeholder("Checkout redesign").width(None).invalid(!np.error.is_empty()).on_edit(|s: &mut UiState| &mut s.new_project.name).on_change(|s: &mut UiState, _: &mut Tx| s.new_project.error.clear()).on_submit(|s: &mut UiState, _: &mut Tx| create(s)).build(k).key("np-name"));
    let name = if np.error.is_empty() { name } else { name.suffix(np.error.clone()) }.build(k);
    let goal = Field::new().label("What do you want to work on?").control(TextArea::new(&np.goal).label("Goal").placeholder("Optional. One or two sentences the conversation keeps in mind for every thread.").width(None).rows(3).on_edit(|s: &mut UiState| &mut s.new_project.goal).build(k).key("np-goal")).build(k);

    let mut context = col()
        .w_full()
        .gap(8.0)
        .child(col().gap(2.0).child(text("Repositories and files").font(theme::field_label(k)).color(k.c.text_base)).child(text("Every thread can read the files you add. They show in the Files tab.").key("np-files-note").font(k.ty.caption()).color(k.c.text_muted)))
        .child(row().gap(6.0).flex_wrap().child(pick_context_button(k, "Repository", "np-add-repo", 0)).child(pick_context_button(k, "Files", "np-add-files", 1)).child(pick_context_button(k, "Folder", "np-add-folder", 2)));
    // The chosen repositories are the project's roots-to-be: a file inside one reads relative
    // to it; anything else has the home folder as "~".
    let roots: Vec<trunc::Root> = np.repos.iter().map(|p| trunc::Root::new(p.display().to_string(), (np.repos.len() > 1).then(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))).collect();
    let home = trunc::home(s.harness.fixture);
    let mut has_git = false;
    for (i, p) in np.repos.iter().enumerate() {
        let (full, is_git) = (p.display().to_string(), s.onboarding.repo_git.get(p) != Some(&None));
        has_git |= is_git;
        context = context.child(chosen(k, if is_git { "Repository" } else { "Folder" }, &trunc::display_path(&full, &[], &home), &full, format!("np-repo:{i}"), move |s: &mut UiState| drop(s.new_project.repos.remove(i))));
        if !is_git {
            context = context.child(text("Not a git repo. Added as readable files.").key(format!("np-repo-note:{i}")).font(k.ty.caption()).color(k.c.text_muted).pl(6.0));
        }
    }
    for (i, p) in np.files.iter().enumerate() {
        let full = p.display().to_string();
        context = context.child(chosen(k, if p.is_dir() { "Folder" } else { "File" }, &trunc::display_path(&full, &roots, &home), &full, format!("np-file:{i}"), move |s: &mut UiState| drop(s.new_project.files.remove(i))));
    }
    if has_git {
        // The helper line sits under the label, not inside the kit's checkbox: the kit centres
        // its box on label and description together and draws both in Ink. Here the box stays
        // on the label's line and the helper is Muted Small Wrap, indented to the label.
        let helper = "Suggestions only. Nothing starts until you say so.";
        let explore = Checkbox::new(np.explore).label("Look at the repository and suggest starting threads").on_toggle(|s: &mut UiState| s.new_project.explore = !s.new_project.explore).build(k).key("np-explore").description(helper);
        context = context.child(col().w_full().pt(4.0).gap(0.0).child(explore).child(text(helper).key("np-explore-help").font(k.ty.caption()).color(k.c.text_muted).wrap().w_full().pl(CHECK_INSET).a11y_hidden()));
    }

    // Amendment A6: say plainly what leaves this Mac.
    let disclosure = text("Projects, threads and memory stay on this Mac. Prompts and project text are sent to the model provider through your own signed-in CLI.").key("np-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap();
    let actions = row().w_full().gap(8.0).center_y().child(spacer()).child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("np-cancel")).child(Button::new("Create project").variant(ButtonVariant::Contrast).on_press(create).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("np-create"));
    let body = col().w_full().gap(14.0).child(name).child(goal).child(context).child(disclosure).child(actions);
    Dialog::new("new-project", "New project").open(np.open).width(520.0).fit().on_close(close).child(body).build(k, layer);
}

/// The kit checkbox's box (16 pt) and gap (12 pt): where its label starts.
const CHECK_INSET: f32 = 28.0;

/// One chosen repository or file, as a row the width of the fields: its kind, the path in Mono
/// as shown (cut in the middle, the whole path as tooltip), and a 24 pt remove control that
/// never shrinks or clips and ends on the fields' right edge. The row is one tonal step above
/// the panel with a weak edge (Lifted on the Raised panel in dark, Card on Paper Pane in
/// light), so it reads as an object in both themes.
fn chosen(k: &Kit, kind: &str, shown: &str, full: &str, key: String, remove: impl Fn(&mut UiState) + 'static) -> El {
    row()
        .key(key.clone()).w_full().min_w(0.0).h(34.0).pl(6.0).pr(1.0).gap(8.0).center_y()
        .radius(k.radius.md).fill(if k.dark { k.c.layer_03 } else { k.c.layer_01 }).border(1.0, k.c.border_weak)
        .role("group").label(format!("{kind}: {full}"))
        .child(theme::pill(k, kind, k.c.text_muted))
        .child(trunc::middle(text(shown.to_owned()).key(format!("{key}:path")).font(k.ty.mono).color(k.c.text_base), full.to_owned()).grow(1.0).shrink())
        .child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove {} {shown}", kind.to_lowercase())).help(format!("Remove {}", kind.to_lowercase())).row().on_press(remove).build().key(format!("{key}-remove")))
}
