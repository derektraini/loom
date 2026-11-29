//! The project conversation: the coordinator's transcript with thread cards, suggestion cards,
//! instruction proposals and the manual routing chooser, over the composer.

use crate::state::UiState;
use crate::theme;
use loom_core::hub::{Command, Route};
use loom_core::model::*;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Markdown, Spinner, TextArea};

const COLUMN: f32 = 760.0;

pub fn pane(s: &UiState, k: &Kit, _layer: &mut Vec<El>) -> El {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return empty(s, k) };
    let slug = p.slug.clone();

    let mut list = col().key("conv-list").w_full().max_w(COLUMN).gap(14.0).py(20.0);
    if v.conv.is_empty() && !v.busy {
        list = list.child(welcome(p, k));
    }
    for e in &v.conv {
        // Plain entries never change once written: memoize them so a streamed delta costs the
        // rows that changed, not the whole history. Cards read live thread state and are rebuilt.
        list = list.child(match e.kind.as_str() {
            "user" | "coordinator" | "system" => rune::memo(format!("entry:{}", e.n), (&e.text, k.dark), || entry(s, k, &slug, e)),
            _ => entry(s, k, &slug, e),
        });
    }
    if v.busy {
        // The coordinator's reply as it streams (`say` is first in the envelope so it renders live).
        let live = if v.stream.trim().is_empty() {
            row().gap(8.0).center_y().child(Spinner::new().size(14.0).build(k)).child(theme::muted(k, "Thinking…"))
        } else {
            Markdown::new(v.stream.clone()).streaming(true).selectable(true).build(k)
        };
        list = list.child(col().key("conv-stream").w_full().child(live));
    }

    let mut banners = col().w_full().max_w(COLUMN).gap(8.0);
    let mut any_banner = false;
    if let Some(problem) = s.cli_problem() {
        any_banner = true;
        let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).key("banner-recheck");
        banners = banners.child(theme::banner(k, k.c.danger.icon, format!("Loom cannot reach the CLI ({problem}). Install it or sign in, then recheck."), Some(recheck)).key("banner-cli-missing"));
    }
    if p.status == ProjectStatus::Paused {
        any_banner = true;
        let sl = slug.clone();
        let resume = Button::new("Resume").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::Resume { slug: sl.clone() })).build(k).key("banner-resume");
        banners = banners.child(theme::banner(k, k.c.warning.icon, "This project is paused. Threads are stopped and new messages are refused.", Some(resume)).key("banner-paused"));
    }
    if let Some(stuck) = &v.stuck {
        any_banner = true;
        let sl = slug.clone();
        let restart = Button::new("Restart Claude").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RestartCoordinator { slug: sl.clone() })).build(k).key("banner-restart-btn");
        banners = banners.child(theme::banner(k, k.c.warning.icon, stuck.clone(), Some(restart)).key("banner-restart"));
    }

    let mut main = col().w_full().h_full().min_h(0.0);
    if any_banner {
        main = main.child(col().w_full().items_center().px(24.0).pt(12.0).pb(10.0).child(banners));
    }
    main.child(k.scroll_bar(col().key("conv").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).child(col().w_full().items_center().px(24.0).child(list))))
        .child(col().w_full().items_center().px(24.0).pb(16.0).child(composer(s, k, p, v.busy)))
}

fn empty(s: &UiState, k: &Kit) -> El {
    let cli = match s.claude() {
        _ if !s.probed && s.clock > 8.0 => "Still starting. If macOS is asking whether Loom may access a folder or a removable volume, answer it: Loom is waiting on that.".to_owned(),
        _ if !s.probed => "Checking for the claude CLI…".to_owned(),
        Some(p) if p.usable() => format!("Using claude {} at {}", p.version.clone().unwrap_or_default(), p.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
        _ => "The claude CLI was not found or is not signed in. Loom drives your own signed-in CLI.".to_owned(),
    };
    col().key("empty").w_full().h_full().center().gap(14.0).padding(40.0).child(text("Loom").font(k.ty.body_medium).color(k.c.text_base)).child(
        text("A project is one long-running conversation that hands work to threads running on this Mac.").font(k.ty.body).color(k.c.text_muted).wrap().max_w(460.0).align(rune::Align::Center),
    )
    .child(
        Button::new("New project")
            .variant(ButtonVariant::Contrast)
            .icon(&theme::PLUS)
            .on_press_tx(|s: &mut UiState, tx: &mut Tx| {
                s.new_project.open = true;
                tx.focus_when_shown("np-name", false);
            })
            .build(k)
            .key("empty-new"),
    )
    .child(text(cli).key("empty-cli").font(k.ty.text_xsmall).color(k.c.text_faint).wrap().max_w(460.0).align(rune::Align::Center))
}

fn welcome(p: &Project, k: &Kit) -> El {
    let mut c = col().key("conv-welcome").w_full().gap(6.0).py(24.0).child(theme::heading(k, p.name.clone()));
    if !p.goal.is_empty() {
        c = c.child(text(p.goal.clone()).font(k.ty.body).color(k.c.text_muted).wrap());
    }
    c.child(text("Ask a question to get an answer here, or describe work and it will be routed to a thread. Several tasks in one message become several threads.").font(k.ty.small).color(k.c.text_faint).wrap())
}

fn entry(s: &UiState, k: &Kit, slug: &str, e: &ConvEntry) -> El {
    let key = format!("entry:{}", e.n);
    match e.kind.as_str() {
        "user" => row().key(key).w_full().pl(56.0).justify_end().child(col().shrink().max_w(COLUMN * 0.82).px(14.0).py(9.0).radius(k.radius.lg).fill(k.c.layer_02).child(text(e.text.clone()).font(k.ty.body).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection()))),
        "coordinator" => col().key(key).w_full().child(Markdown::new(e.text.clone()).selectable(true).on_link_tx(|_: &mut UiState, url, tx| drop(tx.open_url(url))).build(k)),
        "thread_card" => thread_card(s, k, key, e),
        "suggestions" => suggestions(k, slug, key, e),
        "proposal" => proposal(k, slug, key, e),
        "route_choice" => route_choice(s, k, slug, key, e),
        _ => row().key(key).w_full().child(text(e.text.clone()).font(k.ty.small).color(k.c.text_faint).wrap()),
    }
}

/// A started thread, shown inline: its live state and a click through to the thread itself.
fn thread_card(s: &UiState, k: &Kit, key: String, e: &ConvEntry) -> El {
    let tid = e.thread.clone().unwrap_or_default();
    let t = s.thread(&tid);
    let state = t.map(|t| t.state).unwrap_or(ThreadState::Queued);
    let ink = theme::state_color(k, state);
    let place = t.and_then(|t| t.branch.clone()).unwrap_or_else(|| "research".into());
    let open = tid.clone();
    let card = k.interactive(
        theme::card(k)
            .key(format!("thread-card:{tid}"))
            .role("button")
            .label(format!("Open thread {}", e.text))
            .focusable(true)
            .on_press(move |s: &mut UiState| s.open_thread(&open))
            .child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .center_y()
                    .child(rune::icon(&theme::THREAD, 16.0).color(k.c.icon_muted))
                    .child(col().grow(1.0).shrink().gap(2.0).child(text(e.text.clone()).font(k.ty.ui_medium).color(k.c.text_base).truncate()).child(theme::faint(k, format!("{tid} · {place}")).truncate()))
                    .child(theme::pill(k, if state == ThreadState::Queued { "Queued" } else { state.label() }, ink)),
            ),
    );
    col().key(key).w_full().child(card)
}

fn suggestions(k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let pending = e.items.iter().filter(|i| i.started.is_none()).count();
    let mut card = theme::card(k).key(key).child(
        row().w_full().px(14.0).pt(12.0).pb(6.0).center_y().child(text("Suggested threads").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).children((pending > 1).then(|| {
            let sl = slug.to_owned();
            Button::new("Start all").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: None })).build(k).key(format!("suggest:{n}:start-all"))
        })),
    );
    if !e.text.is_empty() {
        card = card.child(row().w_full().px(14.0).pb(4.0).child(theme::faint(k, format!("Not started automatically: {}.", e.text)).wrap()));
    }
    for (i, item) in e.items.iter().enumerate() {
        let sl = slug.to_owned();
        let trailing = match &item.started {
            Some(tid) => theme::pill(k, format!("Started {tid}"), k.c.text_muted),
            None => IconButton::new(&theme::ARROW)
                .variant(IconButtonVariant::Ghost)
                .label(format!("Start: {}", item.title))
                .on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: Some(i) }))
                .build(k)
                .key(format!("suggest:{n}:start:{i}")),
        };
        card = card.child(
            row()
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(col().grow(1.0).shrink().gap(2.0).child(text(item.title.clone()).font(k.ty.ui).color(k.c.text_base).wrap()).child(theme::faint(k, clip(&item.prompt.replace('\n', " "), 140)).wrap()))
                .children(item.repo.as_ref().map(|r| theme::pill(k, r.clone(), k.c.text_muted)))
                .child(trailing),
        );
    }
    card
}

/// The coordinator may only *propose* new instructions; the user applies or dismisses them.
fn proposal(k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let mut card = theme::card(k).key(key).child(row().w_full().px(14.0).pt(12.0).child(text("Proposed project instructions").font(k.ty.ui_medium).color(k.c.text_base))).child(
        col().w_full().px(14.0).py(8.0).child(col().w_full().max_h(220.0).min_h(0.0).scroll(ScrollSpec::default()).child(text(e.text.clone()).font(k.ty.small).color(k.c.text_muted).wrap())),
    );
    let footer = match e.status.as_str() {
        "open" => {
            let (a, d) = (slug.to_owned(), slug.to_owned());
            row()
                .w_full()
                .px(14.0)
                .pb(12.0)
                .gap(8.0)
                .justify_end()
                .child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: d.clone(), entry: n, apply: false })).build(k).key(format!("proposal:{n}:dismiss")))
                .child(Button::new("Apply").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: a.clone(), entry: n, apply: true })).build(k).key(format!("proposal:{n}:apply")))
        }
        other => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, if other == "applied" { "Applied" } else { "Dismissed" })),
    };
    card = card.child(footer);
    card
}

/// The manual chooser (amendment A4): shown when the coordinator's routing failed, with the
/// user's text intact, so the product stays usable.
fn route_choice(s: &UiState, k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let mut card = theme::card(k).key(key).child(
        col().w_full().px(14.0).pt(12.0).gap(6.0).child(text("Routing needs you").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::faint(k, "The coordinator could not route this message. Choose where it goes:").wrap()).child(
            col().w_full().px(10.0).py(8.0).radius(k.radius.md).fill(k.c.layer_02).child(text(e.text.clone()).font(k.ty.small).color(k.c.text_base).wrap()),
        ),
    );
    if e.status != "open" {
        let done = match e.status.as_str() {
            "answer_here" => "Asked the coordinator to answer here".to_owned(),
            "new_thread" => "Started a new thread".to_owned(),
            other => format!("Sent to {}", other.trim_start_matches("sent:")),
        };
        return card.child(row().w_full().px(14.0).py(10.0).child(theme::faint(k, done)));
    }
    let (a, b) = (slug.to_owned(), slug.to_owned());
    let picking = s.route_pick == Some(n);
    let mut buttons = row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .child(Button::new("Answer here").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: a.clone(), entry: n, choice: Route::AnswerHere })).build(k).key(format!("route:{n}:answer")))
        .child(Button::new("New thread").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: b.clone(), entry: n, choice: Route::NewThread })).build(k).key(format!("route:{n}:new")));
    let open: Vec<&ThreadMeta> = s.view().map(|v| v.threads.iter().filter(|t| t.state != ThreadState::Resolved).collect()).unwrap_or_default();
    if !open.is_empty() {
        buttons = buttons.child(Button::new("Existing thread…").variant(ButtonVariant::Outline).control_size(ControlSize::Small).expanded(picking).on_press(move |s: &mut UiState| s.route_pick = if s.route_pick == Some(n) { None } else { Some(n) }).build(k).key(format!("route:{n}:existing")));
    }
    card = card.child(buttons);
    if picking {
        for t in open {
            let (sl, tid) = (slug.to_owned(), t.id.clone());
            card = card.child(
                k.interactive(row().w_full().px(14.0).py(7.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).role("button").label(format!("Send to {}", t.title)).focusable(true).child(theme::dot(theme::state_color(k, t.state))).child(text(t.title.clone()).font(k.ty.small).color(k.c.text_base).truncate().grow(1.0).shrink()).child(theme::faint(k, t.id.clone())))
                    .on_press(move |s: &mut UiState| {
                        s.route_pick = None;
                        s.send(Command::RouteChoice { slug: sl.clone(), entry: n, choice: Route::Existing(tid.clone()) });
                    })
                    .key(format!("route:{n}:thread:{}", t.id)),
            );
        }
    }
    card
}

fn composer(s: &UiState, k: &Kit, p: &Project, busy: bool) -> El {
    let paused = p.status != ProjectStatus::Active;
    let can_send = !s.draft.text.trim().is_empty() && !paused;
    let slug = p.slug.clone();
    let action = if busy && !can_send {
        IconButton::new(&theme::STOP).variant(IconButtonVariant::Neutral).label("Stop").on_press(move |s: &mut UiState| s.send(Command::StopCoordinator { slug: slug.clone() })).build(k).key("composer-stop")
    } else {
        IconButton::new(&theme::SEND).variant(IconButtonVariant::Submit).label("Send").disabled(!can_send).on_press(|s: &mut UiState| s.submit()).build(k).key("composer-send")
    };
    let hint = if paused { "Paused".to_owned() } else { format!("{} · {} effort", p.coordinator.model, p.coordinator.effort) };
    col()
        .key("composer")
        .w_full()
        .max_w(COLUMN)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .radius(k.radius.lg)
        .child(
            TextArea::new(&s.draft)
                .label("Message")
                .placeholder(if paused { "Resume the project to send messages" } else { "Ask a question, or describe work to hand off…" })
                .plain()
                .width(None)
                .auto_grow(1, 8)
                .disabled(paused)
                .on_edit(|s: &mut UiState| &mut s.draft)
                .on_submit(|s: &mut UiState, _: &mut Tx| s.submit())
                .build(k)
                .key("composer-input"),
        )
        .child(row().w_full().px(10.0).pb(8.0).center_y().child(theme::faint(k, hint)).child(spacer()).child(action))
}
