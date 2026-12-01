//! The project conversation: the coordinator's transcript with thread cards, suggestion cards,
//! instruction proposals and the manual routing chooser, over the composer.

use crate::state::UiState;
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, Route};
use loom_core::model::*;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButtonVariant, Kit, Markdown, TextArea};

const COLUMN: f32 = 760.0;

pub fn pane(s: &UiState, k: &Kit, _layer: &mut Vec<El>) -> El {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return empty(s, k) };
    let slug = p.slug.clone();

    let mut list = col().key("conv-list").w_full().max_w(COLUMN).gap(14.0).py(20.0);
    if v.conv.is_empty() && !v.busy {
        list = list.child(welcome(s, p, k));
    }
    for e in &v.conv {
        // Plain entries never change once written: memoize them so a streamed delta costs the
        // rows that changed, not the whole history. Cards read live thread state and are rebuilt.
        list = list.child(match e.kind.as_str() {
            "user" | "coordinator" | "system" => rune::memo(format!("entry:{}", e.n), (&e.text, k.dark), || entry(s, k, &slug, e)),
            _ => entry(s, k, &slug, e),
        });
    }
    // The coordinator's reply as it streams (`say` is first in the envelope so it renders live).
    // Before any text arrives the conversation shows nothing new: the strip is the one place
    // that says the coordinator is thinking (R3.9), and the composer shows Stop.
    let shown = v.stream_pace.visible(&v.stream);
    if v.busy && !shown.trim().is_empty() {
        list = list.child(col().key("conv-stream").w_full().child(crate::prose::markdown(k, shown, "conv-stream", false, true)));
    }

    let mut banners = col().w_full().max_w(COLUMN).gap(8.0);
    let mut any_banner = false;
    if let Some(problem) = s.cli_problem() {
        any_banner = true;
        let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-recheck");
        banners = banners.child(theme::banner(k, k.c.danger.icon, format!("Loom cannot reach the CLI ({problem}). Install it or sign in, then recheck."), Some(recheck)).key("banner-cli-missing"));
    }
    if p.status == ProjectStatus::Paused {
        any_banner = true;
        let sl = slug.clone();
        let resume = Button::new("Resume").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::Resume { slug: sl.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-resume");
        banners = banners.child(theme::banner(k, k.c.warning.icon, "This project is paused. Threads are stopped and new messages are refused.", Some(resume)).key("banner-paused"));
    }
    if let Some(stuck) = &v.stuck {
        any_banner = true;
        let sl = slug.clone();
        let restart = Button::new("Restart Claude").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RestartCoordinator { slug: sl.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-restart-btn");
        banners = banners.child(theme::banner(k, k.c.warning.icon, stuck.clone(), Some(restart)).key("banner-restart"));
    }

    let mut main = col().w_full().h_full().min_h(0.0);
    if any_banner {
        main = main.child(col().w_full().items_center().px(24.0).pt(12.0).pb(10.0).child(banners));
    }
    main.child(k.scroll_bar(col().key("conv").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).child(col().w_full().items_center().px(24.0).child(list))))
        .child(col().w_full().items_center().px(24.0).pb(16.0).gap(8.0).children(approvals(s, k, &slug)).child(composer(s, k, p, v.busy)))
}

/// Placement rule (supersedes Phase 2's "answerable in place"): a thread's request has one
/// home, the thread panel, where its live card is. Above the coordinator composer each open
/// request gets one read-only mirror line, derived from the same transcript item (same request
/// id, same status), that opens the thread: navigation, never a decision. Nothing here is ever
/// answered automatically.
fn approvals(s: &UiState, k: &Kit, slug: &str) -> Option<El> {
    let v = s.view()?;
    let mut lines = col().key("approvals").w_full().max_w(COLUMN).gap(6.0).role("list").label("Waiting on your answer in a thread");
    let mut any = false;
    for t in v.threads.iter().filter(|t| t.state == ThreadState::WaitingOnYou) {
        // A decision card is the exception to "navigation, never a decision": a question with
        // options can be answered here, because the answer is just the user's reply.
        if let Some(card) = v.transcripts.get(&t.id).and_then(|items| open_decision(items)) {
            any = true;
            lines = lines.child(theme::motion::appear(decision(k, slug, t, card), theme::motion::CARD));
        }
        for it in v.transcripts.get(&t.id).into_iter().flatten().filter(|i| i.kind == "permission" && i.status == "open") {
            any = true;
            let words = if it.tool == "AskUserQuestion" { format!("{} has a question: waiting on your answer in the thread", t.title) } else { format!("{} wants permission in {}: waiting on your answer in the thread", it.tool, t.title) };
            lines = lines.child(theme::motion::appear(mirror(k, format!("mirror:{}", it.id), &t.id, words), theme::motion::CARD));
        }
    }
    any.then_some(lines)
}

/// A thread's open decision card above the composer: who asks, the question, and its options.
fn decision(k: &Kit, slug: &str, t: &ThreadMeta, card: &TranscriptItem) -> El {
    let open = t.id.clone();
    let who = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::dot(k.c.warning.icon))
        .child(text(format!("{} asks", t.title)).font(k.ty.text_xsmall_medium).color(k.c.text_muted).grow(1.0).shrink())
        .child(
            Button::new("Open thread")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
                    tx.instant();
                    s.open_thread(&open);
                })
                .build(k)
                .key(format!("decision-open:{}", t.id)),
        );
    theme::card(k)
        .key(format!("decision-card:{}", t.id))
        .role("group")
        .label(format!("{} asks: {}", t.title, card.question))
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .child(who)
        .child(text(card.question.clone()).font(k.ty.body_medium).color(k.c.text_base).wrap())
        .child(crate::view::thread::decision_options(k, slug, &t.id, card, true))
}

/// One mirror line: the warning tone, no controls, one press opens the thread that asks.
fn mirror(k: &Kit, key: String, tid: &str, words: String) -> El {
    let open = tid.to_owned();
    let row = row()
        .key(key)
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .role("button")
        .label(format!("{words}. Open the thread"))
        .help("Open the thread to answer")
        .focusable(true)
        .child(theme::dot(k.c.warning.icon))
        .child(text(words).font(k.ty.small).color(k.c.warning.icon).wrap().grow(1.0).shrink())
        .child(rune::icon(&theme::THREAD, 14.0).color(k.c.warning.icon))
        .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
            // Thread switching never animates.
            tx.instant();
            s.open_thread(&open);
        });
    k.interactive(row.press_scale(theme::motion::PRESS_SCALE))
}

fn empty(s: &UiState, k: &Kit) -> El {
    let cli = match s.claude() {
        _ if !s.probed && s.clock > 8.0 => "Still starting. If macOS is asking whether Loom may access a folder or a removable volume, answer it: Loom is waiting on that.".to_owned(),
        _ if !s.probed => "Checking for the claude CLI…".to_owned(),
        Some(p) if p.usable() => format!("Using claude {} at {}", p.version.clone().unwrap_or_default(), p.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
        _ => "The claude CLI was not found or is not signed in. Loom drives your own signed-in CLI.".to_owned(),
    };
    col().key("empty").w_full().h_full().center().gap(14.0).padding(40.0).child(crate::dither::loom_illustration(132.0, 84.0, k.c.text_muted).key("empty-art")).child(text("Loom").font(k.ty.body_medium).color(k.c.text_base)).child(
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
            .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
            .key("empty-new"),
    )
    .child(text(cli).key("empty-cli").font(k.ty.text_xsmall).color(k.c.text_faint).wrap().max_w(460.0).align(rune::Align::Center))
}

fn welcome(s: &UiState, p: &Project, k: &Kit) -> El {
    // The first project ever created here: its name materialises through a dither veil, once.
    let mut name = row().key("conv-welcome-name").child(theme::heading(k, p.name.clone()));
    if let Some((_, start)) = s.materialize.as_ref().filter(|(slug, _)| *slug == p.slug) {
        let t = (((s.clock - start) / theme::motion::MATERIALIZE) as f32).clamp(0.0, 1.0);
        // Ease-out: the name is mostly there early and the last dots clear slowly.
        let cover = (1.0 - t).powi(2);
        name = name.child(crate::dither::veil(cover, k.c.bg_base, k.c.text_accent).key("conv-welcome-veil").pin(Some(-2.0), Some(-2.0), Some(-2.0), Some(-2.0)));
    }
    let mut c = col().key("conv-welcome").w_full().gap(6.0).py(24.0).child(name);
    if !p.goal.is_empty() {
        c = c.child(text(p.goal.clone()).font(k.ty.body).color(k.c.text_muted).wrap());
    }
    c.child(text("Ask a question to get an answer here, or describe work and it will be routed to a thread. Several tasks in one message become several threads.").font(k.ty.small).color(k.c.text_faint).wrap())
}

fn entry(s: &UiState, k: &Kit, slug: &str, e: &ConvEntry) -> El {
    let key = format!("entry:{}", e.n);
    match e.kind.as_str() {
        "user" => row().key(key).w_full().pl(56.0).justify_end().child(col().shrink().max_w(COLUMN * 0.82).px(14.0).py(9.0).radius(k.radius.lg).fill(k.c.layer_02).child(text(e.text.clone()).font(k.ty.body).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection()))),
        "coordinator" => col().key(key).w_full().selection_copy(|sel| Some(crate::prose::copied(sel.text()))).child(Markdown::new(crate::prose::whole_code(&e.text).0).selectable(true).on_link_tx(|_: &mut UiState, url, tx| drop(tx.open_url(url))).build(k)),
        "thread_card" => thread_card(s, k, key, e),
        "suggestions" => suggestions(k, slug, key, e),
        "todo_suggestions" => super::todos::suggestion_card(k, slug, key, e),
        "proposal" => proposal(k, slug, key, e),
        "route_choice" => route_choice(s, k, slug, key, e),
        "handoff_suggestion" => handoff_suggestion(s, k, slug, key, e),
        "fanout_card" => super::fanout::card(s, k, key, e),
        "fanout_suggestion" => super::fanout::suggestion(s, k, slug, key, e),
        // System lines ("Saved to memory: …") wrap within the column at every width.
        _ => row().key(key).w_full().child(text(e.text.clone()).font(k.ty.small).color(k.c.text_faint).wrap().grow(1.0).shrink().min_w(0.0)),
    }
}

/// A started thread, shown inline as a dispatch record (R3.10): what was started and what it
/// was asked, one press from the thread itself. Its live state is in the rail, never here.
fn thread_card(s: &UiState, k: &Kit, key: String, e: &ConvEntry) -> El {
    let tid = e.thread.clone().unwrap_or_default();
    let asked = asked(s, &tid, e);
    let open = tid.clone();
    let mut lines = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(row().w_full().gap(8.0).center_y().child(trunc::end(text(e.text.clone()).font(k.ty.ui_medium).color(k.c.text_base), e.text.clone()).grow(1.0).shrink()).child(theme::faint(k, tid.clone()).key(format!("thread-card:{tid}:id"))));
    if let Some(a) = asked {
        lines = lines.child(trunc::end(theme::faint(k, a.split_whitespace().collect::<Vec<_>>().join(" ")).key(format!("thread-card:{tid}:asked")), a));
    }
    let card = k.interactive(
        theme::card(k)
            .key(format!("thread-card:{tid}"))
            .role("button")
            .label(format!("Open thread {}", e.text))
            .focusable(true)
            .press_scale(theme::motion::PRESS_SCALE)
            .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
                // Thread switching never animates.
                tx.instant();
                s.open_thread(&open);
            })
            .child(row().w_full().px(14.0).py(10.0).gap(10.0).center_y().child(rune::icon(&theme::THREAD, 16.0).color(k.c.icon_muted)).child(lines)),
    );
    col().key(key).w_full().child(card)
}

/// What a thread was asked: the request recorded on its card, or (for a card written before
/// cards carried it) the first message in its transcript when that is loaded.
fn asked(s: &UiState, tid: &str, e: &ConvEntry) -> Option<String> {
    if !e.asked.trim().is_empty() {
        return Some(e.asked.trim().to_owned());
    }
    s.view().and_then(|v| v.transcripts.get(tid)).and_then(|items| items.iter().find(|i| i.kind == "user")).map(|i| i.text.trim().to_owned()).filter(|t| !t.is_empty())
}

fn suggestions(k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let pending = e.items.iter().filter(|i| i.started.is_none()).count();
    let mut card = theme::card(k).key(key).child(
        row().w_full().px(14.0).pt(12.0).pb(6.0).center_y().child(text("Suggested threads").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).children((pending > 1).then(|| {
            let sl = slug.to_owned();
            Button::new("Start all").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: None })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("suggest:{n}:start-all"))
        })),
    );
    if !e.text.is_empty() {
        card = card.child(row().w_full().px(14.0).pb(4.0).child(theme::faint(k, format!("Not started automatically: {}.", e.text)).wrap()));
    }
    for (i, item) in e.items.iter().enumerate() {
        let sl = slug.to_owned();
        let trailing = match &item.started {
            Some(tid) => theme::pill(k, format!("Started {tid}"), k.c.text_muted),
            None => theme::icon_button(k, &theme::ARROW, format!("Start: {}", item.title))
                .variant(IconButtonVariant::Ghost)
                .on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: Some(i) }))
                .build()
                .key(format!("suggest:{n}:start:{i}")),
        };
        card = card.child(
            row()
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .transition(rune::Transition::opacity())
                .transition_motion(theme::motion::ease_out(theme::motion::CARD), theme::motion::ease_out(theme::motion::CARD * theme::motion::EXIT_RATIO))
                .enter_delay(theme::motion::stagger(i))
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(col().grow(1.0).shrink().gap(2.0).child(text(item.title.clone()).font(k.ty.ui).color(k.c.text_base).wrap()).child(trunc::end_lines(theme::faint(k, item.prompt.replace('\n', " ")), item.prompt.clone(), 3)))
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
                .child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: d.clone(), entry: n, apply: false })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("proposal:{n}:dismiss")))
                .child(Button::new("Apply").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: a.clone(), entry: n, apply: true })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("proposal:{n}:apply")))
        }
        other => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, if other == "applied" { "Applied" } else { "Dismissed" })),
    };
    card = card.child(footer);
    card
}

/// The coordinator may only *suggest* that a thread continue on the other provider; the user
/// continues it or dismisses the card.
fn handoff_suggestion(s: &UiState, k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let tid = e.thread.clone().unwrap_or_default();
    let t = s.thread(&tid);
    let title = t.map(|t| t.title.clone()).unwrap_or_else(|| tid.clone());
    // `now` is the provider the thread is on as the card is drawn.
    let (now, to) = match t {
        Some(t) => (t.provider.clone(), loom_core::handoff::other_provider(&t.provider).to_owned()),
        None => (String::new(), String::new()),
    };
    let heading = if to.is_empty() || e.status != "open" { format!("Suggested handoff: {title}") } else { format!("Suggested: continue {title} on {to}") };
    let mut card = theme::card(k)
        .key(key)
        .child(col().key(format!("hsuggest:{n}")).role("group").label(heading.clone()).w_full().px(14.0).pt(12.0).pb(6.0).gap(4.0).child(text(heading).font(k.ty.ui_medium).color(k.c.text_base).wrap()).child(theme::faint(k, e.text.clone()).wrap()));
    let footer = match e.status.as_str() {
        "open" => {
            let block = t.and_then(|t| s.handoff_block(t)).or_else(|| t.is_none().then(|| "That thread no longer exists.".to_owned()));
            let (c, d, th) = (slug.to_owned(), slug.to_owned(), tid.clone());
            let mut r = row().w_full().px(14.0).pb(12.0).gap(8.0).center_y();
            r = r.child(match &block {
                Some(why) => text(why.clone()).key(format!("hsuggest:{n}:reason")).font(k.ty.text_xsmall).color(k.c.warning.icon).wrap().grow(1.0).shrink(),
                None => theme::faint(k, format!("Nothing happens until you choose. The thread keeps its worktree and checkpoints and continues on {to} with a handoff packet.")).wrap().grow(1.0).shrink(),
            });
            r.child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::DismissCard { slug: d.clone(), entry: n })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("hsuggest:{n}:dismiss")))
                .child(
                    Button::new(if to.is_empty() { "Continue".to_owned() } else { format!("Continue on {to}") })
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .disabled(block.is_some())
                        .on_press(move |s: &mut UiState| s.send(Command::Handoff { slug: c.clone(), tid: th.clone(), to: None }))
                        .build(k)
                        .press_scale(crate::theme::motion::PRESS_SCALE)
                        .key(format!("hsuggest:{n}:continue")),
                )
        }
        "done" => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, format!("Handed off{}", if now.is_empty() { String::new() } else { format!("; {title} is on {now} now") }))),
        _ => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Dismissed")),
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
        .child(Button::new("Answer here").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: a.clone(), entry: n, choice: Route::AnswerHere })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:answer")))
        .child(Button::new("New thread").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: b.clone(), entry: n, choice: Route::NewThread })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:new")));
    let open: Vec<&ThreadMeta> = s.view().map(|v| v.threads.iter().filter(|t| t.state != ThreadState::Resolved).collect()).unwrap_or_default();
    if !open.is_empty() {
        buttons = buttons.child(Button::new("Existing thread…").variant(ButtonVariant::Outline).control_size(ControlSize::Small).expanded(picking).on_press(move |s: &mut UiState| s.route_pick = if s.route_pick == Some(n) { None } else { Some(n) }).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:existing")));
    }
    card = card.child(buttons);
    if picking {
        for t in open {
            let (sl, tid) = (slug.to_owned(), t.id.clone());
            card = card.child(
                k.interactive(row().w_full().px(14.0).py(7.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).role("button").label(format!("Send to {}", t.title)).focusable(true).child(theme::dot(theme::state_color(k, t.display_state()))).child(trunc::end(text(t.title.clone()).font(k.ty.small).color(k.c.text_base), t.title.clone()).grow(1.0).shrink()).child(theme::faint(k, t.id.clone())))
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
    // One rule, carried by the button: its label is what Enter does in this state, its tooltip
    // what Enter and the modifiers do (R4.12). Mid-turn Stop sits beside it.
    let ctl = crate::compose::coordinator_send(busy, crate::compose::coordinator_blocked(paused));
    let mode = ctl.mode;
    let can_send = !s.draft.text.trim().is_empty() && ctl.blocked.is_none();
    let send = send_button(k, &ctl, can_send, "composer-send", move |s: &mut UiState| s.submit(mode));
    let stop = busy.then(|| {
        let slug = p.slug.clone();
        theme::icon_button(k, &theme::STOP, "Stop the coordinator's turn").variant(IconButtonVariant::Neutral).on_press(move |s: &mut UiState| s.send(Command::StopCoordinator { slug: slug.clone() })).build().key("composer-stop")
    });
    let hint = if paused { "Paused".to_owned() } else { format!("{} · {} effort", p.coordinator.model, p.coordinator.effort) };
    let composer = col()
        .key("composer")
        .w_full()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .radius(k.radius.lg)
        // The prompt picker opens as wide as the composer it was summoned from.
        .on_layout(|s: &mut UiState, r: [f32; 4]| s.composer_w = r[2])
        .child(
            TextArea::new(&s.draft)
                .label("Message")
                .placeholder(if paused { "Resume the project to send messages" } else { "Ask a question, or describe work to hand off…" })
                .plain()
                .width(None)
                .auto_grow(1, 8)
                .disabled(paused)
                .on_edit(|s: &mut UiState| &mut s.draft)
                // Enter sends what the button says.
                .on_submit(move |s: &mut UiState, _: &mut Tx| s.submit(mode))
                // Cmd+Enter interrupts and sends; Option+Enter queues.
                .on_key(|s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx| match crate::compose::send_mode(ev) {
                    Some(mode) => {
                        s.submit(mode);
                        true
                    }
                    // Cmd+P: the prompt library, for this composer.
                    None if ev.is_command('p') && !ev.mods.shift => {
                        super::prompts::toggle_from_keyboard(s, super::prompts::Target::Coordinator, tx);
                        true
                    }
                    None => false,
                })
                .build(k)
                .key("composer-input"),
        )
        .child(
            row()
                .key("composer-actions")
                .w_full()
                .px(10.0)
                .pb(8.0)
                .gap(6.0)
                .center_y()
                .child(super::prompts::library_button(k, super::prompts::Target::Coordinator, paused))
                // The model line gives way first when the pane is narrow; the controls never do.
                .child(trunc::end(theme::faint(k, hint.clone()).key("composer-model"), hint).shrink().min_w(0.0))
                .child(spacer())
                .children((!p.repos.is_empty()).then(|| fanout_button(k, paused)))
                .children(stop)
                .child(send),
        );
    let held = s.view().map(|v| v.held.as_slice()).unwrap_or(&[]);
    let mut out = col().w_full().max_w(COLUMN).gap(6.0);
    if !held.is_empty() {
        // Messages waiting for the coordinator's turn to end: listed, each removable.
        let mut q = col().key("composer-queue").w_full().gap(4.0).role("list").label("Queued messages");
        for h in held {
            let (sl, id) = (p.slug.clone(), h.id);
            q = q.child(theme::motion::appear(
                queued_row(k, &h.text, format!("cqueue:{id}"), None, theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Remove queued message").small().on_press(move |s: &mut UiState| s.send(Command::RemoveQueued { slug: sl.clone(), tid: None, id })).build().key(format!("cqueue:{id}:remove"))),
                theme::motion::POPOVER,
            ));
        }
        out = out.child(q);
    }
    out.child(composer)
}

/// A composer's send control: the word for what Enter does now, the send icon, and the tooltip
/// that says what Enter and the modifiers do (or why nothing can be sent).
pub fn send_button(k: &Kit, ctl: &crate::compose::SendControl, enabled: bool, key: &str, press: impl Fn(&mut UiState) + 'static) -> El {
    Button::new(ctl.label).variant(ButtonVariant::Submit).control_size(ControlSize::Small).icon(&theme::SEND).disabled(!enabled).help(ctl.tooltip.clone()).on_press(press).build(k).press_scale(theme::motion::PRESS_SCALE).key(key.to_owned())
}

/// "Fan out": several attempts at one prompt, compared side by side (opens the dialog).
fn fanout_button(k: &Kit, paused: bool) -> El {
    Button::new("Fan out")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(paused)
        .help("Run several attempts at one prompt, each in its own worktree, and pick the best")
        .on_press_tx(|s: &mut UiState, tx: &mut Tx| super::fanout::open(s, tx))
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("fanout-open")
}

/// One queued message in a composer's queue: the word "Queued", the text, and its controls.
pub fn queued_row(k: &Kit, body: &str, key: String, send_now: Option<El>, remove: El) -> El {
    let text_key = format!("{key}:text");
    row()
        .key(key)
        .w_full()
        .h(30.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .role("listitem")
        .child(text("Queued").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap())
        .child(trunc::end(text(body.replace('\n', " ")).key(text_key).font(k.ty.small).color(k.c.text_base), body.to_owned()).grow(1.0).shrink())
        .children(send_now)
        .child(remove)
}
