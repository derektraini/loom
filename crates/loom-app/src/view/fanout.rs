//! Fan-out compare (Q2): the Fan out dialog, the compare page (one card per attempt), the group's
//! entry in the Overview, and its cards in the conversation. The hub computes every number shown
//! here; this file only draws it.

use crate::state::{FanoutDialog, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::fanout::{Candidate, cost_words, diff_summary, elapsed_words, pick_refusal};
use loom_core::hub::Command;
use loom_core::model::*;
use rune::{Cx, El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::shell::Page;
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Field, Kit, SegmentedControl, TextArea};

// ---- the dialog -------------------------------------------------------------------------------

fn close(s: &mut UiState) {
    s.fanout_dialog = FanoutDialog::default();
}

/// Open the dialog, with whatever is in the coordinator composer as the prompt.
pub fn open(s: &mut UiState, tx: &mut Tx) {
    let draft = s.draft.text.trim().to_owned();
    s.fanout_dialog = FanoutDialog { open: true, prompt: rune::TextEdit::new(draft), ..FanoutDialog::default() };
    if let Some(slug) = s.current.clone() {
        s.send(Command::LoadFanouts { slug });
    }
    tx.focus_when_shown("fanout-prompt", false);
}

/// The repository the attempts would run in, and why the dialog cannot start, if it cannot.
fn target(s: &UiState) -> (Option<Repo>, Option<String>) {
    let Some(p) = s.project() else { return (None, Some("No project is open.".into())) };
    let repo = match &s.fanout_dialog.repo {
        Some(name) => p.repo(name).cloned(),
        None => p.repos.first().cloned(),
    };
    let active = s.view().and_then(|v| v.fanouts.iter().find(|g| g.is_active()));
    let why = if let Some(g) = active {
        Some(format!("\"{}\" is still running as a fan-out. Pick its winner or close it first.", g.title))
    } else if p.repos.is_empty() {
        Some("A fan-out needs a repository, so each attempt gets its own worktree. Add one in Settings.".into())
    } else if repo.as_ref().is_some_and(|r| !r.use_worktree) {
        Some("This repository runs threads directly in it (worktrees are off); each attempt needs a worktree of its own.".into())
    } else if p.status != ProjectStatus::Active {
        Some("This project is paused.".into())
    } else {
        None
    };
    (repo, why)
}

fn start(s: &mut UiState) {
    let prompt = s.fanout_dialog.prompt.text.trim().to_owned();
    let (repo, why) = target(s);
    let Some(slug) = s.current.clone() else { return };
    if prompt.is_empty() || why.is_some() {
        return;
    }
    let several = s.project().is_some_and(|p| p.repos.len() > 1);
    s.send(Command::FanOut { slug, title: String::new(), prompt: prompt.clone(), count: s.fanout_dialog.count, repo: several.then(|| repo.map(|r| r.name)).flatten(), entry: None });
    if s.draft.text.trim() == prompt {
        s.draft.clear();
    }
    close(s);
}

pub fn dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let d = &s.fanout_dialog;
    if !d.open {
        return;
    }
    let (repo, why) = target(s);
    let v = s.view();
    let prompt = Field::new()
        .label("Prompt")
        .control(TextArea::new(&d.prompt).label("Fan-out prompt").placeholder("The task every attempt gets, word for word.").width(None).rows(4).on_edit(|s: &mut UiState| &mut s.fanout_dialog.prompt).build(k).key("fanout-prompt"))
        .build(k);
    let counts: Vec<String> = (FANOUT_MIN..=FANOUT_MAX).map(|n| n.to_string()).collect();
    let count = col().w_full().gap(6.0).child(text("Attempts").font(k.ty.small_medium).color(k.c.text_base)).child(
        SegmentedControl::new(&counts, Some((d.count - FANOUT_MIN) as usize))
            .label("Number of attempts")
            .width(Some(180.0))
            .on_pick(|s: &mut UiState, i, _| s.fanout_dialog.count = FANOUT_MIN + i as u8)
            .build(k)
            .key("fanout-count"),
    );
    let mut body = col().w_full().padding(16.0).gap(14.0).child(prompt).child(count);
    if let Some(p) = s.project().filter(|p| p.repos.len() > 1) {
        let names: Vec<String> = p.repos.iter().map(|r| r.name.clone()).collect();
        let at = repo.as_ref().and_then(|r| names.iter().position(|n| *n == r.name));
        body = body.child(col().w_full().gap(6.0).child(text("Repository").font(k.ty.small_medium).color(k.c.text_base)).child(
            SegmentedControl::new(&names, at)
                .label("Repository")
                .width(None)
                .on_pick(move |s: &mut UiState, i, _| {
                    let name = s.project().and_then(|p| p.repos.get(i)).map(|r| r.name.clone());
                    s.fanout_dialog.repo = name;
                })
                .build(k)
                .key("fanout-repo"),
        ));
    }
    let base = repo.as_ref().map(|r| if r.base.is_empty() { "the base branch".to_owned() } else { r.base.clone() }).unwrap_or_else(|| "the base branch".into());
    let running = v.map_or(0, |v| v.running);
    let ceiling = format!(
        "Each attempt is its own thread in its own worktree, all starting from the same commit: the latest on {base}. While this fan-out runs, up to {FANOUT_MAX_PARALLEL} workers may run at once instead of {HARD_MAX_PARALLEL}, and only its attempts use the extra slots. {running} running now."
    );
    body = body.child(text(ceiling).key("fanout-ceiling").label("Worker ceiling").font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    if let Some(r) = repo.as_ref().filter(|r| v.is_some_and(|v| v.dirty_repos.contains(&r.name))) {
        body = body.child(theme::banner(k, k.c.warning.icon, format!("Your checkout of {} has uncommitted changes. They are not part of the attempts: every attempt starts from the last commit on {base}.", r.name), None).key("fanout-dirty"));
    }
    if let Some(why) = &why {
        body = body.child(text(why.clone()).key("fanout-blocked").font(k.ty.small).color(k.c.warning.icon).wrap());
    }
    let n = d.count;
    let can = !d.prompt.text.trim().is_empty() && why.is_none();
    let actions = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(spacer())
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(theme::motion::PRESS_SCALE).key("fanout-cancel"))
        .child(Button::new(format!("Start {}", loom_core::words::plural(n as usize, "attempt"))).variant(ButtonVariant::Contrast).disabled(!can).on_press(start).build(k).press_scale(theme::motion::PRESS_SCALE).key("fanout-start"));
    Dialog::new("fanout", "Fan out").open(true).width(540.0).fit().on_close(close).child(body.child(actions)).build(k, layer);
}

// ---- the compare page -------------------------------------------------------------------------

pub fn open_compare(s: &mut UiState, gid: &str) {
    s.compare = Some(gid.to_owned());
    s.screen = Screen::Compare;
    if let Some(slug) = s.current.clone() {
        s.send(Command::LoadCompare { slug, group: gid.to_owned() });
    }
}

/// Open one attempt's full diff on the Review page; its Back returns here.
fn open_diff(s: &mut UiState, tid: &str) {
    let Some(slug) = s.current.clone() else { return };
    s.review = None;
    s.review_return = Some(Screen::Compare);
    s.screen = Screen::Review;
    s.send(Command::LoadReview { slug, tid: tid.to_owned() });
}

fn group_words(g: &FanoutGroup, threads: &[ThreadMeta]) -> String {
    let members: Vec<&ThreadMeta> = g.members.iter().filter_map(|m| threads.iter().find(|t| t.id == *m)).collect();
    let working = members.iter().filter(|t| matches!(t.state, ThreadState::Working | ThreadState::Queued)).count();
    let done = members.iter().filter(|t| t.turns > 0 && !matches!(t.state, ThreadState::Working | ThreadState::Queued)).count();
    let short = &g.base_oid[..g.base_oid.len().min(7)];
    match g.status.as_str() {
        "picked" => {
            let at = g.winner.as_ref().and_then(|w| g.members.iter().position(|m| m == w)).map_or(0, |i| i + 1);
            let archived = members.iter().filter(|t| t.archived).count();
            format!("Attempt {at} was picked and merged into {}. {} archived.", g.base, loom_core::words::number(archived))
        }
        "closed" => format!("{} from {} at {short}. Closed without a winner.", loom_core::words::plural(g.members.len(), "attempt"), g.base),
        _ => format!("{} from {} at {short} · {} finished · {} working", loom_core::words::plural(g.members.len(), "attempt"), g.base, loom_core::words::number(done), loom_core::words::number(working)),
    }
}

/// The conversation card's record of a fan-out: how many attempts from where, and (once it has
/// ended) how. What each attempt is doing now is the rail's to say.
fn record_words(g: &FanoutGroup) -> String {
    let short = &g.base_oid[..g.base_oid.len().min(7)];
    match g.status.as_str() {
        "picked" => {
            let at = g.winner.as_ref().and_then(|w| g.members.iter().position(|m| m == w)).map_or(0, |i| i + 1);
            format!("{} from {} at {short}. Attempt {at} was picked and merged.", loom_core::words::plural(g.members.len(), "attempt"), g.base)
        }
        "closed" => format!("{} from {} at {short}. Closed without a winner.", loom_core::words::plural(g.members.len(), "attempt"), g.base),
        _ => format!("{} from {} at {short}", loom_core::words::plural(g.members.len(), "attempt"), g.base),
    }
}

pub fn page(s: &UiState, cx: &mut Cx<UiState>, k: &Kit) -> El {
    let (Some(gid), Some(v)) = (s.compare.clone(), s.view()) else { return col() };
    let Some(g) = v.fanouts.iter().find(|g| g.id == gid).cloned() else { return col() };
    let slug = s.current.clone().unwrap_or_default();
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.screen = Screen::Main).build(k).press_scale(theme::motion::PRESS_SCALE).key("compare-back");
    let (sl, gi) = (slug.clone(), gid.clone());
    let refresh = Button::new("Refresh").variant(ButtonVariant::Ghost).on_press(move |s: &mut UiState| s.send(Command::LoadCompare { slug: sl.clone(), group: gi.clone() })).build(k).press_scale(theme::motion::PRESS_SCALE).key("compare-refresh");

    let mut summary = row().key("compare-summary").w_full().px(20.0).py(10.0).gap(10.0).center_y().child(theme::muted(k, group_words(&g, &v.threads)).grow(1.0).shrink().wrap());
    if g.is_active() {
        let (sl, gi) = (slug.clone(), gid.clone());
        summary = summary.child(
            Button::new("Close without a winner")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .help("End the fan-out: the attempts stay ordinary threads with their worktrees, and the ceiling is 2 again")
                .on_press(move |s: &mut UiState| s.send(Command::CloseFanout { slug: sl.clone(), group: gi.clone() }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("compare-close"),
        );
    }
    let mut body = col().key("compare").w_full().h_full().min_h(0.0).child(summary);
    body = body.child(col().w_full().px(20.0).pb(10.0).child(text(g.prompt.clone()).key("compare-prompt").font(k.ty.small).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection())));
    let cands: Vec<Candidate> = v.candidates.get(&gid).cloned().unwrap_or_default();
    // Cards size to their content and align to the top: no full-height stretch.
    let mut cards = row().key("compare-cards").w_full().px(20.0).pb(20.0).gap(12.0).items_start();
    if cands.is_empty() {
        cards = cards.child(row().gap(10.0).center_y().child(crate::dither::field(super::thread::live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, "Comparing the attempts…")));
    }
    for (i, c) in cands.iter().enumerate() {
        let live = v.threads.iter().find(|t| t.id == c.tid);
        cards = cards.child(theme::motion::appear(candidate(s, k, &slug, &gid, c, live), theme::motion::CARD).enter_delay(theme::motion::stagger(i)).grow(1.0).min_w(0.0));
    }
    body = body.child(k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(cards)));
    Page::new(body).title(format!("Compare · {}", g.title)).leading(back).trailing(refresh).titlebar_inset(cx.titlebar_inset()).frame_inset(8.0).toolbar_in_panel().build(k)
}

/// One attempt: what it changed, what it said, how long it took and what it cost, and the two
/// things to do with it (read the full diff, pick it).
fn candidate(s: &UiState, k: &Kit, slug: &str, gid: &str, c: &Candidate, live: Option<&ThreadMeta>) -> El {
    let key = format!("compare-card:{}", c.tid);
    // The thread's own record is the freshest word on its state and report.
    let state = live.map_or(c.state, |t| t.state);
    let shown = live.map_or(DisplayState::of(c.state, None), |t| t.display_state());
    let summary = live.map(|t| t.last_report.clone()).filter(|r| !r.is_empty()).unwrap_or_else(|| c.summary.clone());
    let archived = live.map_or(c.archived, |t| t.archived);
    let (pill, ink) = if c.winner {
        ("Winner · merged".to_owned(), k.c.success.icon)
    } else if archived {
        ("Archived".to_owned(), k.c.text_faint)
    } else {
        (shown.label().to_owned(), theme::state_color(k, shown))
    };
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(format!("Attempt {}", c.index)).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(spacer())
        .child(theme::pill(k, pill, ink).key(format!("{key}:state")));
    let files = c.files.len();
    let stat = row()
        .key(format!("{key}:stat"))
        .w_full()
        .gap(6.0)
        .center_y()
        .role("text")
        .label(format!("{} lines added, {} removed", c.additions, c.deletions))
        .child(text(format!("+{}", c.additions)).font(k.ty.mono).color(k.c.success.icon).nowrap())
        .child(text(format!("−{}", c.deletions)).font(k.ty.mono).color(k.c.danger.icon).nowrap())
        // The file count is said once, by the summary line below; this line adds only where the
        // numbers come from when that is not the branch's commits.
        .children((c.from_checkpoint || c.dirty).then(|| {
            let note = if c.from_checkpoint { "· from its last checkpoint" } else { "· some uncommitted" };
            trunc::end(theme::faint(k, note), note).shrink()
        }));
    // One line of what changed, so Open diff deepens rather than gates.
    let gist_words = diff_summary(files, &c.file_lines);
    let gist = trunc::end(text(gist_words.clone()).key(format!("{key}:diff-summary")).font(k.ty.text_xsmall).color(k.c.text_muted), gist_words);
    let mut list = col().key(format!("{key}:files")).w_full().gap(2.0).role("list").label("Files changed");
    for f in c.files.iter().take(6) {
        list = list.child(trunc::middle(text(f.clone()).font(k.ty.mono).color(k.c.text_muted), f.clone()).role("listitem"));
    }
    if files > 6 {
        list = list.child(theme::faint(k, format!("and {} more", loom_core::words::number(files - 6))));
    }
    let said: El = if matches!(state, ThreadState::Working) {
        // Never a spinner: the dither field and the words.
        row().w_full().gap(10.0).center_y().child(crate::dither::field(super::thread::live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, "Working…"))
    } else if matches!(state, ThreadState::Queued) {
        theme::muted(k, "Waiting for a worker slot.")
    } else if summary.trim().is_empty() {
        theme::faint(k, "No report yet.")
    } else {
        text(summary).font(k.ty.small).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection())
    };
    let metrics = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(row().gap(4.0).center_y().child(rune::icon(&theme::CLOCK, 13.0).color(k.c.icon_muted)).child(text(format!("{} in turns", elapsed_words(c.elapsed_secs))).key(format!("{key}:elapsed")).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap()))
        .child(text(cost_words(c.cost_usd)).key(format!("{key}:cost")).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap());
    let mut card = theme::card(k)
        .key(key.clone())
        .role("group")
        .label(format!("Attempt {}, {}", c.index, if c.winner { "the winner" } else if archived { "archived" } else { shown.label() }))
        .padding(14.0)
        .gap(10.0)
        .child(head)
        .child(trunc::middle(theme::faint(k, c.branch.clone()).key(format!("{key}:branch")), c.branch.clone()))
        .child(stat)
        .child(gist)
        .child(list)
        .child(col().key(format!("{key}:summary")).w_full().pt(2.0).child(said))
        .child(metrics);
    if !c.note.is_empty() {
        card = card.child(text(c.note.clone()).key(format!("{key}:note")).font(k.ty.text_xsmall).color(k.c.text_faint).wrap());
    }
    let tid = c.tid.clone();
    let mut buttons = row().w_full().gap(8.0).center_y().child(Button::new("Open diff").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| open_diff(s, &tid)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{key}:diff")));
    buttons = buttons.child(spacer());
    // The one prediction of a refused pick: it words the line above the button and disables it.
    let mut refusal = None;
    if archived {
        let (sl, tid) = (slug.to_owned(), c.tid.clone());
        buttons = buttons.child(
            Button::new("Reopen")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .help("Recreate its worktree on its branch with the files of its last checkpoint, as an ordinary thread")
                .on_press(move |s: &mut UiState| s.send(Command::ReopenThread { slug: sl.clone(), tid: tid.clone() }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("{key}:reopen")),
        );
    } else if !c.winner {
        let (sl, gi, tid) = (slug.to_owned(), gid.to_owned(), c.tid.clone());
        let blocking = s.view().map_or(0, |v| loom_core::todos::blockers(&v.todos).len());
        refusal = pick_refusal(c, state, blocking);
        let landing = state == ThreadState::Landing;
        buttons = buttons.child(
            Button::new(if landing { "Merging…" } else { "Pick as winner" })
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .disabled(refusal.is_some())
                .help(refusal.clone().unwrap_or_else(|| "Merge this attempt into the base branch with the guarded merge; the others are archived once it has merged".to_owned()))
                .on_press(move |s: &mut UiState| s.send(Command::PickWinner { slug: sl.clone(), group: gi.clone(), tid: tid.clone() }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("{key}:pick")),
        );
    }
    // The reason sits directly above the button it disables, in the same group.
    let mut actions = col().key(format!("{key}:actions")).w_full().gap(6.0).pt(2.0).role("group").label("Actions");
    if let Some(why) = refusal.filter(|_| !matches!(state, ThreadState::Landing)) {
        actions = actions.child(row().w_full().justify_end().child(text(why).key(format!("{key}:merge-note")).font(k.ty.text_xsmall).color(k.c.warning.icon).wrap().align(rune::Align::End)));
    }
    card.child(actions.child(buttons))
}

// ---- the Overview entry and the conversation cards ---------------------------------------------

/// The project's fan-outs in the Overview: every active one, and the latest that ended.
pub fn overview_groups(s: &UiState, k: &Kit, v: &crate::state::ProjectView) -> Option<El> {
    let mut shown: Vec<&FanoutGroup> = v.fanouts.iter().filter(|g| g.is_active()).collect();
    if let Some(last) = v.fanouts.iter().rev().find(|g| !g.is_active()) {
        shown.push(last);
    }
    if shown.is_empty() {
        return None;
    }
    let mut c = col().key("overview-fanouts").w_full().gap(6.0).role("group").label("Fan-outs");
    for g in shown {
        let gid = g.id.clone();
        let compare = Button::new("Compare").variant(if g.is_active() { ButtonVariant::Contrast } else { ButtonVariant::Outline }).control_size(ControlSize::Small).on_press(move |s: &mut UiState| open_compare(s, &gid)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("fanout:{}:compare", g.id));
        c = c.child(
            row()
                .key(format!("fanout:{}", g.id))
                .w_full()
                .px(10.0)
                .py(9.0)
                .gap(10.0)
                .center_y()
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_weak)
                .child({
                    let (title, words) = (format!("Fan-out · {}", g.title), group_words(g, &v.threads));
                    col().grow(1.0).shrink().gap(2.0).child(trunc::end(text(title.clone()).font(k.ty.ui_medium).color(k.c.text_base), title)).child(trunc::end(text(words.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), words))
                })
                .child(compare),
        );
    }
    let _ = s;
    Some(c)
}

/// A fan-out in the conversation: its attempts and the way to the comparison.
pub fn card(s: &UiState, k: &Kit, key: String, e: &ConvEntry) -> El {
    let gid = e.thread.clone().unwrap_or_default();
    let g = s.view().and_then(|v| v.fanouts.iter().find(|g| g.id == gid));
    // A record of what was started, not a second live view: each attempt's state is in the rail
    // (and on the compare page), so the card carries no per-attempt dots or counts (R3.10).
    let words = g.map(record_words).unwrap_or_else(|| loom_core::words::plural(e.items.len(), "attempt"));
    let open = gid.clone();
    let compare = Button::new("Compare").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| open_compare(s, &open)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("fanout-card:{gid}:compare"));
    col().key(key).w_full().child(
        theme::card(k).key(format!("fanout-card:{gid}")).role("group").label(format!("Fan-out {}", e.text)).child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .child(rune::icon(&theme::THREAD, 16.0).color(k.c.icon_muted))
                .child(col().grow(1.0).shrink().gap(3.0).child(trunc::end(text(format!("Fan-out · {}", e.text)).font(k.ty.ui_medium).color(k.c.text_base), format!("Fan-out · {}", e.text))).child(trunc::end(theme::faint(k, words.clone()).key(format!("fanout-card:{gid}:record")), words)))
                .child(compare),
        ),
    )
}

/// The coordinator may only *suggest* a fan-out; the user starts it or dismisses the card.
pub fn suggestion(s: &UiState, k: &Kit, slug: &str, key: String, e: &ConvEntry) -> El {
    let n = e.n;
    let Some(item) = e.items.first().cloned() else { return col().key(key) };
    let count = item.count.unwrap_or(FANOUT_DEFAULT).clamp(FANOUT_MIN, FANOUT_MAX);
    let heading = format!("Suggested fan-out: {}", item.title);
    let card = theme::card(k).key(key).child(
        col()
            .key(format!("fsuggest:{n}"))
            .role("group")
            .label(heading.clone())
            .w_full()
            .px(14.0)
            .pt(12.0)
            .pb(6.0)
            .gap(4.0)
            .child(text(heading).font(k.ty.ui_medium).color(k.c.text_base).wrap())
            .child(trunc::end_lines(theme::faint(k, item.prompt.replace('\n', " ")), item.prompt.clone(), 4))
            .child(theme::faint(k, format!("{}{}, compared side by side.", loom_core::words::plural(count as usize, "attempt"), item.repo.as_ref().map(|r| format!(" in {r}")).unwrap_or_default()))),
    );
    let footer = match e.status.as_str() {
        "open" => {
            let active = s.view().and_then(|v| v.fanouts.iter().find(|g| g.is_active())).map(|g| format!("\"{}\" is still running as a fan-out.", g.title));
            let (a, d) = (slug.to_owned(), slug.to_owned());
            let mut r = row().w_full().px(14.0).pb(12.0).gap(8.0).center_y();
            r = r.child(match &active {
                Some(why) => text(why.clone()).key(format!("fsuggest:{n}:reason")).font(k.ty.text_xsmall).color(k.c.warning.icon).wrap().grow(1.0).shrink(),
                None => theme::faint(k, "Nothing starts until you choose.").wrap().grow(1.0).shrink(),
            });
            r.child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::DismissCard { slug: d.clone(), entry: n })).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("fsuggest:{n}:dismiss")))
                .child(
                    Button::new(format!("Fan out {count}"))
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .disabled(active.is_some())
                        .on_press(move |s: &mut UiState| s.send(Command::FanOut { slug: a.clone(), title: item.title.clone(), prompt: item.prompt.clone(), count, repo: item.repo.clone(), entry: Some(n) }))
                        .build(k)
                        .press_scale(theme::motion::PRESS_SCALE)
                        .key(format!("fsuggest:{n}:start")),
                )
        }
        "started" => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Started as a fan-out.")),
        _ => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Dismissed")),
    };
    card.child(footer)
}
