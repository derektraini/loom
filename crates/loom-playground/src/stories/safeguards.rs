//! Tier 1 lab: `Components/Safeguards` — hosts real `loom_app::view::checks::{review_chip,
//! review_section, report_receipts, ask_verify_button}` with interactive Confirm, evidence
//! expansion, ⋯ menu, Remove + Undo toast, and smart-collapse popover.

use crate::side;
use crate::stories::ui_stage_frame;
use loom_app::bridge;
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::board;
use loom_app::view::checks;
use loom_core::checks::{Check, CheckSource, Evidence, Origin, Receipt, ReceiptKind, Seen, Status};
use loom_core::comments::Side as DiffSide;
use loom_core::model::{GitFacts, Project, ProjectStatus, StateKind, ThreadMeta, ThreadOrigin, ThreadState, Workspace};
use rune::{Cx, El, Story, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

const HEAD_SHA: &str = "a1b2c3d4e5f6";
const OLD_SHA: &str = "9876543210ab";
const TID: &str = "t-0001";

#[derive(Clone)]
pub struct SafeguardsLab {
    editable: bool,
    show_receipts: bool,
}

impl Default for SafeguardsLab {
    fn default() -> Self {
        Self { editable: true, show_receipts: true }
    }
}

pub fn story() -> Story<UiState> {
    Story::new("Components/Safeguards", init, view)
        .poll(bridge::poll)
        .side(side_panel)
        .trigger('v', "Verify all open", |s, _| {
            if let Some(v) = s.view_mut()
                && let Some(list) = v.checks.get_mut(TID)
            {
                for c in list.iter_mut() {
                    c.status = Status::Verified;
                    c.evidence = Some(Evidence {
                        text: "./bin/agent-cli gate --changed (exit 0)".to_owned(),
                        turn: 3,
                        head: Some(HEAD_SHA.to_owned()),
                        base_oid: None,
                        patch_id: None,
                        seen: Seen::Ran,
                        ..Evidence::default()
                    });
                }
            }
            s.board.ticks.clear();
        })
        .trigger('m', "Move branch head (make stale)", |s, _| {
            if let Some(v) = s.view_mut()
                && let Some(t) = v.threads.iter_mut().find(|t| t.id == TID)
            {
                t.git.head = Some("feedbeef1234".to_owned());
            }
        })
        .variant("Mixed (Verified, Stale, Needs You, Failed)", |_| {})
        .variant("All Verified (Smart-Collapsed Chip)", |s| {
            if let Some(v) = s.view_mut()
                && let Some(list) = v.checks.get_mut(TID)
            {
                for c in list.iter_mut() {
                    c.status = Status::Verified;
                    c.evidence = Some(Evidence {
                        text: "Verified at head".to_owned(),
                        turn: 3,
                        head: Some(HEAD_SHA.to_owned()),
                        seen: Seen::Ran,
                        ..Evidence::default()
                    });
                }
            }
        })
        .variant("Empty State", |s| {
            if let Some(v) = s.view_mut() {
                v.checks.insert(TID.to_owned(), Vec::new());
            }
        })
        .variant("Read-Only (Merged)", |s| {
            if let Some(l) = s.lab_mut::<SafeguardsLab>() {
                l.editable = false;
            }
        })
}

fn comment_check() -> Check {
    Check {
        id: 2,
        text: "Do the whole sum in integer cents".to_owned(),
        created: 1_796_000_010,
        origin: Origin::Comment,
        why: None,
        status: Status::Verified,
        evidence: Some(Evidence {
            text: "src/cart/total.rs:42 uses i64 cents".to_owned(),
            turn: 1,
            head: Some(OLD_SHA.to_owned()),
            stale_why: Some("changed file: src/cart/total.rs".to_owned()),
            seen: Seen::NotACommand,
            ..Evidence::default()
        }),
        source: Some(CheckSource {
            thread: TID.to_owned(),
            path: "src/cart/total.ts".to_owned(),
            side: DiffSide::New,
            line: 15,
            end_line: 16,
            line_text: "const total = sum(items);".to_owned(),
            comment: 1,
        }),
        updated: 1_796_000_020,
    }
}

fn sample_checks() -> Vec<Check> {
    vec![
        Check {
            id: 1,
            text: "Unit tests and gate pass with zero binary growth".to_owned(),
            created: 1_796_000_000,
            origin: Origin::Coordinator,
            why: Some("Required before landing workspace crate changes.".to_owned()),
            status: Status::Verified,
            evidence: Some(Evidence {
                text: "./bin/agent-cli gate --changed -> PASS (14/14 static, 18 tests)".to_owned(),
                turn: 2,
                head: Some(HEAD_SHA.to_owned()),
                seen: Seen::Ran,
                ..Evidence::default()
            }),
            source: None,
            updated: 1_796_000_040,
        },
        comment_check(),
        Check {
            id: 3,
            text: "Verify Light and Dark contrast on physical Display P3 panel".to_owned(),
            created: 1_796_000_020,
            origin: Origin::Agent,
            why: Some("Hardware color calibration requires human eyes.".to_owned()),
            status: Status::NeedsYou,
            evidence: Some(Evidence {
                text: "Check playground window on external monitor".to_owned(),
                turn: 2,
                head: Some(HEAD_SHA.to_owned()),
                seen: Seen::NotACommand,
                ..Evidence::default()
            }),
            source: None,
            updated: 1_796_000_050,
        },
        Check {
            id: 4,
            text: "No advisor blockers left unaddressed".to_owned(),
            created: 1_796_000_030,
            origin: Origin::Advisor,
            why: Some("Advisor flagged an unchecked unwrap in parser fallback.".to_owned()),
            status: Status::Failed,
            evidence: Some(Evidence {
                text: "src/parser.rs:88 unwrap() on empty token".to_owned(),
                turn: 2,
                head: Some(HEAD_SHA.to_owned()),
                seen: Seen::NotSeen,
                ..Evidence::default()
            }),
            source: None,
            updated: 1_796_000_060,
        },
    ]
}

fn sample_receipts() -> Vec<Receipt> {
    vec![
        Receipt {
            id: 1,
            kind: ReceiptKind::Verified,
            added: false,
            text: "Unit tests and gate pass with zero binary growth".to_owned(),
            why: None,
            evidence: Some("./bin/agent-cli gate -> PASS".to_owned()),
            seen: Seen::Ran,
        },
        Receipt {
            id: 3,
            kind: ReceiptKind::NeedsYou,
            added: true,
            text: "Verify Light and Dark contrast on physical Display P3 panel".to_owned(),
            why: Some("Only a person can check the physical display.".to_owned()),
            evidence: None,
            seen: Seen::NotACommand,
        },
    ]
}

fn init() -> UiState {
    let mut s = bridge::initial_state(bridge::Boot { home: None, providers: None, hub: false });
    s.current = Some("demo".to_owned());
    s.projects.push(Project {
        id: "p-demo".to_owned(),
        slug: "demo".to_owned(),
        name: "Checkout redesign".to_owned(),
        status: ProjectStatus::Active,
        next_thread: 2,
        ..Project::default()
    });
    let pv = s.views.entry("demo".to_owned()).or_default();
    pv.threads.push(ThreadMeta {
        id: TID.to_owned(),
        title: "Add Apple Pay checkout".to_owned(),
        state: ThreadState::from_old(StateKind::ReadyForReview, ""),
        provider: "pi".to_owned(),
        model: "claude-opus-5-5".to_owned(),
        effort: "medium".to_owned(),
        workspace: Workspace::Worktree {
            repo: "storefront".to_owned(),
            branch: "loom/demo/t-0001-apple-pay".to_owned(),
            base: "main".to_owned(),
            base_oid: Some(OLD_SHA.to_owned()),
        },
        cwd: "/tmp".to_owned(),
        origin: ThreadOrigin::Coordinator,
        turns: 2,
        started: true,
        git: GitFacts { ahead: 3, dirty: false, landed: false, head: Some(HEAD_SHA.to_owned()) },
        run_seq: 1,
        prepared: true,
        ..ThreadMeta::default()
    });
    pv.checks.insert(TID.to_owned(), sample_checks());
    s.set_lab(SafeguardsLab::default());
    s
}

fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<SafeguardsLab>().cloned().unwrap_or_default();
    let mut layer: Vec<El> = Vec::new();
    let head_sha = s.thread(TID).and_then(|t| t.git.head.as_deref());
    let list = board::checks_shown(s, TID);
    let unsettled: Vec<Check> = loom_core::checks::unsettled(&list, head_sha).into_iter().cloned().collect();

    let strip_chip = checks::review_chip(s, &k, TID, lab.editable, &mut layer);
    let primary_btn = if unsettled.is_empty() {
        Button::new("Merge into main")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Regular)
            .on_press(|s: &mut UiState| s.toast("Merge ready (all safeguards settled)"))
            .build(&k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("review-merge")
    } else {
        checks::ask_verify_button(&k, "demo", TID, &unsettled, head_sha)
    };

    let strip_bar = theme::lifted_card(&k)
        .key("safeguards-lab-strip")
        .w_full()
        .h(theme::STRIP)
        .px(14.0)
        .child(
            row()
                .w_full()
                .h_full()
                .gap(8.0)
                .center_y()
                .child(theme::pill(&k, "Ready for review", k.c.success.icon))
                .children(strip_chip)
                .child(spacer())
                .child(primary_btn),
        );

    let mut stack = col().key("safeguards-lab").w_full().gap(12.0).child(strip_bar);
    if let Some(section) = checks::review_section(s, &k, TID, lab.editable, &mut layer) {
        stack = stack.child(k.scroll_bar(
            col().key("safeguards-lab-scroll").w_full().max_h(420.0).min_h(0.0).shrink().scroll(rune::ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(section),
        ));
    } else {
        stack = stack.child(
            theme::lifted_card(&k)
                .padding(14.0)
                .child(text("All safeguards are settled — the Review card collapsed into the strip chip above (click the shield chip to inspect or add).").font(k.ty.caption()).color(k.c.text_muted).wrap()),
        );
    }

    if lab.show_receipts {
        let receipts_card = theme::lifted_card(&k)
            .key("safeguards-lab-receipts")
            .pt(12.0)
            .gap(8.0)
            .child(row().px(14.0).child(theme::heading(&k, "Report-card receipts (real checks::report_receipts)")))
            .child(checks::report_receipts(s, &k, TID, 10, &sample_receipts(), lab.editable));
        stack = stack.child(receipts_card);
    }

    ui_stage_frame(s, &k, theme::WIDE, stack, layer)
}

fn side_panel(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<SafeguardsLab>().cloned().unwrap_or_default();
    let editable = side::switch_row(&k, "sg-editable", "Editable", lab.editable, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<SafeguardsLab>() {
            l.editable = !l.editable;
        }
    });
    let receipts = side::switch_row(&k, "sg-receipts", "Show report receipts", lab.show_receipts, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<SafeguardsLab>() {
            l.show_receipts = !l.show_receipts;
        }
    });
    let reset = side::action_btn(&k, "sg-reset", "Reset safeguards", ButtonVariant::Outline, |s: &mut UiState, _: &mut Tx| {
        *s = init();
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Safeguards options", [editable, receipts]))
        .child(side::section(&k, "Actions", [reset]))
}
