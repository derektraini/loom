//! One thread, opened in the Overview pane: transcript, tool pills, permission cards, its own
//! composer (which bypasses the coordinator), Stop, and the resolve / review menu.

use crate::state::{Screen, ThreadTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, PermChoice};
use loom_core::model::*;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Menu, MenuItem, TextArea};

pub fn view(s: &UiState, k: &Kit, tid: &str, layer: &mut Vec<El>) -> El {
    let (Some(t), Some(v), Some(p)) = (s.thread(tid), s.view(), s.project()) else { return col() };
    let slug = p.slug.clone();
    let working = t.state == ThreadState::Working;

    let back = theme::icon_button(k, &theme::BACK, "Back to threads")
        .on_press_tx(|s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            s.open_thread = None;
        })
        .build()
        .key("thread-back");
    let menu_key = format!("thread-menu:{tid}");
    let trigger = theme::icon_button(k, &theme::DOTS, "Thread actions")
        .expanded(s.open_menu.as_deref() == Some(menu_key.as_str()))
        .on_press({
            let mk = menu_key.clone();
            move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }
        })
        .build()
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
        menu = menu.item(MenuItem::new("Mark done").key("thread-menu-resolve").disabled(working).on_select(move |s: &mut UiState| {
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
    // Continue on the other provider, in place. Disabled with the reason when it cannot.
    let other = s.handoff_target(&t.provider);
    let block = s.handoff_block(t, other);
    let additional = s.probes.iter().filter(|p| p.usable() && p.provider != other && p.provider != t.provider).map(|p| p.provider.as_str());
    for target in std::iter::once(other).chain(additional) {
        let target = target.to_owned();
        let block = s.handoff_block(t, &target);
        let (sl, th) = (slug.clone(), tid.to_owned());
        let why = block.clone().unwrap_or_else(|| format!("Same thread, worktree and checkpoints; a fresh {target} session is briefed with a handoff packet."));
        menu = menu.item(MenuItem::new(format!("Continue on {target}")).key(if target == other { "thread-menu-handoff".to_owned() } else { format!("thread-menu-handoff-{target}") }).disabled(block.is_some() || t.state == ThreadState::Resolved).description(why).on_select(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::Handoff { slug: sl.clone(), tid: th.clone(), to: Some(target.clone()) });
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

    // The thread's identity in its own surface: it wraps to two lines before it is cut.
    let mut head = row().w_full().px(8.0).pt(10.0).pb(6.0).gap(4.0).center_y().child(back).child(trunc::wrap(text(t.title.clone()).key("thread-title").font(k.ty.ui_medium).color(k.c.text_base), t.title.clone()).grow(1.0).shrink());
    if working {
        let (sl, th) = (slug.clone(), tid.to_owned());
        head = head.child(Button::new("Stop").variant(ButtonVariant::Outline).control_size(ControlSize::Small).icon(&theme::STOP).on_press(move |s: &mut UiState| s.send(Command::StopThread { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("thread-stop"));
    }
    head = head.child(menu);

    // "t-0002 · opus · <branch>": the id and the model never shrink; only the branch is cut, in
    // the middle, where branches are alike. The repository is the project's, so it is not said.
    let place = match (&t.repo, &t.branch) {
        (Some(_), Some(b)) => b.clone(),
        (Some(_), None) => "no worktree".to_owned(),
        _ => "research".to_owned(),
    };
    let model = if t.provider == "codex" && t.model.is_empty() { "Codex default" } else { t.model.as_str() };
    let ids = row()
        .key("thread-meta")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(4.0)
        .center_y()
        .label(format!("{} · {model} · {place}", t.id))
        .child(theme::faint(k, t.id.clone()).key("thread-meta-id").nowrap())
        .child(theme::faint(k, "·").nowrap().a11y_hidden())
        .child(theme::faint(k, model.to_owned()).key("thread-meta-model").nowrap())
        .child(theme::faint(k, "·").nowrap().a11y_hidden())
        .child(trunc::middle(theme::faint(k, place.clone()).key("thread-meta-place"), place).shrink());
    let mut meta = row().w_full().px(14.0).pb(8.0).gap(8.0).center_y().child(theme::pill(k, theme::state_pill(k, t).0, theme::state_pill(k, t).1).key("thread-state")).child(spacer());
    if t.provider == "pi" {
        // pi has no per-tool permission prompts: its threads run unattended.
        meta = meta.child(theme::pill(k, format!("{} · unattended", t.provider), k.c.text_muted).key("thread-unattended").help("This provider has no per-tool permission prompts. The thread runs without asking."));
    }
    if let Some(pr) = &t.pr {
        meta = meta.child(super::review::pr_pill(k, pr).key("thread-pr"));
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
                .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                .key("thread-review"),
        );
    }
    // The id line has a row to itself, under the title: sharing one with the state pill and
    // Review left the branch a dozen characters at the standard width.
    let mut top = col().w_full().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).child(head).child(row().w_full().px(14.0).pb(6.0).child(ids)).child(meta);
    let trail = t.provider_trail();
    if trail.len() > 1 {
        // The providers this thread has run on, oldest first. On its own line: the row above is
        // already full (state, id, model, place, the provider pill, Review).
        let words = trail.join(", then ");
        top = top.child(row().w_full().px(14.0).pb(8.0).child(trunc::end(theme::faint(k, format!("Ran on {words}")).key("thread-trail").label(format!("Ran on {words}")), format!("Ran on {words}"))));
    }
    top = top.children(super::import::thread_note(s, k, t));
    // A park has its own, fuller line below; the bare reason would only repeat it.
    if !t.reason.is_empty() && t.imported.as_ref().is_none_or(|i| !i.read_only) && t.limit_park.is_none() && matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Queued | ThreadState::Idle) {
        top = top.child(row().w_full().px(14.0).pb(8.0).child(text(t.reason.clone()).key("thread-reason").font(k.ty.small).color(if t.state == ThreadState::WaitingOnYou { k.c.warning.icon } else { k.c.text_muted }).wrap()));
    }
    if matches!(t.state, ThreadState::Failed | ThreadState::Stopped) && t.imported.as_ref().is_none_or(|i| !i.read_only) {
        // Failed or stopped: say why, and offer to pick the same session up where it ended.
        let failed = t.state == ThreadState::Failed;
        let why = if t.reason.is_empty() { (if failed { "The turn failed." } else { "Stopped." }).to_owned() } else { t.reason.clone() };
        let words = format!("{why} Resume continues the same session; nothing was re-sent.");
        let (sl, th) = (slug.clone(), tid.to_owned());
        top = top.child(
            row()
                .w_full()
                .px(14.0)
                .pb(8.0)
                .gap(10.0)
                .center_y()
                .child(text(words).key("thread-halt").font(k.ty.small).color(if failed { k.c.danger.icon } else { k.c.text_muted }).wrap().grow(1.0).shrink())
                .child(Button::new("Resume").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ResumeThread { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("thread-resume")),
        );
    }
    if let Some(park) = t.limit_park.as_ref().filter(|_| t.state == ThreadState::WaitingOnYou) {
        // Parked on a usage limit: say when it resumes, or exactly that it will not by itself.
        let now = s.now();
        let mut words = match (park.resets_at, park.auto) {
            (Some(r), true) if r > now => format!("Parked on the usage limit. Loom resumes it automatically shortly after {} (in {}).", loom_core::schedule::format_local(r), crate::strip::countdown(r - now)),
            (Some(_), true) => "Parked on the usage limit. The limit has reset: resuming now.".to_owned(),
            (Some(r), false) => format!("Parked on the usage limit, which resets {}. Manual resume only: press Resume when you are ready.", loom_core::schedule::format_local(r)),
            (None, _) => "Parked on the usage limit. No reset time was reported, so this is manual resume only: press Resume once your limit has reset.".to_owned(),
        };
        if t.provider == "pi" && park.resets_at.is_none() {
            words.push_str(&format!(" ({} does not report when its limit resets.)", t.provider));
        }
        let (sl, th) = (slug.clone(), tid.to_owned());
        top = top.child(
            row().w_full().px(14.0).pb(8.0).gap(10.0).center_y().child(text(words).key("thread-park").font(k.ty.small).color(k.c.text_muted).wrap().grow(1.0).shrink()).child(Button::new("Resume now").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ContinueAfterLimit { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("thread-continue")),
        );
        // Or hand the pending turn to the other provider instead of waiting for the reset.
        let (sl, th) = (slug.clone(), tid.to_owned());
        let mut alt = row().w_full().px(14.0).pb(8.0).gap(10.0).center_y().child(
            Button::new(format!("Continue on {other}"))
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .disabled(block.is_some())
                .help(format!("Hand this thread and its interrupted turn to {other}. Nothing more is sent to {}.", t.provider))
                .on_press(move |s: &mut UiState| s.send(Command::Handoff { slug: sl.clone(), tid: th.clone(), to: Some(other.to_owned()) }))
                .build(k)
                .press_scale(crate::theme::motion::PRESS_SCALE)
                .key("thread-handoff"),
        );
        alt = alt.child(match &block {
            Some(why) => text(why.clone()).key("thread-handoff-reason").font(k.ty.text_xsmall).color(k.c.warning.icon).wrap().grow(1.0).shrink(),
            None => theme::faint(k, format!("instead of waiting: {other} takes the interrupted turn over, with a handoff packet.")).key("thread-handoff-reason").wrap().grow(1.0).shrink(),
        });
        top = top.child(alt);
    }

    if t.archived {
        // An archived fan-out candidate: it refuses messages until it is reopened.
        let (sl, th) = (slug.clone(), tid.to_owned());
        let reopen = Button::new("Reopen").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::ReopenThread { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("thread-archived-reopen");
        top = top.child(row().w_full().px(14.0).pb(8.0).child(theme::banner(k, k.c.text_muted, "Archived: another attempt of its fan-out was picked. Its worktree was removed; its branch, transcript and checkpoints are kept. Reopen it to continue it as an ordinary thread.", Some(reopen)).key("thread-archived")));
    }
    let items = v.transcripts.get(tid).map(Vec::as_slice).unwrap_or(&[]);
    let mut list = col().key("thread-list").w_full().px(14.0).py(12.0).gap(10.0);
    // Queued and removed messages are not part of the conversation yet (or ever): the queue sits
    // by the composer.
    // Paths in tool rows read relative to the thread's worktree (or the
    // project's repositories); outside them the home folder is "~".
    let (roots, home) = (trunc::thread_roots(Some(p), &t.cwd), trunc::home(s.fixture));
    let open_card = if t.state == ThreadState::WaitingOnYou { open_decision(items).map(|i| i.n) } else { None };
    for it in items.iter().filter(|i| !(i.kind == "user" && matches!(i.status.as_str(), "queued" | "removed"))) {
        // A tool row is a record, so its paths read relative. A permission request is a decision:
        // the card shows exactly what will run, absolute paths and all.
        let shown = if it.kind == "tool" { trunc::display_path(&it.detail, &roots, &home) } else { String::new() };
        // Everything but an open permission card is settled text: memoize by content.
        list = list.child(match it.kind.as_str() {
            "permission" if it.tool == "AskUserQuestion" => question(s, k, &slug, tid, format!("item:{}", it.n), it),
            "permission" => permission(k, &slug, tid, format!("item:{}", it.n), it, t.provider == "codex"),
            "handoff" => handoff(s, k, tid, it),
            _ => {
                let live = open_card == Some(it.n);
                rune::memo(format!("item:{}", it.n), (&it.text, &it.status, &it.detail, &shown, k.dark, live, it.picked), || item(k, &slug, tid, it, &shown, live))
            }
        });
    }
    let stream = v.streams.get(tid).map(String::as_str).unwrap_or("");
    if !stream.trim().is_empty() {
        list = list.child(col().key("thread-stream").w_full().child(crate::prose::markdown(k, stream, "thread-stream", true, true)));
    } else if working {
        // Never a bare spinner: the dither field with the words for the real event in flight.
        let doing = v.activity.iter().find(|a| a.tid == tid).map(|a| a.action.clone()).unwrap_or_else(|| "starting".to_owned());
        let mut doing = doing;
        if let Some(c) = doing.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        list = list.child(row().key("thread-working").gap(10.0).center_y().child(crate::dither::field(live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, format!("{doing}…"))));
    }

    let paused = p.status != ProjectStatus::Active || t.archived;
    // One rule, carried by the button (R4.12): "Send" idle, "Steer" mid-turn ("Queue" for a
    // provider that cannot steer); the tooltip says what Enter and the modifiers do.
    let ctl = crate::compose::thread_send(working, &t.provider, crate::compose::thread_blocked(p.status != ProjectStatus::Active, t.archived));
    let mode = ctl.mode;
    let can_send = !s.thread_draft.text.trim().is_empty() && ctl.blocked.is_none();
    let send = super::conversation::send_button(k, &ctl, can_send, "thread-composer-send", move |s: &mut UiState| s.submit_thread(mode));
    let composer = col()
        .key("thread-composer")
        .w_full()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .radius(k.radius.lg)
        // The prompt picker opens as wide as the composer it was summoned from.
        .on_layout(|s: &mut UiState, r: [f32; 4]| s.thread_composer_w = r[2])
        .child(
            TextArea::new(&s.thread_draft)
                .label("Message to thread")
                .placeholder(if t.archived { "Reopen this thread to send it messages" } else if working { "Steer this thread…" } else { "Message this thread directly…" })
                .plain()
                .width(None)
                .auto_grow(1, 6)
                .disabled(paused)
                .on_edit(|s: &mut UiState| &mut s.thread_draft)
                // Enter sends what the button says.
                .on_submit(move |s: &mut UiState, _: &mut Tx| s.submit_thread(mode))
                // Cmd+Enter interrupts and sends; Option+Enter queues.
                .on_key(|s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx| match crate::compose::send_mode(ev) {
                    Some(mode) => {
                        s.submit_thread(mode);
                        true
                    }
                    // Cmd+P: the prompt library, for this composer.
                    None if ev.is_command('p') && !ev.mods.shift => {
                        super::prompts::toggle_from_keyboard(s, super::prompts::Target::Thread, tx);
                        true
                    }
                    None => false,
                })
                .build(k)
                .key("thread-composer-input"),
        )
        .child(row().key("thread-composer-actions").w_full().px(10.0).pb(8.0).gap(6.0).center_y().child(super::prompts::library_button(k, super::prompts::Target::Thread, paused)).child(spacer()).child(send));

    let composer = super::import::read_only_composer(s, k, t).unwrap_or(composer);
    let cps = v.checkpoints.get(tid);
    let n_cps = cps.map_or(0, |c| c.items.len());
    let tabs = rune_kit::SegmentedControl::new(&["Conversation".to_owned(), if n_cps > 0 { format!("Checkpoints {n_cps}") } else { "Checkpoints".to_owned() }], Some(if s.thread_tab == ThreadTab::Chat { 0 } else { 1 }))
        .label("Thread view")
        .width(None)
        .as_tabs()
        .on_pick(|s: &mut UiState, i, _| s.thread_tab = if i == 0 { ThreadTab::Chat } else { ThreadTab::Checkpoints })
        .build(k)
        .key("thread-tabs");
    let body = match s.thread_tab {
        ThreadTab::Chat => k.scroll_bar(col().key("thread-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).child(list)),
        ThreadTab::Checkpoints => checkpoints(s, k, tid, cps, working, layer),
    };
    col()
        .key("thread")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(top)
        .child(col().w_full().px(12.0).py(8.0).child(tabs))
        .child(body)
        .child(col().w_full().px(12.0).pb(10.0).pt(4.0).gap(6.0).children(queue(k, &slug, tid, items, working)).child(composer))
}

/// The checkpoint list: one row per ended turn (and per revert), newest first. Each row but the
/// Start row has one Revert control opening a menu anchored to it (files / chat / both, an
/// option that cannot apply disabled with its reason). A revert is checkpointed before it
/// happens, so its own row is the undo.
fn checkpoints(s: &UiState, k: &Kit, tid: &str, list: Option<&crate::state::CheckpointList>, working: bool, layer: &mut Vec<El>) -> El {
    use loom_core::checkpoint::RevertWhat;
    let now = s.now();
    let mut c = col().key("checkpoints").w_full().px(14.0).pb(12.0).gap(10.0);
    c = c.child(theme::faint(k, "Every turn ends with a checkpoint of this thread's files and chat. A revert is checkpointed first, so it can be undone.").wrap());
    if let Some(note) = list.and_then(|l| l.files_note.as_ref()) {
        c = c.child(text(note.clone()).key("checkpoints-note").font(k.ty.text_xsmall).color(k.c.warning.icon).wrap());
    }
    if let Some(b) = s.view().and_then(|v| v.revert_blocked.as_ref()).filter(|b| b.tid == tid) {
        c = c.child(theme::motion::appear(blocked(s, k, b), theme::motion::CARD));
    }
    let items = list.map(|l| l.items.as_slice()).unwrap_or(&[]);
    if items.is_empty() {
        return c.child(col().key("checkpoints-empty").w_full().py(24.0).center().gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(theme::muted(k, "No checkpoints yet. The first one is taken when the thread starts.")));
    }
    let files_ok = list.is_some_and(|l| l.files_note.is_none());
    for cp in items.iter().rev() {
        let title = match cp.kind.as_str() {
            "start" => "Start".to_owned(),
            "import" => "Imported".to_owned(),
            "before_revert" => "Before a revert".to_owned(),
            _ => format!("Turn {}", cp.turn),
        };
        let mut head = row().w_full().gap(8.0).center_y().child(text(title.clone()).font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(theme::faint(k, ago(now, cp.ts)).nowrap()).child(spacer());
        // The count belongs to a turn: what that turn changed since the checkpoint before it.
        if cp.oid.is_some() && cp.kind == "turn" {
            head = head.child(theme::pill(k, loom_core::words::phrase(cp.files_changed as usize, "file", "changed"), k.c.text_muted).key(format!("checkpoint:{}:changed", cp.id)));
        }
        // Going back to the very start is not a revert anyone means: the Start row has none.
        if cp.kind != "start" {
            let files_why = if !files_ok {
                Some("This thread's files are not checkpointed".to_owned())
            } else if cp.oid.is_none() {
                Some("No file snapshot at this checkpoint".to_owned())
            } else {
                None
            };
            let busy_why = working.then(|| "The thread is working: stop it or wait for the turn to end".to_owned());
            let menu_key = format!("checkpoint-menu:{}", cp.id);
            let open = s.open_menu.as_deref() == Some(menu_key.as_str());
            let trigger = Button::new("Revert")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .expanded(open)
                .help(format!("Revert this thread to {}", title.to_lowercase()))
                .on_press({
                    let mk = menu_key.clone();
                    move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("checkpoint:{}:revert", cp.id));
            let item = |label: &'static str, what: RevertWhat, suffix: &str, why: Option<String>, does: &str, warn: bool| {
                let (th, id) = (tid.to_owned(), cp.id);
                let said = why.clone().unwrap_or_else(|| does.to_owned());
                let mut it = MenuItem::new(if warn { String::new() } else { label.to_owned() }).key(format!("checkpoint:{}:{suffix}", cp.id)).a11y_label(if warn { format!("{label}, {said}") } else { label.to_owned() }).disabled(why.is_some());
                if warn {
                    // "Revert both" undoes the most: its words take the warning colour (the kit's
                    // item has danger ink only), its second line laid out as the others'.
                    let ink = if why.is_some() { k.c.text_faint } else { k.c.warning.icon };
                    it = it.lead(col().gap(2.0).child(text(label).key(format!("checkpoint:{}:{suffix}:label", cp.id)).font(k.ty.ui_compact).color(ink)).child(text(said).font(k.ty.small).color(k.c.text_faint)))
                        // An empty description gives the row the two-line height the others have.
                        .description(String::new());
                } else {
                    it = it.description(said);
                }
                it.on_select(move |s: &mut UiState| {
                    s.open_menu = None;
                    s.revert(&th, id, what);
                })
            };
            let menu = Menu::new(menu_key.clone())
                .label(format!("Revert to {}", title.to_lowercase()))
                .trigger(trigger)
                .open(open)
                .placement(rune_kit::Placement::BottomEnd)
                .min_width(220.0)
                .on_close(|s: &mut UiState| s.open_menu = None)
                .item(item("Revert files", RevertWhat::Files, "files", busy_why.clone().or(files_why.clone()), "Files only; the chat stays", false))
                .item(item("Revert chat", RevertWhat::Chat, "chat", busy_why.clone(), "Chat only; the files stay", false))
                .item(item("Revert both", RevertWhat::Both, "both", busy_why.or(files_why), "Files and chat", true));
            head = head.child(anchored_menu(k, menu, layer));
        }
        c = c.child(
            theme::card(k)
                .key(format!("checkpoint:{}", cp.id))
                .role("group")
                .label(format!("{title}: {}", cp.summary))
                .child(col().w_full().px(12.0).pt(10.0).pb(10.0).gap(4.0).child(head).child(trunc::end_lines(text(cp.summary.clone()).font(k.ty.small).color(k.c.text_muted), cp.summary.clone(), 2))),
        );
    }
    k.scroll_bar(col().key("checkpoints-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(c))
}

/// "4m ago", or "just now" (never "just now ago").
fn ago(now: i64, then: i64) -> String {
    let a = theme::age(now, then);
    if a == "just now" { a } else { format!("{a} ago") }
}

/// Build a kit menu whose surface enters with the house appear motion (scale from 0.95 and
/// fade, the popover token), growing from the corner nearest its trigger: the kit's own menu
/// lands at once.
fn anchored_menu(k: &Kit, menu: Menu, layer: &mut Vec<El>) -> El {
    let mut own = Vec::new();
    let trigger = menu.build(k, &mut own);
    if let Some(surface) = own.pop() {
        own.push(theme::motion::appear(surface, theme::motion::POPOVER).origin(1.0, 0.0));
    }
    layer.extend(own);
    trigger
}

/// A revert the hub stopped. Files changed outside the thread: one sentence and what to do,
/// with the hub's full explanation and the file names behind "Details". Any other reason is
/// already one plain sentence and is shown as it is.
fn blocked(s: &UiState, k: &Kit, b: &crate::state::RevertBlock) -> El {
    if b.changed.is_empty() {
        return theme::banner(k, k.c.warning.icon, b.text.clone(), None).key("checkpoints-blocked");
    }
    let open = s.revert_details;
    let details = Button::new("Details")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .expanded(open)
        .help("What changed and why nothing was reverted")
        .on_press(|s: &mut UiState| s.revert_details = !s.revert_details)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("checkpoints-blocked-details");
    let mut c = col().key("checkpoints-blocked").w_full().gap(6.0).child(theme::banner(k, k.c.warning.icon, "Files changed outside this thread since its last turn. Commit or move them, then revert.", Some(details)));
    if open {
        let mut more = col().key("checkpoints-blocked-more").w_full().px(14.0).gap(4.0).child(text(b.text.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
        // The explanation names the first five; past that, every file is listed here.
        if b.changed.len() > 5 {
            for (i, f) in b.changed.iter().enumerate() {
                more = more.child(trunc::middle(text(f.clone()).key(format!("checkpoints-blocked-file:{i}")).font(k.ty.mono).color(k.c.text_muted), f.clone()));
            }
        }
        c = c.child(theme::motion::appear(more, theme::motion::POPOVER));
    }
    c
}

/// The thread's queued messages: each waits for the turn in flight to end. They can be removed,
/// or sent at once. After a stop or an error they stay here until sent or removed.
fn queue(k: &Kit, slug: &str, tid: &str, items: &[TranscriptItem], working: bool) -> Option<El> {
    let queued: Vec<&TranscriptItem> = items.iter().filter(|i| i.kind == "user" && i.status == "queued").collect();
    if queued.is_empty() {
        return None;
    }
    let mut q = col().key("thread-queue").w_full().gap(4.0).role("list").label("Queued messages");
    for it in queued {
        let n = it.n;
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let send = Button::new(if working { "Steer now" } else { "Send now" }).variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::SendQueuedNow { slug: sl.clone(), tid: th.clone(), id: n })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("tqueue:{n}:send"));
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let remove = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Remove queued message").small().on_press(move |s: &mut UiState| s.send(Command::RemoveQueued { slug: sl.clone(), tid: Some(th.clone()), id: n })).build().key(format!("tqueue:{n}:remove"));
        q = q.child(theme::motion::appear(super::conversation::queued_row(k, &it.text, format!("tqueue:{n}"), Some(send), remove), theme::motion::POPOVER));
    }
    if !working {
        q = q.child(theme::faint(k, "Held: the last turn did not finish normally. Send or remove them; they also go after the next turn that completes.").wrap());
    }
    Some(q)
}

/// The dither frame for an inline "working" indicator: the strip's live field, or its still
/// picture under Reduce Motion.
pub fn live_frame(s: &UiState) -> crate::dither::Frame {
    if s.reduced_motion.get() { s.field.still_frame() } else { s.field.frame() }
}

/// A handoff in the thread: being prepared (the dither field and words), done (who wrote the
/// summary, and the packet one click away), or why it did not happen.
fn handoff(s: &UiState, k: &Kit, tid: &str, it: &TranscriptItem) -> El {
    let key = format!("item:{}", it.n);
    let (from, to) = (it.id.as_str(), it.tool.as_str());
    let inner = match it.status.as_str() {
        "preparing" => row().key(format!("handoff:{}", it.n)).gap(10.0).center_y().child(crate::dither::field(live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, if it.detail == "new thread" { format!("Preparing a new thread on {to}…") } else { format!("Preparing the handoff to {to}…") })),
        "done" => {
            // Two lines (R3.11): what this is, then where it went and who wrote the summary, from
            // the event's own fields. The thread's name is in the panel header already.
            let (heading, subline) = loom_core::handoff::card_lines(from, to, &it.detail);
            let open_key = format!("{tid}:{}", it.n);
            let open = s.packets_open.contains(&open_key);
            let toggle = Button::new(if open { "Hide packet" } else { "Show packet" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .expanded(open)
                .help("What the new session was told: the project instructions, the summary and the last turns")
                .on_press(move |s: &mut UiState| {
                    if !s.packets_open.remove(&open_key) {
                        s.packets_open.insert(open_key.clone());
                    }
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("handoff:{}:toggle", it.n));
            let mut c = theme::card(k)
                .key(format!("handoff:{}", it.n))
                .role("group")
                .label(format!("{heading}. {subline}"))
                .child(row().w_full().px(12.0).pt(10.0).gap(8.0).center_y().child(rune::icon(&theme::THREAD, 14.0).color(k.c.icon_muted)).child(text(heading).key(format!("handoff:{}:title", it.n)).font(k.ty.ui_medium).color(k.c.text_base).grow(1.0).shrink()).child(toggle))
                .child(row().w_full().px(12.0).pl(12.0 + 14.0 + 8.0).pt(2.0).pb(10.0).child(theme::faint(k, subline).key(format!("handoff:{}:subline", it.n)).wrap().grow(1.0).shrink().min_w(0.0)));
            if open {
                c = c.child(theme::motion::appear(col().key(format!("handoff:{}:packet", it.n)).w_full().px(12.0).pb(12.0).child(col().w_full().max_h(360.0).min_h(0.0).px(10.0).py(8.0).radius(k.radius.md).fill(k.c.layer_02).scroll(ScrollSpec::default()).child(crate::prose::markdown(k, &it.text, &format!("handoff:{}:packet", it.n), true, false))), theme::motion::CARD));
            }
            c
        }
        status => {
            let words = if it.detail.is_empty() { format!("The handoff to {to} did not happen ({status}). The thread is still on {from}.") } else { it.detail.clone() };
            row().key(format!("handoff:{}", it.n)).w_full().child(text(words).font(k.ty.small).color(k.c.warning.icon).wrap())
        }
    };
    col().key(key).w_full().child(inner)
}

/// One transcript item. `shown` is the tool detail as displayed (paths made relative).
fn item(k: &Kit, slug: &str, tid: &str, it: &TranscriptItem, shown: &str, live: bool) -> El {
    let key = format!("item:{}", it.n);
    match it.kind.as_str() {
        "user" => {
            let note = match (it.status.as_str(), it.detail.as_str()) {
                ("sent", "steering") => Some("steering: the agent reads it at its next step"),
                ("sent", "steered") => Some("steered into the running turn"),
                _ => None,
            };
            let note = note.or(match it.status.as_str() {
                "pending" | "sending" => Some("waiting to be delivered"),
                "uncertain" => Some("delivery uncertain; not re-sent"),
                "failed" => Some("not delivered"),
                _ => None,
            });
            col().key(key).w_full().pl(28.0).items_end().gap(2.0).child(col().shrink().max_w(320.0).px(12.0).py(8.0).radius(k.radius.lg).fill(k.c.layer_02).child(text(it.text.clone()).font(k.ty.small).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection()))).children(note.map(|n| theme::faint(k, n)))
        }
        "assistant" => col().key(key.clone()).w_full().child(crate::prose::markdown(k, &it.text, &key, true, false)),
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
                .child({
                    // A path is cut in the middle (its file name is what differs); a command is a
                    // preview, cut at the end. Either way the tooltip is the detail as the CLI reported it
                    // (absolute paths), so the full value is one hover away.
                    let one = shown.replace('\n', " ");
                    let el = text(one.clone()).key(format!("item:{}:detail", it.n)).font(k.ty.mono).color(k.c.text_muted);
                    let whole = it.detail.replace('\n', " ");
                    if trunc::is_path(&one) || matches!(it.tool.as_str(), "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit") { trunc::middle(el, whole) } else { trunc::end(el, whole) }.grow(1.0).shrink()
                })
        }
        "report" => {
            let (label, ink) = match it.status.as_str() {
                "needs_input" => ("Needs input", k.c.warning.icon),
                "blocked" => ("Blocked", k.c.danger.icon),
                "in_progress" => ("In progress", k.c.text_accent),
                _ => ("Done", k.c.success.icon),
            };
            let mut c = theme::card(k).key(key.clone()).child(row().w_full().px(12.0).pt(10.0).gap(8.0).center_y().child(text("Report").font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(theme::pill(k, label, ink))).child(col().w_full().px(12.0).pt(6.0).pb(10.0).child(crate::prose::markdown(k, &it.text, &key, true, false)));
            if !it.options.is_empty() {
                c = c.child(col().w_full().px(12.0).pb(10.0).child(decision_options(k, slug, tid, it, live)));
            }
            if !it.detail.is_empty() {
                c = c.child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, it.detail.clone())));
            }
            c
        }
        _ => col().key(key).w_full().child(text(it.text.clone()).font(k.ty.text_xsmall).color(k.c.text_faint).wrap()),
    }
}

/// A decision card's answers: one row per option, the recommended one marked. Pressing a row
/// sends that option to the thread as the user's answer; typing a reply instead also answers it.
/// Settled (picked, answered in words, or the thread moved on), it reads as a plain record.
pub fn decision_options(k: &Kit, slug: &str, tid: &str, it: &TranscriptItem, live: bool) -> El {
    let mut list = col().key(format!("decision:{tid}:{}", it.n)).w_full().gap(6.0).role("list").label("Options");
    for (i, c) in it.options.iter().enumerate() {
        let recommended = it.recommended == Some(i);
        let picked = it.picked == Some(i);
        let ink = if live || picked { k.c.text_base } else { k.c.text_muted };
        let mut words = col().gap(2.0).grow(1.0).shrink().child(text(c.label.clone()).font(k.ty.ui_medium).color(ink).wrap());
        if !c.description.is_empty() {
            words = words.child(text(c.description.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
        }
        let mut r = row().key(format!("decision:{tid}:{}:{i}", it.n)).w_full().px(10.0).py(8.0).gap(8.0).center_y().radius(k.radius.md).border(1.0, if picked { k.c.text_accent } else { k.c.border_weak }).child(words);
        if recommended {
            r = r.child(theme::pill(k, "Recommended", k.c.text_accent));
        }
        if picked {
            r = r.child(theme::pill(k, "Picked", k.c.success.icon));
        }
        let mut label = format!("{}. {}", c.label, c.description);
        if recommended {
            label.push_str(". Recommended");
        }
        if live {
            let (sl, th, n) = (slug.to_owned(), tid.to_owned(), it.n);
            r = r.role("button").label(label).focusable(true).help("Send this answer to the thread").on_press(move |s: &mut UiState| s.send(Command::AnswerDecision { slug: sl.clone(), tid: th.clone(), n, pick: i }));
            list = list.child(k.interactive(r.press_scale(theme::motion::PRESS_SCALE)));
        } else {
            list = list.child(r.role("listitem").label(label));
        }
    }
    if live {
        list = list.child(theme::faint(k, "Pick one, or reply in your own words."));
    } else if it.picked.is_none() {
        list = list.child(theme::faint(k, "Answered in a message, or no longer open."));
    }
    list
}

/// A permission prompt lives in the thread, and only here: Allow once, Allow for this thread,
/// or Deny. The coordinator conversation mirrors it as a read-only line that opens this thread.
/// Nothing answers it but the user.
///
/// While open it is the most consequential thing on screen, so it differs in kind, not tint: the
/// raised surface with its shadow and a solid warning rule down its leading edge. Answered, it
/// settles to a plain record.
fn permission(k: &Kit, slug: &str, tid: &str, key: String, it: &TranscriptItem, codex: bool) -> El {
    let req = it.id.clone();
    let heading = format!("{} wants permission", it.tool);
    let live = it.status == "open";
    let body = col().w_full().px(12.0).pt(10.0).pb(8.0).gap(4.0).child(text(heading).font(k.ty.ui_medium).color(k.c.text_base)).child(trunc::end_lines(text(it.detail.clone()).key(format!("perm:{req}:detail")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere(), it.detail.clone(), 8));
    let mut card = if live {
        let c = col().key(key).w_full().radius(k.radius.lg).fill(k.c.surface_raised).border(1.0, k.c.warning.border).clip_rounded(k.radius.lg).pl(4.0).role("group").label(format!("{} wants permission", it.tool));
        k.elevate(c, &k.elevation.raised).child(rune::el().key(format!("perm:{req}:rule")).w(4.0).fill(k.c.warning.icon).pin(Some(0.0), Some(0.0), None, Some(0.0)).a11y_hidden()).child(body)
    } else {
        col().key(key).w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(body)
    };
    if it.status == "open" {
        let btn = |label: &str, variant: ButtonVariant, choice: PermChoice, suffix: &str| {
            let (sl, th, rq) = (slug.to_owned(), tid.to_owned(), req.clone());
            Button::new(label).variant(variant).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::AnswerPermission { slug: sl.clone(), tid: th.clone(), req: rq.clone(), choice: choice.clone() })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("perm:{req}:{suffix}"))
        };
        card = card.child(
            row()
                .w_full()
                .px(12.0)
                .pb(10.0)
                .gap(6.0)
                .flex_wrap()
                .child(btn("Allow once", ButtonVariant::Contrast, PermChoice::AllowOnce, "allow"))
                .children((!codex).then(|| btn("Allow for this thread", ButtonVariant::Outline, PermChoice::AllowSession, "allow-session")))
                .child(btn("Deny", ButtonVariant::Ghost, PermChoice::Deny, "deny")),
        );
    } else {
        let done = match it.status.as_str() {
            "allowed" => "Allowed once",
            "allowed_session" => "Allowed for this thread",
            "allowed_process" => "Allowed for this session",
            "denied" => "Denied",
            _ => "No longer open",
        };
        card = card.child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, done)));
    }
    card
}

/// A worker's question (`AskUserQuestion`), asked mid-turn. The turn waits on it. One question
/// with one answer is answered by a single press of an option; several questions or a
/// multi-select one collect picks and send them with Answer. Typing in the thread composer
/// answers it in the user's own words; Skip tells the worker to use its judgment.
///
/// While open it is drawn like a permission card (raised, with the warning rule) because it is
/// the same kind of thing: the thread is stopped until the user answers.
pub fn question(s: &UiState, k: &Kit, slug: &str, tid: &str, key: String, it: &TranscriptItem) -> El {
    let req = it.id.clone();
    let qs = serde_json::from_str::<serde_json::Value>(&it.detail).map(|v| loom_core::questions::parse(&v)).unwrap_or_default();
    let live = it.status == "open";
    let picks = s.question_picks.get(&req).cloned().unwrap_or_default();
    let one_press = qs.len() == 1 && !qs[0].multi;
    let mut body = col().w_full().px(12.0).pt(10.0).pb(8.0).gap(10.0);
    for (qi, q) in qs.iter().enumerate() {
        let mut block = col().w_full().gap(6.0);
        let mut head = row().w_full().gap(8.0).center_y();
        if !q.header.is_empty() {
            head = head.child(theme::pill(k, &q.header, k.c.text_accent));
        }
        head = head.child(text(q.question.clone()).key(format!("q:{req}:{qi}:text")).font(k.ty.ui_medium).color(k.c.text_base).wrap().grow(1.0).shrink());
        block = block.child(head);
        if live {
            let mut opts = row().w_full().gap(6.0).flex_wrap();
            for (oi, o) in q.options.iter().enumerate() {
                let picked = picks.iter().any(|(i, l)| *i == qi && *l == o.label);
                let variant = if picked { ButtonVariant::Contrast } else { ButtonVariant::Outline };
                let (sl, th, rq, label, qtext, multi) = (slug.to_owned(), tid.to_owned(), req.clone(), o.label.clone(), q.question.clone(), q.multi);
                let b = Button::new(&o.label).variant(variant).control_size(ControlSize::Small).on_press(move |s: &mut UiState| {
                    if one_press {
                        s.question_picks.remove(&rq);
                        s.send(Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: Some(vec![(qtext.clone(), label.clone())]) });
                        return;
                    }
                    let p = s.question_picks.entry(rq.clone()).or_default();
                    if let Some(at) = p.iter().position(|(i, l)| *i == qi && *l == label) {
                        p.remove(at);
                    } else {
                        if !multi {
                            p.retain(|(i, _)| *i != qi);
                        }
                        p.push((qi, label.clone()));
                    }
                });
                let mut el = b.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:{qi}:{oi}"));
                if !o.description.is_empty() {
                    el = el.help(o.description.clone());
                }
                opts = opts.child(el);
            }
            block = block.child(opts);
        }
        body = body.child(block);
    }
    if qs.is_empty() {
        body = body.child(text("The worker asked a question with no text.").font(k.ty.ui_medium).color(k.c.text_base));
    }
    let label = qs.first().map(|q| q.question.clone()).unwrap_or_else(|| "A question from the thread".into());
    let mut card = if live {
        let c = col().key(key).w_full().radius(k.radius.lg).fill(k.c.surface_raised).border(1.0, k.c.warning.border).clip_rounded(k.radius.lg).pl(4.0).role("group").label(label);
        k.elevate(c, &k.elevation.raised).child(rune::el().key(format!("q:{req}:rule")).w(4.0).fill(k.c.warning.icon).pin(Some(0.0), Some(0.0), None, Some(0.0)).a11y_hidden()).child(body)
    } else {
        col().key(key).w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(body)
    };
    if live {
        let mut actions = row().w_full().px(12.0).pb(10.0).gap(6.0).flex_wrap().center_y();
        if !one_press {
            // Every question needs at least one pick before Answer does anything.
            let ready = qs.iter().enumerate().all(|(qi, _)| picks.iter().any(|(i, _)| *i == qi));
            let (sl, th, rq, qs2) = (slug.to_owned(), tid.to_owned(), req.clone(), qs.clone());
            let answer = Button::new("Answer").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(!ready).on_press(move |s: &mut UiState| {
                let picks = s.question_picks.remove(&rq).unwrap_or_default();
                let answers = qs2.iter().enumerate().map(|(qi, q)| {
                    let labels: Vec<String> = picks.iter().filter(|(i, _)| *i == qi).map(|(_, l)| l.clone()).collect();
                    (q.question.clone(), loom_core::questions::join_labels(&labels))
                }).collect();
                s.send(Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: Some(answers) });
            });
            actions = actions.child(answer.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:answer")));
        }
        let (sl, th, rq) = (slug.to_owned(), tid.to_owned(), req.clone());
        let skip = Button::new("Skip").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| {
            s.question_picks.remove(&rq);
            s.send(Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: None });
        });
        actions = actions.child(skip.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:skip")).help("The thread carries on with its best judgment and says what it assumed"));
        actions = actions.child(theme::faint(k, "or type your own answer below"));
        card = card.child(actions);
    } else {
        let done = match it.status.as_str() {
            "answered" if !it.text.is_empty() => format!("You answered: {}", it.text.replace('\n', "; ")),
            "answered" => "Answered".to_owned(),
            "skipped" => "Skipped: the thread used its judgment".to_owned(),
            _ => "No longer open".to_owned(),
        };
        card = card.child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, done).key(format!("q:{req}:done")).wrap()));
    }
    card
}
