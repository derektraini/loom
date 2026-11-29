//! One thread, opened in the Overview pane: transcript, tool pills, permission cards, its own
//! composer (which bypasses the coordinator), Stop, and the resolve / review menu.

use crate::state::{Screen, UiState};
use crate::theme;
use loom_core::hub::{Command, PermChoice};
use loom_core::model::*;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Markdown, Menu, MenuItem, Spinner, TextArea};

pub fn view(s: &UiState, k: &Kit, tid: &str, layer: &mut Vec<El>) -> El {
    let (Some(t), Some(v), Some(p)) = (s.thread(tid), s.view(), s.project()) else { return col() };
    let slug = p.slug.clone();
    let ink = theme::state_color(k, t.state);
    let working = t.state == ThreadState::Working;

    let back = IconButton::new(&theme::BACK).variant(IconButtonVariant::GhostMuted).label("Back to threads").on_press(|s: &mut UiState| s.open_thread = None).build(k).key("thread-back");
    let menu_key = format!("thread-menu:{tid}");
    let trigger = IconButton::new(&theme::DOTS).variant(IconButtonVariant::GhostMuted).label("Thread actions").expanded(s.open_menu.as_deref() == Some(menu_key.as_str())).on_press({
        let mk = menu_key.clone();
        move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }
    })
    .build(k)
    .key("thread-menu");
    let mut menu = Menu::new("thread-menu-list").label("Thread actions").trigger(trigger).open(s.open_menu.as_deref() == Some(menu_key.as_str())).on_close(|s: &mut UiState| s.open_menu = None);
    if t.state == ThreadState::Resolved {
        let (sl, th) = (slug.clone(), tid.to_owned());
        menu = menu.item(MenuItem::new("Reopen").key("thread-menu-reopen").on_select(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::ReopenThread { slug: sl.clone(), tid: th.clone() });
        }));
    } else {
        let (sl, th) = (slug.clone(), tid.to_owned());
        menu = menu.item(MenuItem::new("Mark resolved").key("thread-menu-resolve").disabled(working).on_select(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::ResolveThread { slug: sl.clone(), tid: th.clone() });
        }));
    }
    if t.branch.is_some() {
        let (sl, th) = (slug.clone(), tid.to_owned());
        menu = menu.item(MenuItem::new("Review changes").key("thread-menu-review").on_select(move |s: &mut UiState| {
            s.open_menu = None;
            s.review = None;
            s.screen = Screen::Review;
            s.send(Command::LoadReview { slug: sl.clone(), tid: th.clone() });
        }));
    }
    // Per-thread model: applies the next time the thread's process starts.
    if t.provider == "claude" {
        menu = menu.separator().group_label("Model for this thread");
        for m in ["opus", "sonnet", "haiku"] {
            let (sl, th, effort) = (slug.clone(), tid.to_owned(), t.effort.clone());
            menu = menu.item(MenuItem::new(m).key(format!("thread-menu-model-{m}")).checked(t.model == m).disabled(working).on_select(move |s: &mut UiState| {
                s.open_menu = None;
                s.send(Command::SetThreadModel { slug: sl.clone(), tid: th.clone(), model: m.to_owned(), effort: effort.clone() });
            }));
        }
        menu = menu.separator();
    }
    let cwd = t.cwd.clone();
    menu = menu.item(MenuItem::new("Reveal working folder").key("thread-menu-reveal").on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
        s.open_menu = None;
        if tx.reveal_path(&cwd).is_err() {
            s.toast("The working folder does not exist yet.");
        }
    }));
    let menu = menu.build(k, layer);

    let mut head = row().w_full().px(8.0).pt(10.0).pb(6.0).gap(4.0).center_y().child(back).child(text(t.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).truncate().grow(1.0).shrink());
    if working {
        let (sl, th) = (slug.clone(), tid.to_owned());
        head = head.child(Button::new("Stop").variant(ButtonVariant::Outline).control_size(ControlSize::Small).icon(&theme::STOP).on_press(move |s: &mut UiState| s.send(Command::StopThread { slug: sl.clone(), tid: th.clone() })).build(k).key("thread-stop"));
    }
    head = head.child(menu);

    let place = match (&t.repo, &t.branch) {
        (Some(r), Some(b)) => format!("{r} · {b}"),
        (Some(r), None) => format!("{r} · no worktree"),
        _ => "research".to_owned(),
    };
    let mut meta = row().w_full().px(14.0).pb(8.0).gap(8.0).center_y().child(theme::pill(k, t.state.label(), ink).key("thread-state")).child(theme::faint(k, format!("{} · {} · {}", t.id, t.model, place)).truncate().grow(1.0).shrink());
    if t.provider != "claude" {
        // pi has no per-tool permission prompts: its threads run unattended.
        meta = meta.child(theme::pill(k, format!("{} · unattended", t.provider), k.c.text_muted).key("thread-unattended").help("This provider has no per-tool permission prompts. The thread runs without asking."));
    }
    if matches!(t.state, ThreadState::ReadyForReview) || (t.git.ahead > 0 && t.state != ThreadState::Resolved) {
        let (sl, th) = (slug.clone(), tid.to_owned());
        meta = meta.child(
            Button::new("Review")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut UiState| {
                    s.review = None;
                    s.screen = Screen::Review;
                    s.send(Command::LoadReview { slug: sl.clone(), tid: th.clone() });
                })
                .build(k)
                .key("thread-review"),
        );
    }
    let mut top = col().w_full().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).child(head).child(meta);
    if !t.reason.is_empty() && matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Queued | ThreadState::Idle) {
        top = top.child(row().w_full().px(14.0).pb(8.0).child(text(t.reason.clone()).key("thread-reason").font(k.ty.small).color(if t.state == ThreadState::WaitingOnYou { k.c.warning.icon } else { k.c.text_muted }).wrap()));
    }
    if t.state == ThreadState::WaitingOnYou && t.limit_resets_at.is_some() {
        let (sl, th) = (slug.clone(), tid.to_owned());
        top = top.child(row().w_full().px(14.0).pb(8.0).child(Button::new("Continue now").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ContinueAfterLimit { slug: sl.clone(), tid: th.clone() })).build(k).key("thread-continue")));
    }

    let items = v.transcripts.get(tid).map(Vec::as_slice).unwrap_or(&[]);
    let mut list = col().key("thread-list").w_full().px(14.0).py(12.0).gap(10.0);
    for it in items {
        // Everything but an open permission card is settled text: memoize by content.
        list = list.child(match it.kind.as_str() {
            "permission" => item(k, &slug, tid, it),
            _ => rune::memo(format!("item:{}", it.n), (&it.text, &it.status, &it.detail, k.dark), || item(k, &slug, tid, it)),
        });
    }
    let stream = v.streams.get(tid).map(String::as_str).unwrap_or("");
    if !stream.trim().is_empty() {
        list = list.child(col().key("thread-stream").w_full().child(Markdown::new(stream.to_owned()).streaming(true).selectable(true).build(k)));
    } else if working {
        list = list.child(row().key("thread-working").gap(8.0).center_y().child(Spinner::new().size(14.0).build(k)).child(theme::muted(k, "Working…")));
    }

    let paused = p.status != ProjectStatus::Active;
    let can_send = !s.thread_draft.text.trim().is_empty() && !paused;
    let composer = col().key("thread-composer").w_full().fill(k.c.layer_01).border(1.0, k.c.border_base).radius(k.radius.lg).child(
        TextArea::new(&s.thread_draft)
            .label("Message to thread")
            .placeholder(if working { "Steer this thread…" } else { "Message this thread directly…" })
            .plain()
            .width(None)
            .auto_grow(1, 6)
            .disabled(paused)
            .on_edit(|s: &mut UiState| &mut s.thread_draft)
            .on_submit(|s: &mut UiState, _: &mut Tx| s.submit_thread())
            .build(k)
            .key("thread-composer-input"),
    )
    .child(row().w_full().px(10.0).pb(8.0).center_y().child(theme::faint(k, "Goes straight to this thread")).child(spacer()).child(IconButton::new(&theme::SEND).variant(IconButtonVariant::Submit).label("Send to thread").disabled(!can_send).on_press(|s: &mut UiState| s.submit_thread()).build(k).key("thread-composer-send")));

    col()
        .key("thread")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(top)
        .child(k.scroll_bar(col().key("thread-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).child(list)))
        .child(col().w_full().px(12.0).pb(12.0).pt(4.0).child(composer))
}

fn item(k: &Kit, slug: &str, tid: &str, it: &TranscriptItem) -> El {
    let key = format!("item:{}", it.n);
    match it.kind.as_str() {
        "user" => {
            let note = match it.status.as_str() {
                "pending" | "sending" => Some("waiting to be delivered"),
                "uncertain" => Some("delivery uncertain; not re-sent"),
                "failed" => Some("not delivered"),
                _ => None,
            };
            col().key(key).w_full().pl(28.0).items_end().gap(2.0).child(col().shrink().max_w(320.0).px(12.0).py(8.0).radius(k.radius.lg).fill(k.c.layer_02).child(text(it.text.clone()).font(k.ty.small).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection()))).children(note.map(|n| theme::faint(k, n)))
        }
        "assistant" => col().key(key).w_full().child(Markdown::new(it.text.clone()).selectable(true).wrap_anywhere(true).build(k)),
        "tool" => {
            let ink = match it.status.as_str() {
                "error" => k.c.danger.icon,
                "running" => k.c.text_accent,
                "interrupted" => k.c.warning.icon,
                _ => k.c.text_faint,
            };
            row()
                .key(key)
                .w_full()
                .h(26.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_weak)
                .role("listitem")
                .label(format!("{} {}", it.tool, it.status))
                .child(theme::dot(ink))
                .child(text(it.tool.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base))
                .child(text(it.detail.replace('\n', " ")).font(k.ty.mono).color(k.c.text_muted).truncate().grow(1.0).shrink())
        }
        "permission" => permission(k, slug, tid, key, it),
        "report" => {
            let (label, ink) = match it.status.as_str() {
                "needs_input" => ("Needs input", k.c.warning.icon),
                "blocked" => ("Blocked", k.c.danger.icon),
                "in_progress" => ("In progress", k.c.text_accent),
                _ => ("Done", k.c.success.icon),
            };
            let mut c = theme::card(k).key(key).child(row().w_full().px(12.0).pt(10.0).gap(8.0).center_y().child(text("Report").font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(theme::pill(k, label, ink))).child(col().w_full().px(12.0).pt(6.0).pb(10.0).child(Markdown::new(it.text.clone()).selectable(true).wrap_anywhere(true).build(k)));
            if !it.detail.is_empty() {
                c = c.child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, it.detail.clone())));
            }
            c
        }
        _ => row().key(key).w_full().child(text(it.text.clone()).font(k.ty.text_xsmall).color(k.c.text_faint).wrap()),
    }
}

/// A permission prompt lives in the thread: Allow once, Allow for this thread, or Deny.
fn permission(k: &Kit, slug: &str, tid: &str, key: String, it: &TranscriptItem) -> El {
    let req = it.id.clone();
    let mut card = col().key(key).w_full().radius(k.radius.lg).fill(k.c.warning.bg).border(1.0, k.c.warning.border).child(
        col().w_full().px(12.0).pt(10.0).pb(8.0).gap(4.0).child(text(format!("{} wants permission", it.tool)).font(k.ty.ui_medium).color(k.c.text_base)).child(text(it.detail.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().max_lines(8)),
    );
    if it.status == "open" {
        let btn = |label: &str, variant: ButtonVariant, choice: PermChoice, suffix: &str| {
            let (sl, th, rq) = (slug.to_owned(), tid.to_owned(), req.clone());
            Button::new(label).variant(variant).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::AnswerPermission { slug: sl.clone(), tid: th.clone(), req: rq.clone(), choice: choice.clone() })).build(k).key(format!("perm:{req}:{suffix}"))
        };
        card = card.child(
            row()
                .w_full()
                .px(12.0)
                .pb(10.0)
                .gap(6.0)
                .flex_wrap()
                .child(btn("Allow once", ButtonVariant::Contrast, PermChoice::AllowOnce, "allow"))
                .child(btn("Allow for this thread", ButtonVariant::Outline, PermChoice::AllowSession, "allow-session"))
                .child(btn("Deny", ButtonVariant::Ghost, PermChoice::Deny, "deny")),
        );
    } else {
        let done = match it.status.as_str() {
            "allowed" => "Allowed once",
            "allowed_session" => "Allowed for this thread",
            "denied" => "Denied",
            _ => "No longer open",
        };
        card = card.child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, done)));
    }
    card
}
