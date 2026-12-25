//! Phase 2 interactive feature-discovery onboarding: fixed 46 pt Guide Strip, persistent
//! neutral Tour sandbox toolbar pill, sidebar resume chip, and in-memory command handler.

use crate::state::{CheckpointList, LocalUndo, Review, Screen, TourSaved, UiState};
use crate::{theme, trunc};
use loom_core::hub::Command;
use loom_core::model::Target;
use loom_core::tour::{self, PREFILL_GOAL, STEPS, THREAD_RATE_LIMIT, TOUR_DIFF, TOUR_MEMORY_INDEX, TOUR_PILL, TOUR_PLAN, TOUR_SLUG, TourSim, TourSurface};
use rune::{El, TextEdit, Tx, row, text};
use rune_kit::shell::SidebarRow;
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

pub const GUIDE_HEIGHT: f32 = 46.0;

fn slug_taken_by_real_project(s: &UiState) -> bool {
    s.projects.iter().any(|p| p.slug == TOUR_SLUG && !p.is_tour)
}

pub fn sync_view(s: &mut UiState) {
    if slug_taken_by_real_project(s) { return; }
    let now = s.now();
    let Some(sim) = s.tour.clone() else { return };
    let proj = sim.project(now);
    match s.projects.iter_mut().find(|p| p.is_tour) { Some(slot) => *slot = proj, None => s.projects.insert(0, proj) }
    let v = s.views.entry(TOUR_SLUG.into()).or_default();
    v.threads = sim.threads(now); v.threads_load = crate::state::ThreadsLoad::Loaded; v.conv = sim.conv(now);
    v.transcripts = sim.transcripts(now).into_iter().collect();
    v.checks.insert(THREAD_RATE_LIMIT.into(), sim.checks.clone());
    v.advisors.insert(THREAD_RATE_LIMIT.into(), sim.advisor(now));
    v.checkpoints.insert(THREAD_RATE_LIMIT.into(), CheckpointList { items: sim.checkpoints(now), files_note: None, turn_changes: Vec::new() });
    v.comments.insert(THREAD_RATE_LIMIT.into(), sim.comments.clone());
    v.library = sim.library(now); v.memory_index = TOUR_MEMORY_INDEX.into();
    v.activity = sim.activity(now); v.attention = sim.needs_choice.is_none() && (sim.coord_sent || sim.step > 0);
    v.memory_files = sim.memory_files.into_iter().collect();
    v.plan = TOUR_PLAN.into(); v.plan_doc = loom_core::plan::PlanDocument::parse(TOUR_PLAN);
    v.plan_outcomes = v.plan_doc.outcomes(); v.plan_meta = loom_core::plan::PlanMeta { updated_at: now - 300, revision: 3 };
}

pub fn stash_real_state(s: &mut UiState) {
    if s.tour_saved.is_none() {
        s.tour_saved = Some(TourSaved {
            draft: crate::compose::DraftStash { text: super::mention::wire(&s.draft), images: std::mem::take(&mut s.draft_images), pastes: std::mem::take(&mut s.draft_pastes) },
            thread_draft: crate::compose::DraftStash { text: super::mention::wire(&s.thread_draft), images: std::mem::take(&mut s.thread_draft_images), pastes: std::mem::take(&mut s.thread_draft_pastes) },
            thread_draft_for: s.thread_draft_for.take(),
            terminal_open: s.terminal.open,
            inspector_open: s.inspector.is_open(),
        });
        s.draft.clear(); s.thread_draft.clear();
    }
}
pub fn restore_real_state(s: &mut UiState) {
    s.thread_drafts.retain(|(sl, _), _| sl != TOUR_SLUG);
    if let Some(st) = s.tour_saved.take() {
        s.draft = super::mention::draft_from(s, &st.draft.text); s.draft_images = st.draft.images; s.draft_pastes = st.draft.pastes;
        s.thread_draft = super::mention::draft_from(s, &st.thread_draft.text); s.thread_draft_images = st.thread_draft.images; s.thread_draft_pastes = st.thread_draft.pastes; s.thread_draft_for = st.thread_draft_for;
        s.terminal.open = st.terminal_open; if !st.terminal_open { s.terminal.focus = crate::terminal::TermFocus::default(); }
        s.inspector.set_open(st.inspector_open);
    } else if s.is_tour_active() {
        s.draft.clear(); s.draft_images.clear(); s.draft_pastes.clear();
        s.thread_draft.clear(); s.thread_draft_images.clear(); s.thread_draft_pastes.clear(); s.thread_draft_for = None;
        s.terminal.open = false; s.terminal.focus = crate::terminal::TermFocus::default();
    }
}
pub fn open(s: &mut UiState, tx: &mut Tx) {
    tx.instant();
    if slug_taken_by_real_project(s) { s.toast("Cannot open Tour sandbox: a project already uses its reserved slug."); return; }
    if !s.is_tour_active() { stash_real_state(s); }
    let now = s.now(); let step = s.tour.get_or_insert_with(|| TourSim::new(now)).step;
    s.tour_guide = crate::state::TourGuideVis::Shown; s.current = Some(TOUR_SLUG.into()); s.entry_seq += 1; sync_view(s); go_step(s, step, tx);
}
fn exit_state(s: &mut UiState) {
    restore_real_state(s); crate::terminal::on_project_gone(s, TOUR_SLUG); s.projects.retain(|p| !p.is_tour);
    if !slug_taken_by_real_project(s) { s.views.remove(TOUR_SLUG); }
    s.tour = None;
    if s.current.as_deref() == Some(TOUR_SLUG) && !slug_taken_by_real_project(s) { s.current = None; s.open_thread = None; s.review = None; s.overview_open = false; s.screen = Screen::Main; if let Some(first) = s.projects.first().map(|p| p.slug.clone()) { s.select_project(&first); } }
}

pub fn exit(s: &mut UiState, tx: &mut Tx) { tx.instant(); exit_state(s); }

pub fn go_step(s: &mut UiState, idx: usize, tx: &mut Tx) {
    tx.instant();
    let idx = idx.min(STEPS.len() - 1);
    let now = s.now();
    let sim = s.tour.get_or_insert_with(|| TourSim::new(now));
    sim.step = idx;
    if idx >= 1 { sim.coord_sent = true; }
    let need_prefill = idx == 0 && !sim.coord_sent;
    sync_view(s);
    s.checkpoints = None; s.cancel_comment();
    if idx >= 1 { s.inspector.set_open(true); }
    match STEPS[idx].surface {
        TourSurface::Coordinator => {
            s.screen = Screen::Main; s.open_thread = None; s.overview_open = false;
            if need_prefill && s.draft.text.trim().is_empty() { s.draft = TextEdit::new(PREFILL_GOAL); }
            if idx == 6 { crate::terminal::open(s, tx); }
        }
        TourSurface::Thread(tid) => { s.screen = Screen::Main; s.overview_open = false; s.open_thread = Some(tid.into()); s.thread_draft_for = Some((TOUR_SLUG.into(), tid.into())); }
        TourSurface::Review(tid) => { s.overview_open = false; s.open_thread = Some(tid.into()); s.thread_draft_for = Some((TOUR_SLUG.into(), tid.into())); s.screen = Screen::Review; load_review(s, tid); }
    }
}

fn load_review(s: &mut UiState, tid: &str) {
    s.review = Some(Review { tid: tid.into(), merge_cmd: "git merge --no-ff feat/rate-limit-middleware # Tour sandbox".into(), ..Review::default() });
    s.apply_diff_files(rune_kit::diff::parse(TOUR_DIFF));
}

pub fn dismiss(s: &mut UiState) { s.tour_guide = crate::state::TourGuideVis::Dismissed; s.toast_local_undo("Feature guide hidden · Resume anytime in sidebar or ⌘K", LocalUndo::ResumeTourGuide); }
pub fn resume(s: &mut UiState, tx: &mut Tx) { tx.instant(); s.tour_guide = crate::state::TourGuideVis::Shown; if !s.is_tour_active() { open(s, tx); } }

fn handle_palette_search(s: &mut UiState, now: i64, slug: String, seq: u64, query: String) {
    let res = {
        let sim = s.tour.get_or_insert_with(|| TourSim::new(now));
        let conv = sim.conv(now);
        let transcripts = sim.transcripts(now);
        let threads: Vec<(String, String, &[loom_core::model::TranscriptItem])> = sim
            .threads(now)
            .into_iter()
            .filter_map(|t| transcripts.get(&t.id).map(|items| (t.id, t.title, items.as_slice())))
            .collect();
        loom_core::search::search_in_memory(&conv, &threads, &query, 40)
    };
    s.apply(loom_core::hub::UiEvent::MessageSearch { slug, seq, query, hits: res.hits, fallback_note: res.fallback_note });
}

fn handle_coord_send(s: &mut UiState, now: i64, text: &str) {
    s.pending_sends.retain(|p| p.slug != TOUR_SLUG);
    s.tour.get_or_insert_with(|| TourSim::new(now)).append_user_message(text, now);
    tour::mark_completed(&mut s.tour_completed, 0);
    if text.contains('/') || text.contains("> ") { tour::mark_completed(&mut s.tour_completed, 7); }
    s.inspector.set_open(true);
    sync_view(s);
    s.toast("Coordinator routed 2 parallel threads in isolated worktrees (0 tokens)");
}

fn handle_tour_improve(s: &mut UiState, op: loom_core::hub::ImproveOp) {
    match op {
        loom_core::hub::ImproveOp::Run { target, draft } => {
            let improved = format!("{}\n\nTour sandbox · Read-only Depth helper runs with 0 tokens here.", draft.trim());
            s.apply(loom_core::hub::UiEvent::ImproveState {
                slug: TOUR_SLUG.into(),
                target,
                original: draft,
                state: loom_core::improve::ImprovePhase::Ready {
                    improved,
                    findings: vec![
                        "Top-pro gap: inspect real runtime paths, not only summaries.".into(),
                        "Rawest material: source files and failing tests in the worktree.".into(),
                        "Method: reproduce first, then make a targeted surgical fix.".into(),
                        "External proof: unit and headless UI tests passing.".into(),
                    ],
                    elapsed_secs: 1,
                    tool_count: 3,
                },
            });
        }
        loom_core::hub::ImproveOp::Cancel { target } => {
            s.apply(loom_core::hub::UiEvent::ImproveState { slug: TOUR_SLUG.into(), target, original: String::new(), state: loom_core::improve::ImprovePhase::Cleared });
        }
    }
}

pub fn handle_command(s: &mut UiState, cmd: Command) {
    let now = s.now();
    s.tour.get_or_insert_with(|| TourSim::new(now));
    match cmd {
        Command::Send { target: Target::Coordinator, text, .. } => handle_coord_send(s, now, &text),
        Command::Send { target: Target::Thread(_), .. } => { s.pending_sends.retain(|p| p.slug != TOUR_SLUG); s.toast("Tour sandbox · follow-up queued (0 tokens)"); }
        Command::AnswerDecision { pick, .. } => {
            let label = s.tour.get_or_insert_with(|| TourSim::new(now)).answer_decision(pick);
            tour::mark_completed(&mut s.tour_completed, 2); sync_view(s); s.toast(format!("Answered Needs-you card: \"{label}\" · Thread resumed"));
        }
        Command::UpdateCheck { id, patch, .. } => {
            let status = patch.done.map(|d| if d { loom_core::checks::Status::Confirmed } else { loom_core::checks::Status::Open });
            if s.tour.get_or_insert_with(|| TourSim::new(now)).update_check(id, status, patch.text, now) { tour::mark_completed(&mut s.tour_completed, 3); s.toast("All Safeguards settled · PR #42 ready to Land"); }
            sync_view(s);
        }
        Command::DeleteCheck { id, .. } => { s.tour.get_or_insert_with(|| TourSim::new(now)).checks.retain(|c| c.id != id); sync_view(s); }
        Command::RestoreCheck { check, .. } => { s.tour.get_or_insert_with(|| TourSim::new(now)).checks.push(*check); sync_view(s); }
        Command::AddCheck { text, .. } => { s.tour.get_or_insert_with(|| TourSim::new(now)).add_check(text, now); sync_view(s); }
        Command::Comment { op: loom_core::comments::CommentOp::Add { path, side, line, end_line, line_text, text }, .. } => { s.tour.get_or_insert_with(|| TourSim::new(now)).add_comment(path, side, (line, end_line), line_text, text, now); sync_view(s); s.toast("Line comment saved in Tour sandbox"); }
        Command::EditDiffLine { .. } => { if let Some(ne) = &mut s.nit_edit { ne.saving = false; } s.writes.record_error("nit-edit", "Tour sandbox is read-only. Inline edits save only in real project worktrees."); s.toast("Tour sandbox · inline edits are read-only (0 git side effects)"); }
        Command::LoadReview { tid, .. } => load_review(s, &tid),
        Command::Merge { .. } => { s.merge_press = None; match s.tour.get_or_insert_with(|| TourSim::new(now)).try_merge() { Ok(msg) => { tour::mark_completed(&mut s.tour_completed, 4); sync_view(s); s.toast(msg); } Err(msg) => s.toast(msg) } }
        Command::Memory { op: loom_core::hub::MemoryOp::SaveFile { file, text }, .. } => { s.tour.get_or_insert_with(|| TourSim::new(now)).memory_files.insert(file, text); tour::mark_completed(&mut s.tour_completed, 5); sync_view(s); s.toast("Saved in Tour Memory (in-memory only)"); }
        Command::Btw { op: loom_core::hub::BtwOp::Ask(question), .. } => { s.views.entry(TOUR_SLUG.into()).or_default().btw = Some(crate::state::BtwCard { busy: false, folded: false, question, answer: "Tour sandbox · `/btw` runs read-only without touching the conversation (0 tokens).".into(), error: None }); }
        Command::Btw { op: loom_core::hub::BtwOp::Cancel, .. } => { s.views.entry(TOUR_SLUG.into()).or_default().btw = None; }
        Command::ImprovePrompt { op, .. } => handle_tour_improve(s, op),
        Command::Delete { .. } | Command::Archive { .. } => { exit_state(s); s.toast("Exited disposable Tour sandbox"); }
        Command::OpenThread { .. } => { tour::mark_completed(&mut s.tour_completed, 1); sync_view(s); }
        Command::OpenProject { .. } | Command::LoadCheckpoints { .. } => sync_view(s),
        Command::Palette(loom_core::hub::PaletteOp::SearchMessages { slug, seq, query }) => handle_palette_search(s, now, slug, seq, query),
        Command::Refresh | Command::Recheck | Command::CreateProject { .. } | Command::RouteChoice { .. }
        | Command::StopCoordinator { .. } | Command::RestartCoordinator { .. } | Command::StartThread { .. }
        | Command::RemoveQueued { .. } | Command::SendQueuedNow { .. } | Command::Revert { .. }
        | Command::AnswerPermission { .. } | Command::AnswerQuestion { .. } | Command::Decision { .. } | Command::StopThread { .. }
        | Command::NudgeThread { .. } | Command::ResolveThread { .. } | Command::ReopenThread { .. }
        | Command::SetThreadModel { .. } | Command::ForceStopAndSwitchThreadModel { .. }
        | Command::ForceStopAndSwitchCoordinator { .. } | Command::SwitchParkedModel { .. }
        | Command::SetThreadQuiet { .. } | Command::SetThreadAutopilot { .. } | Command::ResumeAutopilot { .. }
        | Command::FixVerificationWithAutopilot { .. }
        | Command::PauseAllAutopilot { .. } | Command::StartSuggestion { .. } | Command::ApplyProposal { .. }
        | Command::SaveInstructions { .. } | Command::UpdateProject { .. } | Command::Routing { .. }
        | Command::AddLibrary { .. } | Command::RemoveLibrary { .. } | Command::RunAdvisor { .. }
        | Command::RemoveLink { .. } | Command::RestoreLink { .. } | Command::StopWaiting { .. }
        | Command::RestoreWait { .. } | Command::Pr { .. } | Command::SignAndPushPr { .. }
        | Command::SyncBase { .. } | Command::PushBase { .. } | Command::ForkThread { .. }
        | Command::PreviewLand { .. } | Command::RespondRemote { .. } | Command::ProjectQuery { .. } | Command::MoveBaseToOrigin { .. }
        | Command::RestoreBaseBackup { .. } | Command::AskRebase { .. } | Command::ContinueAfterLimit { .. }
        | Command::ResumeThread { .. } | Command::Pause { .. } | Command::Resume { .. }
        | Command::Unarchive { .. } | Command::Handoff { .. } | Command::DismissCard { .. }
        | Command::ContinueImport { .. } | Command::CheckFromComment { .. } | Command::UndoSafeguards { .. }
        | Command::Friction { .. } | Command::Principles { .. } | Command::Diagnostic { .. } | Command::Plan { .. } | Command::ProactiveIdeas { .. } | Command::DismissIdea { .. } | Command::Revoke { .. }
        | Command::SaveUi(_) | Command::ReportIdle | Command::UpdateConfig(_) | Command::LoadUsageAll
        | Command::Schedule { .. } | Command::SystemWillSleep | Command::SystemDidWake
        | Command::Comment { op: loom_core::comments::CommentOp::SetState { .. } | loom_core::comments::CommentOp::Delete { .. } | loom_core::comments::CommentOp::Send, .. }
        | Command::Memory { op: loom_core::hub::MemoryOp::DeleteFile { .. } | loom_core::hub::MemoryOp::Undo, .. } => {
            s.merge_press = None; sync_view(s); s.toast("Tour sandbox · simulated only (0 git/pi side effects)");
        }
    }
}

pub fn sandbox_pill(k: &Kit) -> El { theme::pill(k, TOUR_PILL, k.c.text_muted).key("tour-sandbox-pill").help("Simulated local sandbox · no pi tokens used and no real git branches created") }

pub fn guide_strip(s: &UiState, k: &Kit) -> Option<El> {
    if !s.is_tour_active() || s.tour_guide == crate::state::TourGuideVis::Dismissed { return None; }
    let idx = s.tour.as_ref().map_or(0, |t| t.step).min(STEPS.len() - 1);
    let step = STEPS[idx];
    let badge = row().key("tour-guide-step").h(20.0).px(6.0).center_y().radius(k.radius.sm).fill(k.c.layer_02).child(text(format!("{} / {}", idx + 1, STEPS.len())).font(theme::mono(k.ty.text_xsmall_medium)).color(k.c.text_base).nowrap());
    let prompt_str = format!("{}: {}", step.short, step.prompt);
    let prompt = trunc::wrap(text(prompt_str.clone()).key("tour-guide-prompt").font(k.ty.text_xsmall).color(k.c.text_muted), prompt_str).grow(1.0).shrink().min_w(0.0);
    let prev = Button::new("Back").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).disabled(idx == 0).help("Previous feature step").on_press(move |s: &mut UiState, tx: &mut Tx| { if idx > 0 { go_step(s, idx - 1, tx); } }).build(k).press_scale(theme::motion::PRESS_SCALE).key("tour-guide-prev");
    let last = idx + 1 == STEPS.len();
    let next = Button::new(if last { "Finish tour" } else { "Next" }).variant(ButtonVariant::Neutral).control_size(ControlSize::Regular).help(if last { "Complete the interactive feature guide" } else { "Next feature step" }).on_press(move |s: &mut UiState, tx: &mut Tx| { if last { s.toast("Tour guide finished · ready for your real project"); } else { go_step(s, idx + 1, tx); } }).build(k).press_scale(theme::motion::PRESS_SCALE).key("tour-guide-next");
    let close = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Dismiss feature guide").help("Dismiss feature guide · resume anytime in sidebar or ⌘K").row().on_press(dismiss).build().key("tour-guide-dismiss");
    Some(row().key("tour-guide").w_full().h(GUIDE_HEIGHT).min_h(GUIDE_HEIGHT).max_h(GUIDE_HEIGHT).px(theme::SHEET_PAD).gap(10.0).center_y().fill(k.c.layer_01).border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).role("region").label("Interactive feature guide").child(row().grow(1.0).shrink().min_w(0.0).gap(8.0).center_y().child(badge).child(prompt)).child(row().gap(6.0).center_y().child(prev).child(next).child(close)))
}

pub fn sidebar_chip(s: &UiState, k: &Kit) -> Option<El> {
    let dismissed = s.tour_guide == crate::state::TourGuideVis::Dismissed;
    if !s.is_tour_active() && !dismissed { return None; }
    let label = if dismissed { "Resume feature guide" } else { "Feature guide" };
    let step_num = s.tour.as_ref().map_or(s.tour_completed.len(), |t| (t.step + 1).min(STEPS.len()));
    Some(SidebarRow::new(label).detail(format!("{step_num}/{}", STEPS.len())).height(30.0).on_select(resume).build(k).help("Open or resume the 8-step interactive feature guide (⌘K)").key("sidebar-tour-guide"))
}

pub fn start_button(k: &Kit, key: &'static str) -> El { Button::new("Interactive feature tour").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Explore Loom's 8 core features in a disposable 0-token sandbox").on_press(open).build(k).press_scale(theme::motion::PRESS_SCALE).key(key) }
