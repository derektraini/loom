//! Review: what a thread changed against its pinned base, with a guarded local merge.
//! The merge button is only live when the main checkout is clean and on base. Loom pushes only
//! through Open PR, which a project has to turn on (Settings, Pull requests).

use crate::state::{Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::{DisplayState, ThreadState};
use rune::{Cx, El, Tx, col, row, text};
use rune_kit::diff::DiffView;
use loom_core::comments::DiffComment;
use rune_kit::diff::Annotation;
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextArea};

pub fn page(s: &UiState, cx: &mut Cx<UiState>, k: &Kit) -> El {
    let Some(r) = &s.review else { return col() };
    let slug = s.current.clone().unwrap_or_default();
    let t = s.thread(&r.tid);
    let title = t.map(|t| t.title.clone()).unwrap_or_else(|| r.tid.clone());
    let state = t.map(|t| t.state).unwrap_or(ThreadState::Idle);
    let base = t.and_then(|t| t.base.clone()).unwrap_or_else(|| "base".into());
    let landing = state == ThreadState::Landing;
    let merged = state == ThreadState::Resolved;

    // Back goes where the review was opened from: the fan-out comparison, or the main window.
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| match s.review_return.take() {
        Some(Screen::Compare) if s.compare.is_some() => {
            let gid = s.compare.clone().unwrap_or_default();
            super::fanout::open_compare(s, &gid);
        }
        _ => s.screen = Screen::Main,
    }).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("review-back");
    let (a, b, c) = (slug.clone(), slug.clone(), slug.clone());
    let (ta, tb, tc) = (r.tid.clone(), r.tid.clone(), r.tid.clone());
    let cmd = r.merge_cmd.clone();
    // Unchecked blocking todos hold the merge (the hub refuses it too); they are listed below.
    let todo_blocked = s.view().is_some_and(|v| loom_core::todos::refusal(&v.todos).is_some());
    let can_merge = r.blocker.is_none() && !todo_blocked && !r.empty && !landing && !merged;
    let merge = Button::new(if landing { "Merging…".to_owned() } else if merged { "Merged".to_owned() } else { format!("Merge into {base}") })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(!can_merge)
        .on_press(move |s: &mut UiState| s.send(Command::Merge { slug: a.clone(), tid: ta.clone() }))
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key("review-merge");
    let copy = Button::new("Copy merge command").variant(ButtonVariant::Outline).control_size(ControlSize::Small).disabled(cmd.is_empty()).on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
        tx.copy(cmd.clone());
        s.toast("Merge command copied");
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("review-copy");
    let conflict = t.is_some_and(|t| t.reason.starts_with("Merge conflict"));
    let fix = Button::new(if conflict { "Ask thread to rebase" } else { "Ask thread to fix" }).variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| {
        if conflict {
            s.send(Command::AskRebase { slug: b.clone(), tid: tb.clone() });
        }
        s.screen = Screen::Main;
        s.open_thread(&tb);
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("review-fix");
    // Open PR: opt-in per project. Pressed again while the PR is open, it pushes new commits.
    let pr = t.and_then(|t| t.pr.clone());
    let prs_on = s.project().is_some_and(|p| p.pull_requests);
    let pr_live = pr.as_ref().is_some_and(loom_core::pr::PullRequest::is_live);
    let pr_merged = pr.as_ref().is_some_and(|p| p.state == loom_core::pr::PrState::Merged);
    let open_pr = (prs_on && !merged && !pr_merged).then(|| {
        let (sl, th) = (slug.clone(), r.tid.clone());
        let can = !r.empty && !landing && t.is_some_and(|t| t.git.ahead > 0 && !t.git.dirty);
        Button::new(if pr_live { "Push to PR" } else { "Open PR" })
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .disabled(!can)
            .help(if pr_live { "Push this thread's new commits to its pull request" } else { "Push this thread's branch to origin and open a pull request with gh" })
            .on_press(move |s: &mut UiState| s.send(Command::OpenPr { slug: sl.clone(), tid: th.clone() }))
            .build(k)
            .press_scale(crate::theme::motion::PRESS_SCALE)
            .key("review-open-pr")
    });
    let pr_link = pr.clone().map(|p| {
        let url = p.url.clone();
        let (sl, th) = (slug.clone(), r.tid.clone());
        row().gap(6.0).center_y()
            .child(pr_pill(k, &p).key("review-pr"))
            .child(Button::new("View on GitHub").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
                if tx.open_url(&url).is_err() {
                    tx.copy(url.clone());
                    s.toast("Could not open the browser; the pull request link was copied");
                }
                s.send(Command::RefreshPr { slug: sl.clone(), tid: th.clone() });
            }).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("review-pr-view"))
    });
    let refresh = Button::new("Refresh").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::LoadReview { slug: c.clone(), tid: tc.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("review-refresh");

    let files = s.diff.files();
    let (adds, dels): (usize, usize) = files.iter().fold((0, 0), |(a, d), f| (a + f.additions(), d + f.deletions()));
    let summary = row()
        .w_full()
        .px(20.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .child({
            let d = t.map_or(DisplayState::Done, |t| t.display_state());
            theme::pill(k, d.label(), theme::state_color(k, d))
        })
        .child({
            let pushed = if pr.is_some() { "pushed for a pull request" } else { "never pushed" };
            let said = format!("{} · +{adds} −{dels} · {pushed}", loom_core::words::phrase(files.len(), "file", "changed"));
            trunc::end(theme::muted(k, said.clone()), said).grow(1.0).shrink()
        })
        .children(pr_link)
        .child(fix)
        .child(copy)
        .children(open_pr)
        .child(merge)
        .key("review-summary");
    // Comments: how many are open, and one button that sends the unsent ones as a batch.
    let comments = s.review_comments();
    let unsent = loom_core::comments::unsent(comments).len();
    let (sl, th) = (slug.clone(), r.tid.clone());
    let send = Button::new(if unsent > 0 { format!("Send comments ({unsent})") } else { "Send comments".to_owned() })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(unsent == 0)
        .help("Post the open comments to this thread as one message of review feedback")
        .on_press(move |s: &mut UiState| s.send(Command::SendComments { slug: sl.clone(), tid: th.clone() }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-send-comments");
    let sent = comments.iter().filter(|c| c.sent.is_some()).count();
    let mut count = loom_core::comments::count_text(comments);
    if sent > 0 {
        count.push_str(&format!(" · {} sent", loom_core::words::number(sent)));
    }
    let comment_bar = row()
        .key("review-comments")
        .w_full()
        .px(20.0)
        .pb(10.0)
        .gap(10.0)
        .center_y()
        .child(text(count).key("review-comments-count").font(k.ty.small).color(if comments.iter().any(|c| c.is_open()) { k.c.text_base } else { k.c.text_muted }).nowrap())
        .child(trunc::end(theme::faint(k, "Hover a line and press + to comment. Comments are saved with the thread and sent only when you send them."), "Hover a line and press + to comment. Comments are saved with the thread and sent only when you send them.").grow(1.0).shrink())
        .child(send);

    let mut body = col().key("review").w_full().h_full().min_h(0.0).child(summary);
    if !merged {
        body = body.children(super::todos::review_blockers(s, k));
    }
    if !r.empty || !comments.is_empty() {
        body = body.child(comment_bar);
    }
    // Comments whose line is no longer in the diff are still shown, above it.
    let adrift: Vec<&DiffComment> = comments.iter().filter(|c| s.comment_place(c).is_none()).collect();
    if !adrift.is_empty() {
        let mut list = col().key("review-adrift").w_full().px(20.0).pb(10.0).gap(6.0).child(theme::faint(k, "On lines that are no longer in the diff:"));
        for c in adrift {
            list = list.child(comment_card(k, &slug, &r.tid, c, true));
        }
        body = body.child(list);
    }
    if let Some(why) = &r.blocker {
        if !merged {
            body = body.child(col().w_full().px(20.0).pb(10.0).child(theme::banner(k, k.c.warning.icon, format!("In-app merge is unavailable: {why} You can still copy the merge command."), None).key("review-blocker")));
        }
    }
    if conflict {
        if let Some(t) = t {
            body = body.child(col().w_full().px(20.0).pb(10.0).child(theme::banner(k, k.c.danger.icon, format!("{}. The merge was aborted and {base} is unchanged.", t.reason), None).key("review-conflict")));
        }
    }
    body = if r.empty {
        body.child(col().key("review-empty").w_full().grow(1.0).center().gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("No changes").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::muted(k, "This thread has not changed any files relative to its base.")))
    } else {
        body.child(col().w_full().grow(1.0).min_h(0.0).child({
            let (kc, sl, th) = (k.clone(), slug.clone(), r.tid.clone());
            DiffView::new(|s: &UiState| &s.diff, |s: &mut UiState| &mut s.diff)
                .key("review-diff")
                .scroll_bar(true)
                // Any line can take a comment: the "+" beside its number starts one.
                .on_comment(|s: &mut UiState, lines, tx: &mut Tx| {
                    s.begin_comment(lines);
                    tx.focus_when_shown("comment-draft-input", false);
                })
                .annotation(move |s: &UiState, a: &Annotation| annotation(&kc, s, &sl, &th, a))
                .build(s, k)
        }))
    };
    super::surface(cx, s, k, back, format!("Review · {title}"), vec![refresh], body)
}

/// A thread's pull request as a pill: "PR #12 open · Approved", coloured by state.
pub fn pr_pill(k: &Kit, pr: &loom_core::pr::PullRequest) -> El {
    use loom_core::pr::PrState;
    let ink = match (pr.state, pr.review.as_deref()) {
        (PrState::Merged, _) => k.c.success.icon,
        (PrState::Closed, _) => k.c.text_muted,
        (_, Some("Changes requested")) => k.c.warning.icon,
        (_, Some("Approved")) => k.c.success.icon,
        _ => k.c.text_accent,
    };
    theme::pill(k, pr.summary(), ink).help(pr.url.clone())
}

/// What sits under a commented line: a saved comment, or the one being written.
fn annotation(k: &Kit, s: &UiState, slug: &str, tid: &str, a: &Annotation) -> El {
    if a.id == "draft" {
        return draft(k, s);
    }
    match s.review_comments().iter().find(|c| format!("c{}", c.id) == a.id) {
        Some(c) => col().w_full().px(12.0).py(6.0).child(comment_card(k, slug, tid, c, false)),
        None => col(),
    }
}

/// A saved comment: its text, whether it is open or resolved, whether it was sent, and the
/// controls to check it off (manual), reopen it or delete it.
fn comment_card(k: &Kit, slug: &str, tid: &str, c: &DiffComment, with_reference: bool) -> El {
    let open = c.is_open();
    let (id, resolved_now) = (c.id, !open);
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let toggle = Button::new(if open { "Resolve" } else { "Reopen" })
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| s.send(Command::SetCommentState { slug: sl.clone(), tid: th.clone(), id, resolved: !resolved_now }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("comment:{id}:resolve"));
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let delete = theme::icon_button(k, &theme::TRASH, "Delete comment")
        .small()
        .on_press(move |s: &mut UiState| s.send(Command::DeleteComment { slug: sl.clone(), tid: th.clone(), id }))
        .build()
        .key(format!("comment:{id}:delete"));
    let mut head = row().w_full().gap(8.0).center_y().child(theme::pill(k, if open { "Open" } else { "Resolved" }, if open { k.c.text_accent } else { k.c.success.icon }));
    if with_reference {
        head = head.child(trunc::middle(text(c.reference()).font(k.ty.mono).color(k.c.text_muted), c.reference()).shrink());
    }
    if c.sent.is_some() {
        head = head.child(theme::faint(k, "sent to the thread").nowrap());
    }
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let make_todo = Button::new("Make todo")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help("Move this comment to the project's todo list, keeping its file and line")
        .on_press(move |s: &mut UiState| s.send(Command::TodoFromComment { slug: sl.clone(), tid: th.clone(), comment: id, blocks_merge: false }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("comment:{id}:todo"));
    head = head.child(rune::spacer()).child(make_todo).child(toggle).child(delete);
    col()
        .key(format!("comment:{id}"))
        .w_full()
        .max_w(720.0)
        .padding(10.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, if open { k.c.text_accent.alpha(0.45) } else { k.c.border_weak })
        .role("group")
        .label(format!("Comment on {}", c.reference()))
        .child(head)
        .child(text(c.text.clone()).font(k.ty.small).color(if open { k.c.text_base } else { k.c.text_muted }).wrap().selectable(true).selection_color(k.selection()))
}

/// The comment being written, under the line it is about.
fn draft(k: &Kit, s: &UiState) -> El {
    let can_save = !s.comment_edit.text.trim().is_empty();
    let on = s.comment_draft.as_ref().map(|d| if d.end_line > d.line { format!("lines {}-{}", d.line, d.end_line) } else { format!("line {}", d.line) }).unwrap_or_default();
    col().w_full().px(12.0).py(6.0).child(
        col()
            .key("comment-draft")
            .w_full()
            .max_w(720.0)
            .radius(k.radius.md)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(
                TextArea::new(&s.comment_edit)
                    .label(format!("Comment on {on}"))
                    .placeholder(format!("Comment on {on}…"))
                    .plain()
                    .width(None)
                    .auto_grow(2, 8)
                    .on_edit(|s: &mut UiState| &mut s.comment_edit)
                    .on_submit(|s: &mut UiState, _: &mut Tx| s.save_comment())
                    // Escape cancels the comment (the field would otherwise only lose focus).
                    .on_key(|s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx| {
                        if matches!(ev.key, rune::Key::Escape) {
                            tx.instant();
                            s.cancel_comment();
                            return true;
                        }
                        false
                    })
                    .build(k)
                    .key("comment-draft-input"),
            )
            .child(
                row()
                    .w_full()
                    .px(8.0)
                    .pb(8.0)
                    .gap(6.0)
                    .center_y()
                    .child(theme::faint(k, "Enter saves · Shift+Enter adds a line · Esc cancels"))
                    .child(rune::spacer())
                    .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.cancel_comment()).build(k).press_scale(theme::motion::PRESS_SCALE).key("comment-draft-cancel"))
                    .child(Button::new("Add comment").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(!can_save).on_press(|s: &mut UiState| s.save_comment()).build(k).press_scale(theme::motion::PRESS_SCALE).key("comment-draft-save")),
            ),
    )
}
