//! Tier 1 lab: `Components/Log Card` — hosts the real `loom_app::view::log_card::card`
//! with interactive Pause/Resume, severity filter tabs, recessed well, Value Inks, and scripted
//! streaming line triggers (`Play::after`).

use crate::side;
use crate::stories::ui_stage_frame;
use loom_app::bridge;
use loom_app::dither;
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::log_card::{self, Source};
use loom_core::model::ToolStatus;
use rune::{Cx, El, Story, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

const LOG_ID: &str = "t-lab:1";
const LOG_KEY: &str = "log:1";

const SAMPLE_LINES: &[&str] = &[
    "11:27:01 info starting build target=loom-playground jobs=12",
    "11:27:01 info compiling loom-app v0.7.1 profile=dev",
    "11:27:02 warn unused scene fixture route=scenes/lane_c.rs line=42",
    "11:27:02 info running 18 tests suite=ui_smoke filter=playground",
    "11:27:03 info test result: ok passed=18 failed=0 ms=182",
    "11:27:03 info rendering snapshot path=.scratch/pg-dark.png scale=2",
    "11:27:04 warn fallback font skipped family=\"Allo Variable\" reason=headless",
    "11:27:04 info verifying contrast component=PricingTable ratio=11.2",
    "11:27:05 info checking bounds viewport=1280x800 overflow=0",
    "11:27:05 info tree validated keys=14 warnings=0",
    "11:27:06 info cache hit artifact=libloom_core.rmeta ms=4",
    "11:27:06 warn slow query rows=1284 timeout=5923ms",
    "11:27:07 info bundle verified path=target/debug/loom-playground",
    "11:27:07 info finished step=gate ok=true",
    "11:27:08 info cleaning temp dir dir=.scratch/run-19",
    "11:27:08 info ready status=healthy",
    "11:27:09 error assertion failed expected>=4.5 actual=3.1 file=src/theme.rs:148",
    "Command exited with code 101",
];

const PLAIN_LINES: &[&str] = &[
    "Checking workspace dependencies...",
    "Compiling loom-core v0.7.1",
    "Compiling loom-app v0.7.1",
    "Compiling loom-playground v0.7.1",
    "Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.42s",
];

#[derive(Clone)]
pub struct LogCardLab {
    status: ToolStatus,
    plain_only: bool,
    timestamps: bool,
    visible_lines: usize,
    extra_lines: Vec<String>,
    last_dither_clock: f64,
}

impl Default for LogCardLab {
    fn default() -> Self {
        Self {
            status: ToolStatus::Running,
            plain_only: false,
            timestamps: true,
            visible_lines: 8,
            extra_lines: Vec::new(),
            last_dither_clock: 0.0,
        }
    }
}

impl LogCardLab {
    fn is_live(&self) -> bool {
        self.status == ToolStatus::Running
    }

    fn is_failed(&self) -> bool {
        self.status == ToolStatus::Error
    }

    fn text(&self) -> String {
        let base: Vec<String> = if self.plain_only {
            PLAIN_LINES.iter().take(self.visible_lines).map(|l| (*l).to_owned()).collect()
        } else {
            let mut lines: Vec<String> = SAMPLE_LINES
                .iter()
                .filter(|l| self.is_failed() || (!l.contains("error") && !l.starts_with("Command exited")))
                .take(self.visible_lines)
                .map(|l| {
                    if self.timestamps {
                        (*l).to_owned()
                    } else {
                        l.split_once(' ').map_or_else(|| (*l).to_owned(), |(_, rest)| rest.to_owned())
                    }
                })
                .collect();
            if self.is_failed() && !lines.iter().any(|l| l.starts_with("Command exited")) {
                lines.push("11:27:09 error assertion failed expected>=4.5 actual=3.1 file=src/theme.rs:148".to_owned());
                lines.push("Command exited with code 101".to_owned());
            }
            lines
        };
        let mut all = base;
        all.extend(self.extra_lines.iter().cloned());
        let mut out = all.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    fn append_line(&mut self, msg: &str) {
        let n = self.visible_lines + self.extra_lines.len() + 1;
        let line = if self.timestamps { format!("11:27:{:02} {msg}", (10 + n) % 60) } else { msg.to_owned() };
        self.extra_lines.push(line);
    }
}

pub fn story() -> Story<UiState> {
    Story::new("Components/Log Card", init, view)
        .poll(poll)
        .side(side_panel)
        .trigger('l', "Stream next line", |s, _| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Running;
                let next = lab.extra_lines.len() + 1;
                lab.append_line(&format!("info streamed line seq={next} ms={}", 40 + next * 13));
            }
        })
        .trigger('f', "Inject error & fail", |s, _| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Error;
                lab.append_line("error process terminated signal=SIGABRT code=101");
            }
        })
        .trigger('s', "Stream burst (3 lines)", |s, play| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Running;
                lab.append_line("info burst started workers=3");
            }
            play.after(0.45, |s, play| {
                if let Some(lab) = s.lab_mut::<LogCardLab>() {
                    lab.append_line("warn slow frame duration=19ms target=16.6ms");
                }
                play.after(0.45, |s, _| {
                    if let Some(lab) = s.lab_mut::<LogCardLab>() {
                        lab.append_line("info test result: ok passed=24 failed=0");
                    }
                });
            });
        })
        .variant("Streaming (Live)", |_| {})
        .variant("Passed (Mixed Levels)", |s| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Ok;
                lab.visible_lines = 14;
            }
        })
        .variant("Failed (Exit 101)", |s| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Error;
                lab.visible_lines = 12;
            }
        })
        .variant("Plain Output (No Levels)", |s| {
            if let Some(lab) = s.lab_mut::<LogCardLab>() {
                lab.status = ToolStatus::Ok;
                lab.plain_only = true;
                lab.visible_lines = 5;
            }
        })
}

fn init() -> UiState {
    let mut s = bridge::initial_state(bridge::Boot { home: None, providers: None, hub: false });
    s.field = dither::Field::at(dither::Mode::Tool { active: 1 });
    s.field_live.publish(s.field.frame());
    s.set_lab(LogCardLab::default());
    s
}

fn poll(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = bridge::poll(s, clock, tx);
    let live = s.lab::<LogCardLab>().is_some_and(LogCardLab::is_live);
    if live && !s.reduced_motion.get() {
        let last = s.lab::<LogCardLab>().map_or(clock, |l| l.last_dither_clock);
        let dt = (clock - last).clamp(0.0, 0.1) as f32;
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.last_dither_clock = clock;
        }
        s.field.retarget(dither::Mode::Tool { active: 1 });
        if s.field.step(dt.max(1.0 / 60.0)) || dt > 0.0 {
            s.field_live.publish(s.field.frame());
            tx.wake_at(clock + 1.0 / 30.0);
        }
        changed = true;
    }
    changed
}

fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    s.reduced_motion.set(cx.is_reduced_motion());
    let lab = s.lab::<LogCardLab>().cloned().unwrap_or_default();
    let status = lab.status;
    let meta = match status {
        ToolStatus::Running => "Bash · running",
        ToolStatus::Error => "Bash · failed",
        ToolStatus::Ok | ToolStatus::Interrupted => "Bash · passed",
    };
    let raw = lab.text();
    let content = if log_card::is_open(s, LOG_ID, status) {
        log_card::card(
            s,
            &k,
            Source {
                id: LOG_ID.to_owned(),
                key: LOG_KEY.to_owned(),
                title: "Output".to_owned(),
                meta: meta.to_owned(),
                failed: lab.is_failed(),
                source: "./bin/agent-cli test -p loom-playground".to_owned(),
                text: &raw,
                live: lab.is_live(),
            },
        )
    } else {
        theme::lifted_card(&k)
            .key("log-card-collapsed")
            .padding(14.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(text("Output folded by user").font(k.ty.small).color(k.c.text_muted))
                    .child(
                        Button::new("Show output")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut UiState| log_card::toggle(s, LOG_ID, false))
                            .build(&k)
                            .press_scale(theme::motion::PRESS_SCALE)
                            .key("log-lab-reopen"),
                    ),
            )
    };
    ui_stage_frame(s, &k, theme::COLUMN, content, Vec::new())
}

fn side_panel(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<LogCardLab>().cloned().unwrap_or_default();
    let live = side::switch_row(&k, "log-side-live", "Live streaming", lab.is_live(), |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.status = if l.is_live() { ToolStatus::Ok } else { ToolStatus::Running };
        }
    });
    let failed = side::switch_row(&k, "log-side-failed", "Failed (exit 101)", lab.is_failed(), |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.status = if l.is_failed() { ToolStatus::Ok } else { ToolStatus::Error };
        }
    });
    let ts = side::switch_row(&k, "log-side-ts", "Show timestamps", lab.timestamps, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.timestamps = !l.timestamps;
        }
    });
    let plain = side::switch_row(&k, "log-side-plain", "Plain lines (no levels)", lab.plain_only, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.plain_only = !l.plain_only;
        }
    });
    let rows = side::slider_row(
        &k,
        side::SliderSpec {
            key: "log-side-rows",
            label: "Base log lines",
            value: lab.visible_lines as f32,
            range: 2.0..=16.0,
            step: 1.0,
            readout: format!("{} lines", lab.visible_lines),
        },
        |s: &mut UiState, v, _| {
            if let Some(l) = s.lab_mut::<LogCardLab>() {
                l.visible_lines = v.round() as usize;
            }
        },
    );
    let append = side::action_btn(&k, "log-side-append", "Append live line", ButtonVariant::Outline, |s: &mut UiState, _: &mut Tx| {
        if let Some(l) = s.lab_mut::<LogCardLab>() {
            l.status = ToolStatus::Running;
            let n = l.extra_lines.len() + 1;
            l.append_line(&format!("info incremental build step={n} ms={}", 12 + n * 7));
        }
    });
    let reset = side::action_btn(&k, "log-side-reset", "Reset log card", ButtonVariant::Ghost, |s: &mut UiState, _: &mut Tx| {
        s.log_cards.clear();
        s.log_streams.borrow_mut().clear();
        s.set_lab(LogCardLab::default());
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Stream state", [live, failed, ts, plain, rows]))
        .child(side::section(&k, "Actions", [append, reset]))
}
