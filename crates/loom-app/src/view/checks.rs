//! A thread's safeguards in the UI: the "Safeguards" section of the Review page, the thread strip
//! popover, report-card receipts, and the Coordinator board's read-only readiness rows. All four
//! surfaces share the same status glyphs, expandable evidence lines, origin tags, Confirm, Remove
//! (with Undo), and Add field.

use crate::state::{Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::checks::{self, Check, Origin, Seen, Status};
use loom_core::hub::{Command, SendMode, Target};
use rune::{Align, El, ScrollSpec, Side, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Menu, MenuItem, Placement, TextInput};

/// The kit's standard control height (a Regular button): row icons and status glyphs sit in at
/// least this square, whatever the size of the mark inside.
pub const CONTROL_HIT: f32 = 24.0;

/// Key rail width inside 760 pt Review cards (DESIGN.md / t-0327).
pub const KV_KEY_WIDE: f32 = 156.0;
/// Key rail width inside 500 pt popovers and the Ready-to-Land drawer.
pub const KV_KEY_COMPACT: f32 = 136.0;
/// Fixed-width trailing age + chevron slot for 0 px horizontal CLS on expand/collapse.
const TRAIL_W: f32 = 54.0;
/// Shared Vertical Rail indent for expanded KV groups: `CONTROL_HIT (24) + row gap (8) = 32 pt`.
const KV_RAIL_INDENT: f32 = CONTROL_HIT + 8.0;

/// Empty-state words on Review when a thread has no safeguards yet.
pub const EMPTY_HINT: &str = "No safeguards yet. The agent adds them when it spots a risk. You can add one too, for example 'Run the migration on staging'.";

/// "2 of 3 verified", "No safeguards". Uses `Check::settled(head)` so Verified at the current
/// branch head and Confirmed both count as settled, and Stale rows do not.
pub fn count_text(list: &[Check], head: Option<&str>) -> String {
    if list.is_empty() {
        return "No safeguards".to_owned();
    }
    let settled = list.iter().filter(|c| c.settled(head)).count();
    format!("{} of {} verified", loom_core::words::number(settled), loom_core::words::number(list.len()))
}

/// The message "Ask to verify" posts to a thread for all unsettled safeguards.
pub fn ask_verify_message(unsettled: &[Check], head: Option<&str>) -> String {
    let what = loom_core::words::plural(unsettled.len(), "safeguard");
    let list = checks::format_list(unsettled, head);
    format!("Verify the unsettled {what} with fresh evidence from this branch. Mark `needs_you` if only the user can check it:\n{list}")
}

fn ask_recheck_message(check: &Check, head: Option<&str>) -> String {
    let list = checks::format_list(std::slice::from_ref(check), head);
    format!("Recheck this safeguard with fresh evidence from this branch:\n{list}")
}

/// The Merge block's primary Contrast action when one or more safeguards are unsettled.
pub fn ask_verify_button(k: &Kit, slug: &str, tid: &str, unsettled: &[Check], head: Option<&str>) -> El {
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let msg = ask_verify_message(unsettled, head);
    let help = format!("Send the {} to this thread to verify with fresh evidence", loom_core::words::plural(unsettled.len(), "unsettled safeguard"));
    Button::new("Ask to verify")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .help(help)
        .on_press(move |s: &mut UiState| {
            s.send(Command::Send { slug: sl.clone(), target: Target::Thread(th.clone()), text: msg.clone(), mode: SendMode::Now });
            s.screen = Screen::Main;
            s.open_thread(&th);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-ask-verify")
}

/// Confirm a safeguard: shows Confirmed at once via optimistic ticks, and reverts if the save fails.
pub(super) fn confirm(s: &mut UiState, tid: &str, id: u64) {
    super::board::tick(s, tid, id, true);
}

pub(super) fn add(s: &mut UiState, tid: &str) {
    let Some(slug) = s.current.clone() else { return };
    let text = s.check_edit.text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    // Adding an unsettled safeguard on Review expands the inline card, so close the strip popover.
    if s.open_menu.as_deref() == Some(format!("review-safeguards:{tid}").as_str()) {
        s.open_menu = None;
    }
    s.send(Command::AddCheck { slug, tid: tid.to_owned(), text });
    s.check_edit.clear();
}

/// Remove a safeguard at once; the toast's Undo puts it back as it was (undo over confirm).
pub(super) fn remove(s: &mut UiState, tid: &str, check: &Check) {
    let Some(slug) = s.current.clone() else { return };
    if s.open_menu.as_deref() == Some(format!("thread-safeguards:{tid}").as_str()) && s.checks(tid).len() <= 1 {
        s.open_menu = None;
    }
    s.send(Command::DeleteCheck { slug: slug.clone(), tid: tid.to_owned(), id: check.id });
    s.toast_undo("Removed the safeguard", Command::RestoreCheck { slug, tid: tid.to_owned(), check: Box::new(check.clone()) });
}

fn dismiss_advisor_batch(s: &mut UiState, tid: &str, list: &[Check]) {
    let Some(slug) = s.current.clone() else { return };
    if list.is_empty() { return; }
    for c in list {
        s.send(Command::DeleteCheck { slug: slug.clone(), tid: tid.to_owned(), id: c.id });
    }
    let n = list.len();
    s.toast_local_undo(
        format!("Dismissed {n} Advisor checks"),
        crate::state::LocalUndo::RestoreChecks { slug, tid: tid.to_owned(), checks: list.to_vec() },
    );
}

fn origin_info(o: Origin) -> (&'static str, &'static str, &'static str) {
    match o {
        Origin::Coordinator => ("Added by Coordinator", "Coordinator", "coordinator"),
        Origin::Agent => ("Added by agent", "Agent", "agent"),
        Origin::User => ("Added by you", "You", "user"),
        Origin::Comment => ("From comment", "Diff comment", "comment"),
        Origin::Advisor => ("Flagged by Advisor", "Advisor", "advisor"),
        Origin::Project => ("Required project gate", "Required project gate", "project"),
    }
}

fn short_sha(h: &str) -> String { h.chars().take(7).collect() }

/// Ensure `fg` meets >= 4.5:1 WCAG AA contrast on `bg`, stepping toward `towards` only if needed.
fn ensure_aa(fg: rune::Color, bg: rune::Color, towards: rune::Color) -> rune::Color {
    if theme::contrast(fg, bg) >= 4.5 { return fg; }
    [0.2, 0.35, 0.5, 0.65, 0.85, 1.0].into_iter().map(|s| fg.mix(towards, s)).find(|&c| theme::contrast(c, bg) >= 4.5).unwrap_or(towards)
}

pub(crate) fn drawer_well_bg(k: &Kit, selected: bool) -> rune::Color {
    let parent = if selected { k.c.bg_base.mix(k.c.text_accent, theme::selected_fill(k).a) } else { k.c.layer_01 };
    parent.mix(k.c.layer_02, 0.55)
}
pub(crate) fn kv_sub_ink(k: &Kit, bg: rune::Color) -> rune::Color { ensure_aa(k.c.text_faint, bg, k.c.text_muted) }
pub(crate) fn kv_state_ink(k: &Kit, ink: rune::Color, bg: rune::Color) -> rune::Color { ensure_aa(ink, bg, k.c.text_base) }

/// Compact tabular relative age for the fixed-width trailing slot (`now`, `4m`, `1h`, `2d`).
pub(crate) fn compact_age(now: i64, ts: i64) -> String {
    if ts <= 0 { return String::new(); }
    match (now - ts).max(0) {
        0..=59 => "now".to_owned(),
        60..=3599 => format!("{}m", (now - ts).max(0) / 60),
        3600..=86_399 => format!("{}h", (now - ts).max(0) / 3600),
        d => format!("{}d", d / 86_400),
    }
}

fn human_age(now: i64, ts: i64) -> String {
    match (now - ts).max(0) {
        0..=59 => "Just now".to_owned(),
        60..=119 => "1 minute ago".to_owned(),
        d @ 120..=3599 => format!("{} minutes ago", d / 60),
        3600..=7199 => "1 hour ago".to_owned(),
        d @ 7200..=86_399 => format!("{} hours ago", d / 3600),
        86_400..=172_799 => "1 day ago".to_owned(),
        d @ 172_800..=604_799 => format!("{} days ago", d / 86_400),
        _ => loom_core::clock::format_local(ts),
    }
}

fn comma_u64(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) { out.push(','); }
        out.push(ch);
    }
    out
}

pub(crate) fn format_bytes_human(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} B"),
        1_000..=999_999 => format!("{:.1} KB", bytes as f64 / 1_000.0),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
        _ => format!("{:.2} GB", bytes as f64 / 1_000_000_000.0),
    }
}

fn format_bytes_delta(delta: i64, two_dec: bool) -> String {
    let (sign, abs) = (if delta >= 0 { "+" } else { "-" }, delta.unsigned_abs());
    match abs {
        0..=999 => format!("{sign}{abs} B"),
        1_000..=999_999 => format!("{sign}{:.1} KB", abs as f64 / 1_000.0),
        1_000_000..=999_999_999 if two_dec => format!("{sign}{:.2} MB", abs as f64 / 1_000_000.0),
        1_000_000..=999_999_999 => format!("{sign}{:.1} MB", abs as f64 / 1_000_000.0),
        _ => format!("{sign}{:.2} GB", abs as f64 / 1_000_000_000.0),
    }
}

pub(crate) fn format_duration_human(secs: u64) -> String {
    if secs <= 60 { return format!("{secs}s"); }
    let (d, h, m, s) = (secs / 86_400, (secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    if d > 0 { if h > 0 { format!("{d}d {h}h") } else { format!("{d}d") } }
    else if h > 0 { if m > 0 { format!("{h}h {m}m") } else { format!("{h}h") } }
    else if s > 0 { format!("{m}m {s}s") } else { format!("{m}m") }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RatchetReading { pub measured: u64, pub baseline: u64, pub delta: i64, pub is_bytes: bool }

impl RatchetReading {
    pub(crate) fn human_measured(&self) -> String { if self.is_bytes { format_bytes_human(self.measured) } else { comma_u64(self.measured) } }
    pub(crate) fn human_baseline(&self) -> String { if self.is_bytes { format_bytes_human(self.baseline) } else { comma_u64(self.baseline) } }
    fn delta_str(&self, two_dec: bool) -> String {
        if self.is_bytes { format_bytes_delta(self.delta, two_dec) }
        else { format!("{}{}", if self.delta >= 0 { "+" } else { "-" }, comma_u64(self.delta.unsigned_abs())) }
    }
    pub(crate) fn collapsed_summary(&self) -> String {
        match self.delta.cmp(&0) {
            std::cmp::Ordering::Equal => format!("{} (at baseline)", self.human_measured()),
            std::cmp::Ordering::Greater => format!("{} ({} over baseline)", self.human_measured(), self.delta_str(false)),
            std::cmp::Ordering::Less => format!("{} ({} under baseline)", self.human_measured(), self.delta_str(false)),
        }
    }
    pub(crate) fn expanded_delta(&self) -> String {
        if self.delta == 0 { return "At baseline (0.0%)".to_owned(); }
        let base = self.delta_str(true);
        if self.baseline == 0 { return base; }
        let pct = (self.delta as f64 / self.baseline as f64) * 100.0;
        format!("{base} ({}{pct:.1}%)", if pct >= 0.0 { "+" } else { "" })
    }
    pub(crate) fn raw_measured_sub(&self) -> String {
        if self.is_bytes { format!("{} bytes (metric={})", comma_u64(self.measured), self.measured) } else { format!("metric={}", self.measured) }
    }
    pub(crate) fn raw_baseline_sub(&self) -> String {
        if self.is_bytes { format!("{} bytes · ratchet_baselines.json", comma_u64(self.baseline)) } else { format!("baseline={} · ratchet_baselines.json", self.baseline) }
    }
    pub(crate) fn raw_delta_sub(&self) -> String {
        let sign = match self.delta.cmp(&0) { std::cmp::Ordering::Greater => "+", std::cmp::Ordering::Less => "-", std::cmp::Ordering::Equal => "" };
        if self.is_bytes { format!("{sign}{} bytes", comma_u64(self.delta.unsigned_abs())) } else { format!("{sign}{}", comma_u64(self.delta.unsigned_abs())) }
    }
}

fn parse_prefixed_u64(text: &str, prefix: &str) -> Option<u64> {
    let digits: String = text[text.find(prefix)? + prefix.len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

fn has_byte_unit(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| {
        let low = t.to_ascii_lowercase();
        let unit = if low.starts_with(|c: char| c.is_ascii_digit()) { low.trim_start_matches(|c: char| c.is_ascii_digit()) } else { low.as_str() };
        matches!(unit, "b" | "byte" | "bytes" | "kb" | "mb" | "gb" | "kib" | "mib" | "gib")
    })
}

pub(crate) fn parse_ratchet(text: &str) -> Option<RatchetReading> {
    let (measured, baseline) = (parse_prefixed_u64(text, "metric=")?, parse_prefixed_u64(text, "baseline=")?);
    Some(RatchetReading { measured, baseline, delta: measured as i64 - baseline as i64, is_bytes: has_byte_unit(text) })
}

fn split_token_punct(tok: &str) -> (&str, &str, &str) {
    let s = tok.find(|c: char| c.is_ascii_alphanumeric() || c == '+' || c == '-').unwrap_or(tok.len());
    let e = tok.rfind(|c: char| c.is_ascii_alphanumeric()).map_or(s, |i| i + 1);
    if s >= e { ("", tok, "") } else { (&tok[..s], &tok[s..e], &tok[e..]) }
}

fn parse_human_secs(s: &str) -> Option<String> { s.parse::<f64>().ok().filter(|&v| v.is_finite() && v > 60.0).map(|v| format_duration_human(v.round() as u64)) }
fn fmt_signed_bytes(core: &str, v: i64) -> String { if core.starts_with(['+', '-']) { format_bytes_delta(v, false) } else { format_bytes_human(v.unsigned_abs()) } }

/// Sanitize collapsed summary lines so raw `t-NNNN`, raw bytes, and raw seconds (> 60s) never leak.
pub(crate) fn humanize_collapsed_with(raw: &str, mut thread_title: impl FnMut(&str) -> Option<String>) -> String {
    let (words, byte_ctx): (Vec<&str>, bool) = (raw.split_whitespace().collect(), has_byte_unit(raw));
    let (mut out, mut i) = (Vec::with_capacity(words.len()), 0);
    while i < words.len() {
        let (pre, core, post) = split_token_punct(words[i]);
        if i + 1 < words.len() {
            let next_clean = words[i + 1].trim_matches(|c: char| !c.is_ascii_alphabetic()).to_ascii_lowercase();
            let next_trail = words[i + 1].trim_start_matches(|c: char| c.is_ascii_alphabetic());
            if matches!(next_clean.as_str(), "b" | "byte" | "bytes") && let Ok(v) = core.parse::<i64>() && v.unsigned_abs() >= 1_000 {
                out.push(format!("{pre}{}{next_trail}", fmt_signed_bytes(core, v)));
                i += 2;
                continue;
            }
            if matches!(next_clean.as_str(), "sec" | "secs" | "second" | "seconds") && let Some(dur) = parse_human_secs(core) {
                out.push(format!("{pre}{dur}{next_trail}"));
                i += 2;
                continue;
            }
        }
        if core.strip_prefix("t-").is_some_and(|d| d.len() >= 4 && d.chars().all(|c| c.is_ascii_digit())) {
            out.push(format!("{pre}{}{post}", thread_title(core).unwrap_or_else(|| "another thread".to_owned())));
        } else if let Some(val) = core.strip_prefix("metric=").and_then(|d| d.parse::<u64>().ok()) {
            let f = if byte_ctx && val >= 1_000 { format_bytes_human(val) } else { comma_u64(val) };
            out.push(format!("{pre}{f}{post}"));
        } else if let Some(num) = core.strip_suffix('B') && let Ok(v) = num.parse::<i64>() && v.unsigned_abs() >= 1_000 {
            out.push(format!("{pre}{}{post}", fmt_signed_bytes(num, v)));
        } else if let Some(dur) = core.strip_suffix('s').and_then(parse_human_secs) {
            out.push(format!("{pre}{dur}{post}"));
        } else {
            out.push(words[i].to_owned());
        }
        i += 1;
    }
    out.join(" ")
}

fn humanize_collapsed(s: &UiState, raw: &str) -> String {
    humanize_collapsed_with(raw, |id| s.thread(id).map(|t| t.title.clone()))
}

pub(crate) fn is_expandable(t: &Check) -> bool {
    t.evidence.is_some() || t.why.as_deref().is_some_and(|w| !w.trim().is_empty()) || t.source.is_some()
}

pub(super) fn status_glyph(k: &Kit, state: &str, prefix: &str) -> El {
    let (icon, ink, tip) = match state {
        "Running" => (&theme::REBUILD, k.c.text_accent, "Running host check outside the sandbox"),
        "Verified" => (&theme::STEP_DONE, k.c.success.icon, "Verified at this commit"),
        "Confirmed" => (&theme::CHECK, k.c.success.icon, "Confirmed by you"),
        "Stale" => (&theme::REBUILD, k.c.warning.icon, "Stale: the branch moved since this was verified"),
        "Failed" => (&theme::STEP_FAILED, k.c.danger.icon, "Failed"),
        "Needs you" => (&theme::WARN, k.c.warning.icon, "Needs you: the agent cannot check this itself"),
        _ => (&theme::STEP_PENDING, k.c.text_faint, "Open: not verified yet"),
    };
    row().key(format!("{prefix}:status")).size(CONTROL_HIT, CONTROL_HIT).center().help(tip).a11y_hidden().child(rune::icon(icon, 15.0).color(ink).a11y_hidden())
}

pub(super) fn seen_label(k: &Kit, key: String, seen: Seen) -> Option<El> {
    match seen {
        Seen::Ran => Some(text("Ran this turn").key(key).font(k.ty.text_xsmall).color(k.c.success.icon).nowrap()),
        Seen::NotSeen => Some(text("Not seen in this turn").key(key).font(k.ty.text_xsmall).color(k.c.warning.icon).nowrap()),
        Seen::NotACommand => None,
    }
}

fn seen_phrase(ev: &checks::Evidence) -> Option<String> {
    match ev.seen {
        Seen::Ran if ev.turn > 0 => Some(format!("Ran in turn {}", ev.turn)),
        Seen::Ran => Some("Ran this turn".to_owned()),
        Seen::NotSeen if ev.turn > 0 => Some(format!("Not seen in turn {}", ev.turn)),
        Seen::NotSeen => Some("Not seen this turn".to_owned()),
        Seen::NotACommand => None,
    }
}

/// Collapsed Line 2 lead word, ink, weight, and optional middle summary segment (origin renders
/// separately with `:origin` / `:ref` keys so diff-comment links stay intact on the same 1 line).
fn collapsed_summary_parts(s: &UiState, k: &Kit, t: &Check, state: &str, bg: rune::Color) -> (&'static str, rune::Color, bool, Option<String>) {
    let ev = t.evidence.as_ref();
    let ev_text = ev.map(|e| e.text.trim()).filter(|w| !w.is_empty());
    let ratchet = ev_text.and_then(parse_ratchet);
    match state {
        "Verified" => {
            let mid = ratchet.map(|r| r.collapsed_summary()).or_else(|| ev.and_then(seen_phrase)).or_else(|| ev.map(|e| e.turn).filter(|&n| n > 0).map(|n| format!("Turn {n}")));
            ("Verified", kv_state_ink(k, k.c.success.icon, bg), true, mid)
        }
        "Stale" => {
            let mid = ev.and_then(|e| e.stale_why.as_deref()).map(str::trim).filter(|w| !w.is_empty()).map(|w| humanize_collapsed(s, w)).unwrap_or_else(|| "Branch moved since verified".to_owned());
            ("Stale", kv_state_ink(k, k.c.warning.icon, bg), true, Some(mid))
        }
        "Failed" => {
            let mid = ratchet.map(|r| r.collapsed_summary()).or_else(|| ev_text.map(|e| humanize_collapsed(s, e))).or_else(|| ev.and_then(seen_phrase)).unwrap_or_else(|| "Reported failed".to_owned());
            ("Failed", kv_state_ink(k, k.c.danger.icon, bg), true, Some(mid))
        }
        "Needs you" => ("Needs you", kv_state_ink(k, k.c.warning.icon, bg), true, Some(ev_text.map(|e| humanize_collapsed(s, e)).unwrap_or_else(|| "Check this yourself".to_owned()))),
        "Confirmed" => ("Confirmed by you", k.c.text_muted, false, None),
        _ => ("Not verified yet", k.c.text_muted, false, None),
    }
}

fn copy_chip(k: &Kit, display: String, copy_val: String, color: rune::Color, key: String, toast: &'static str) -> El {
    let chip_text = trunc::middle(text(display.clone()).font(theme::mono(k.ty.text_xsmall)).color(color), display).shrink().min_w(0.0);
    row().key(key).px(6.0).py(1.0).max_w_full().min_w(0.0).radius(k.radius.sm).fill(theme::log_well(k)).border(1.0, k.c.border_weak).hover(k.c.hover)
        .role("button").label(format!("Copy {copy_val}")).help("Click to copy").focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(&copy_val); s.toast(toast); })
        .child(chip_text)
}

fn kv_pair(k: &Kit, key_w: f32, sub_ink: rune::Color, label: &str, val_el: El, sub: Option<String>) -> El {
    let mut vc = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(val_el);
    if let Some(s) = sub { vc = vc.child(text(s).font(theme::mono(k.ty.caption())).color(sub_ink).wrap_anywhere()); }
    row().w_full().min_w(0.0).gap(12.0).items_start().child(text(label).font(k.ty.text_xsmall).color(sub_ink).w(key_w).nowrap()).child(vc)
}

fn kv_text(k: &Kit, key_w: f32, sub_ink: rune::Color, label: &str, val: impl Into<String>, sub: Option<String>) -> El {
    kv_pair(k, key_w, sub_ink, label, text(val.into()).font(k.ty.text_xsmall).color(k.c.text_base).wrap(), sub)
}

fn kv_group(k: &Kit, title: &str, pairs: Vec<El>) -> El {
    let list = pairs.into_iter().fold(col().w_full().gap(6.0), |c, p| c.child(p));
    col().w_full().gap(5.0).child(text(title).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()).child(list)
}

fn kv_evidence_group(k: &Kit, cfg: &RowShell<'_>, state: &str, sub_ink: rune::Color) -> Option<El> {
    let (t, key_w, ev) = (cfg.check, cfg.key_w, cfg.check.evidence.as_ref());
    let mut e_pairs = Vec::new();
    if let Some(e) = ev.map(|e| e.text.trim()).filter(|w| !w.is_empty()) {
        let lbl = match state { "Stale" => "Last proof", "Verified" => "Command & result", _ => "Evidence" };
        let chip = copy_chip(k, e.to_owned(), e.to_owned(), k.c.text_base, format!("{}:copy-ev", cfg.prefix), "Copied evidence");
        e_pairs.push(kv_pair(k, key_w, sub_ink, lbl, chip, None));
    }
    if let Some(ev) = ev && (ev.head.is_some() || ev.base_oid.is_some() || ev.patch_id.is_some()) {
        let mut sub = Vec::new();
        if let Some(h) = ev.head.as_deref() { sub.push(format!("HEAD {}", short_sha(h))); }
        if let Some(b) = ev.base_oid.as_deref() { sub.push(format!("base_oid {}", short_sha(b))); }
        if let Some(p) = ev.patch_id.as_deref() { sub.push(format!("patch_id {}", short_sha(p))); }
        let val = match ev.head.as_deref().or(ev.base_oid.as_deref()) {
            Some(sha) => copy_chip(k, short_sha(sha), sha.to_owned(), theme::value_inks(k).path, format!("{}:copy-sha", cfg.prefix), "Copied commit SHA"),
            None => text("No branch head").font(k.ty.text_xsmall).color(k.c.text_muted).nowrap(),
        };
        e_pairs.push(kv_pair(k, key_w, sub_ink, "Branch head", val, Some(sub.join(" · "))));
    }
    if let Some(src) = &t.source { e_pairs.push(kv_text(k, key_w, sub_ink, "Diff comment", src.reference(), Some(format!("comment #{}", src.comment)))); }
    if let Some(w) = t.why.as_deref().map(str::trim).filter(|w| !w.is_empty()) { e_pairs.push(kv_text(k, key_w, sub_ink, "Why it matters", w, None)); }
    (!e_pairs.is_empty()).then(|| kv_group(k, "Evidence & provenance", e_pairs))
}

fn kv_invalidation_group(k: &Kit, ev: Option<&checks::Evidence>, head: Option<&str>, key_w: f32, sub_ink: rune::Color) -> El {
    let head_sub = match (ev.and_then(|e| e.head.as_deref()), head) {
        (Some(o), Some(c)) => Some(format!("HEAD {} → {}", short_sha(o), short_sha(c))),
        (Some(o), None) => Some(format!("verified at HEAD {}", short_sha(o))),
        _ => None,
    };
    let (reason_val, reason_sub) = match ev.and_then(|e| e.stale_why.as_deref()).map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => (w.to_owned(), Some(head_sub.as_deref().map_or_else(|| "stale_why".to_owned(), |h| format!("stale_why · {h}")))),
        None => ("Branch head moved since verification".to_owned(), head_sub.clone()),
    };
    let (carry_val, carry_sub) = match ev.and_then(|e| e.patch_id.as_deref().zip(e.base_oid.as_deref())) {
        Some((p, b)) => ("Not carried forward (diff or base changed)", Some(format!("patch_id {} · base_oid {}", short_sha(p), short_sha(b)))),
        None => {
            let mut missing = Vec::new();
            if ev.and_then(|e| e.patch_id.as_deref()).is_none() { missing.push("patch_id: none"); }
            if ev.and_then(|e| e.base_oid.as_deref()).is_none() { missing.push("base_oid: none"); }
            ("Not eligible (missing patch_id or base_oid)", Some(missing.join(" · ")))
        }
    };
    kv_group(k, "Invalidation", vec![
        kv_text(k, key_w, sub_ink, "Reason", reason_val, reason_sub),
        kv_text(k, key_w, sub_ink, "Carry-forward", carry_val, carry_sub),
    ])
}

fn expanded_kv_body(s: &UiState, k: &Kit, cfg: &RowShell<'_>, state: &str) -> El {
    let (t, key_w, sub_ink) = (cfg.check, cfg.key_w, kv_sub_ink(k, cfg.bg));
    let ev = t.evidence.as_ref();
    let ev_text = ev.map(|e| e.text.trim()).filter(|w| !w.is_empty());
    let mut body = col().key(format!("{}:kv", cfg.prefix)).w_full().pl(KV_RAIL_INDENT).pt(6.0).pb(4.0).gap(10.0);

    if state == "Stale" { body = body.child(kv_invalidation_group(k, ev, cfg.head, key_w, sub_ink)); }
    if let Some(r) = ev_text.and_then(parse_ratchet) {
        let d_ink = match r.delta.cmp(&0) {
            std::cmp::Ordering::Greater => kv_state_ink(k, k.c.danger.icon, cfg.bg),
            std::cmp::Ordering::Less => kv_state_ink(k, k.c.success.icon, cfg.bg),
            std::cmp::Ordering::Equal => k.c.text_muted,
        };
        body = body.child(kv_group(k, "Metric limit comparison", vec![
            kv_text(k, key_w, sub_ink, if r.is_bytes { "Measured size" } else { "Measured value" }, r.human_measured(), Some(r.raw_measured_sub())),
            kv_text(k, key_w, sub_ink, "Baseline limit", r.human_baseline(), Some(r.raw_baseline_sub())),
            kv_pair(k, key_w, sub_ink, "Delta", text(r.expanded_delta()).font(k.ty.text_xsmall_medium).color(d_ink).wrap(), Some(r.raw_delta_sub())),
        ]));
    }
    let (st_h, st_sub) = match state {
        "Verified" => ("Verified at current head", "Status::Verified · settled"),
        "Stale" => ("Stale (re-run required)", "Status::Verified · stale"),
        "Failed" => ("Failed", "Status::Failed · unsettled"),
        "Needs you" => ("Needs your confirmation", "Status::NeedsYou · unsettled"),
        "Confirmed" => ("Confirmed by you", "Status::Confirmed · settled"),
        _ => ("Not verified yet", "Status::Open · unsettled"),
    };
    let mut v_pairs = vec![kv_text(k, key_w, sub_ink, "Status", st_h, Some(st_sub.to_owned()))];
    if let Some(ev) = ev {
        let (sh, ss) = match ev.seen {
            Seen::Ran if ev.turn > 0 => (format!("Ran in turn {}", ev.turn), "Seen::Ran"),
            Seen::Ran => ("Ran this turn".to_owned(), "Seen::Ran"),
            Seen::NotSeen if ev.turn > 0 => (format!("Not seen in turn {}", ev.turn), "Seen::NotSeen"),
            Seen::NotSeen => ("Not seen this turn".to_owned(), "Seen::NotSeen"),
            Seen::NotACommand => ("Not a shell command".to_owned(), "Seen::NotACommand"),
        };
        v_pairs.push(kv_text(k, key_w, sub_ink, "Command check", sh, Some(ss.to_owned())));
    }
    let ts = if t.updated > 0 { t.updated } else { t.created };
    if ts > 0 { v_pairs.push(kv_text(k, key_w, sub_ink, "Checked", human_age(s.now(), ts), Some(loom_core::clock::format_local(ts)))); }
    let (_, orig_h, orig_raw) = origin_info(t.origin);
    v_pairs.push(kv_text(k, key_w, sub_ink, "Origin", orig_h, Some(format!("origin: {orig_raw} · safeguard #{}", t.id))));
    body = body.child(kv_group(k, "Verification", v_pairs));
    if let Some(ev_grp) = kv_evidence_group(k, cfg, state, sub_ink) { body = body.child(ev_grp); }
    body
}

fn row_menu(s: &UiState, k: &Kit, tid: &str, t: &Check, head: Option<&str>, layer: &mut Vec<El>) -> El {
    let id = t.id;
    let menu_key = format!("check-menu:{id}");
    let open = s.open_menu.as_deref() == Some(menu_key.as_str());
    let mk = menu_key.clone();
    let trigger = theme::icon_button(k, &theme::DOTS, format!("Safeguard actions for {}", t.text))
        .row()
        .help("Safeguard actions")
        .expanded(open)
        .on_press(move |s: &mut UiState| {
            s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) };
        })
        .build()
        .key(format!("check:{id}:menu"));
    let (th_c, th_r, th_d) = (tid.to_owned(), tid.to_owned(), tid.to_owned());
    let confirmed = t.status == Status::Confirmed;
    let recheck_msg = ask_recheck_message(t, head);
    let gone = t.clone();
    Menu::new(menu_key)
        .label(format!("Safeguard actions for {}", t.text))
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomEnd)
        .boundary("main-pane")
        .on_close(|s: &mut UiState| s.open_menu = None)
        .item(
            MenuItem::new("Confirm")
                .key(format!("check:{id}:menu-confirm"))
                .disabled(confirmed)
                .description(if confirmed { "Already confirmed by you" } else { "Vouch that this holds. Merge will not wait for it." })
                .on_select(move |s: &mut UiState| { s.open_menu = None; confirm(s, &th_c, id); }),
        )
        .item(
            MenuItem::new("Ask to recheck")
                .key(format!("check:{id}:menu-recheck"))
                .description("Send this safeguard back to the thread to verify again")
                .on_select(move |s: &mut UiState| {
                    s.open_menu = None;
                    if confirmed { super::board::tick(s, &th_r, id, false); }
                    if let Some(slug) = s.current.clone() {
                        s.send(Command::Send { slug, target: Target::Thread(th_r.clone()), text: recheck_msg.clone(), mode: SendMode::Now });
                    }
                    s.screen = Screen::Main;
                    s.open_thread(&th_r);
                }),
        )
        .item(
            MenuItem::new("Remove")
                .key(format!("check:{id}:menu-remove"))
                .description("Remove this safeguard (Undo puts it back)")
                .on_select(move |s: &mut UiState| { s.open_menu = None; remove(s, &th_d, &gone); }),
        )
        .build(k, layer)
}

struct RowShell<'a> {
    tid: &'a str,
    check: &'a Check,
    head: Option<&'a str>,
    prefix: &'a str,
    title_font: rune::TextStyle,
    key_w: f32,
    bg: rune::Color,
    px: f32,
    py: f32,
    role: &'static str,
}

fn disclosure_row(s: &UiState, k: &Kit, cfg: RowShell<'_>, actions: Option<El>) -> El {
    let (t, id, state, settled, expandable) = (cfg.check, cfg.check.id, cfg.check.state(cfg.head), cfg.check.settled(cfg.head), is_expandable(cfg.check));
    let (expanded, sub_ink) = (expandable && s.expanded_checks.contains(&(cfg.tid.to_owned(), id)), kv_sub_ink(k, cfg.bg));
    let title_shown = humanize_collapsed(s, &t.text);
    let title_el = trunc::end(text(title_shown.clone()).key(format!("{}:title", cfg.prefix)).font(cfg.title_font).color(if settled { k.c.text_muted } else { k.c.text_base }), title_shown).grow(1.0).shrink().min_w(0.0);
    let ts = if t.updated > 0 { t.updated } else { t.created };
    let mut chev_slot = row().key(format!("{}:chev", cfg.prefix)).size(14.0, 14.0).center().a11y_hidden();
    if expandable { chev_slot = chev_slot.child(rune::icon(if expanded { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }, 12.0).color(sub_ink).a11y_hidden()); }
    let trail = row().key(format!("{}:trail", cfg.prefix)).w(TRAIL_W).center_y().gap(4.0).child(spacer())
        .child(text(compact_age(s.now(), ts)).key(format!("{}:age", cfg.prefix)).font(theme::mono(k.ty.text_xsmall)).color(sub_ink).nowrap()).child(chev_slot);
    let line1 = row().w_full().min_w(0.0).gap(6.0).center_y().child(title_el).child(trail);

    let (lead_word, lead_ink, lead_med, mid) = collapsed_summary_parts(s, k, t, state, cfg.bg);
    let dot = || text("·").font(k.ty.text_xsmall).color(sub_ink).nowrap();
    let origin_el = match &t.source {
        Some(src) => {
            let said = format!("from the comment on {}", src.reference());
            row().key(format!("{}:origin", cfg.prefix)).shrink().min_w(0.0)
                .child(trunc::end(text(said.clone()).key(format!("{}:ref", cfg.prefix)).font(k.ty.text_xsmall).color(k.c.text_muted), said).shrink().min_w(0.0))
        }
        None => text(origin_info(t.origin).0).key(format!("{}:origin", cfg.prefix)).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap(),
    };
    let mut line2 = row().key(format!("{}:summary", cfg.prefix)).w_full().min_w(0.0).gap(5.0).center_y()
        .child(text(lead_word).font(if lead_med { k.ty.text_xsmall_medium } else { k.ty.text_xsmall }).color(lead_ink).nowrap());
    if let Some(m) = mid { line2 = line2.child(dot()).child(trunc::end(text(m.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), m).shrink().min_w(0.0)); }
    line2 = line2.child(dot()).child(origin_el);

    let mut toggle = row().key(format!("{}:evidence", cfg.prefix)).grow(1.0).shrink().min_w(0.0).gap(8.0).items_start().radius(k.radius.sm)
        .child(status_glyph(k, state, cfg.prefix)).child(col().grow(1.0).shrink().min_w(0.0).pt(1.0).gap(2.0).child(line1).child(line2));
    if expandable {
        let (th, anchor) = (cfg.tid.to_owned(), format!("{}:evidence", cfg.prefix));
        toggle = toggle.hover(k.c.hover).role("button").label(format!("Evidence for {}", t.text)).focusable(true).expanded(expanded)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.keep_on_screen(anchor.clone()); let key = (th.clone(), id); if !s.expanded_checks.remove(&key) { s.expanded_checks.insert(key); } });
    }
    let mut head_row = row().w_full().min_w(0.0).gap(8.0).items_start().child(toggle);
    if let Some(act) = actions { head_row = head_row.child(act); }
    let mut item = col().key(cfg.prefix.to_owned()).w_full().px(cfg.px).py(cfg.py).radius(k.radius.md).role(cfg.role).label(format!("{state} safeguard: {}", t.text)).child(head_row);
    if !expandable { item = item.hover(k.c.hover); }
    if expanded { item = item.child(expanded_kv_body(s, k, &cfg, state)); }
    item
}

fn confirm_btn(k: &Kit, tid: &str, t: &Check, key: String) -> El {
    let (th, id) = (tid.to_owned(), t.id);
    Button::new("Confirm").variant(ButtonVariant::Outline).control_size(ControlSize::Regular)
        .help("Confirm this safeguard holds. Merge will not wait for it.")
        .on_press(move |s: &mut UiState| confirm(s, &th, id)).build(k)
        .press_scale(theme::motion::PRESS_SCALE).label(format!("Confirm {}", t.text)).key(key)
}

fn confirm_btn_in(k: &Kit, slug: &str, tid: &str, t: &Check, key: String) -> El {
    let (sl, th, id) = (slug.to_owned(), tid.to_owned(), t.id);
    Button::new("Confirm").variant(ButtonVariant::Outline).control_size(ControlSize::Regular)
        .help("Confirm this safeguard holds. Merge will not wait for it.")
        .on_press(move |s: &mut UiState| super::board::tick_in(s, &sl, &th, id, true)).build(k)
        .press_scale(theme::motion::PRESS_SCALE).label(format!("Confirm {}", t.text)).key(key)
}

fn dismiss_btn(k: &Kit, tid: &str, t: &Check, key: String) -> El {
    let (th, gone) = (tid.to_owned(), t.clone());
    Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
        .help("Dismiss this Advisor safeguard (Undo puts it back)")
        .on_press(move |s: &mut UiState| remove(s, &th, &gone)).build(k)
        .press_scale(theme::motion::PRESS_SCALE).label(format!("Dismiss {}", t.text)).key(key)
}

fn row_for(s: &UiState, k: &Kit, tid: &str, t: &Check, head: Option<&str>, editable: bool, layer: &mut Vec<El>) -> El {
    let (id, state, prefix) = (t.id, t.state(head), format!("check:{}", t.id));
    let open_advisor = t.origin == Origin::Advisor && !t.settled(head);
    let actions = editable.then(|| {
        let mut act = row().gap(4.0).center_y();
        if open_advisor || matches!(state, "Needs you" | "Failed" | "Stale") { act = act.child(confirm_btn(k, tid, t, format!("check:{id}:confirm"))); }
        if open_advisor { act = act.child(dismiss_btn(k, tid, t, format!("check:{id}:dismiss"))); }
        act.child(row_menu(s, k, tid, t, head, layer))
    });
    disclosure_row(s, k, RowShell { tid, check: t, head, prefix: &prefix, title_font: k.ty.ui, key_w: KV_KEY_WIDE, bg: k.c.layer_01, px: 8.0, py: 5.0, role: "group" }, actions).hover_group()
}

pub(super) fn popover_row(s: &UiState, k: &Kit, tid: &str, t: &Check, head: Option<&str>, editable: bool) -> El {
    let (id, prefix) = (t.id, format!("strip-check:{}", t.id));
    let actions = editable.then(|| {
        let mut act = row().gap(4.0).center_y();
        if !t.settled(head) { act = act.child(confirm_btn(k, tid, t, format!("strip-check:{id}:confirm"))); }
        let (th, gone) = (tid.to_owned(), t.clone());
        act.child(theme::icon_button(k, &theme::TRASH, format!("Remove {}", t.text)).row().help("Remove this safeguard (Undo puts it back)").on_press(move |s: &mut UiState| remove(s, &th, &gone)).build().key(format!("strip-check:{id}:remove")))
    });
    disclosure_row(s, k, RowShell { tid, check: t, head, prefix: &prefix, title_font: k.ty.small, key_w: KV_KEY_COMPACT, bg: k.c.surface_raised, px: 6.0, py: 4.0, role: "listitem" }, actions)
}

pub(super) fn board_row_in(s: &UiState, k: &Kit, slug: &str, tid: &str, t: &Check, head: Option<&str>, selected: bool) -> El {
    let prefix = format!("board-check:{tid}:{}", t.id);
    let actions = (t.state(head) == "Needs you").then(|| confirm_btn_in(k, slug, tid, t, format!("{prefix}:confirm")));
    disclosure_row(s, k, RowShell { tid, check: t, head, prefix: &prefix, title_font: k.ty.small, key_w: KV_KEY_COMPACT, bg: drawer_well_bg(k, selected), px: 0.0, py: 3.0, role: "group" }, actions)
        .key(format!("board-check-row:{tid}:{}", t.id))
}

/// The "Add a safeguard for the agent…" input and Add button, shared by Review and the thread
/// strip popover.
pub(super) fn add_row(s: &UiState, k: &Kit, tid: &str, input_key: &str, add_key: &str) -> El {
    let (ta, tb) = (tid.to_owned(), tid.to_owned());
    let input = TextInput::new(&s.check_edit)
        .label("New safeguard")
        .placeholder("Add a safeguard for the agent\u{2026}")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.check_edit)
        .on_submit(move |s: &mut UiState, _: &mut Tx| add(s, &ta))
        .build(k)
        .grow(1.0)
        .shrink()
        .key(input_key);
    let add_btn = Button::new("Add")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(s.check_edit.text.trim().is_empty())
        .on_press(move |s: &mut UiState| add(s, &tb))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label("Add safeguard")
        .key(add_key);
    row().w_full().gap(8.0).center_y().child(input).child(add_btn)
}

fn receipt_entry(s: &UiState, k: &Kit, tid: &str, item_n: u64, idx: usize, r: &checks::Receipt, editable: bool) -> El {
    use checks::ReceiptKind;
    let mono_sm = theme::mono(k.ty.text_xsmall);
    let (icon, ink, verb) = match r.kind {
        ReceiptKind::Verified => (&theme::STEP_DONE, k.c.success.icon, if r.added { "Added & verified" } else { "Verified" }),
        ReceiptKind::Added => (&theme::PLUS, k.c.text_accent, "Added"),
        ReceiptKind::Failed => (&theme::STEP_FAILED, k.c.danger.icon, if r.added { "Added · failed" } else { "Failed" }),
        ReceiptKind::NeedsYou => (&theme::WARN, k.c.warning.icon, if r.added { "Added · needs you" } else { "Needs you" }),
        ReceiptKind::Removed => (&theme::MINUS, k.c.text_faint, "Removed"),
        ReceiptKind::Open => (&theme::STEP_PENDING, k.c.text_faint, "Open"),
    };
    let mut head = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_start()
        .child(row().size(16.0, k.ty.text_xsmall.line_height).center().a11y_hidden().child(rune::icon(icon, 13.0).color(ink).a11y_hidden()))
        .child(text(verb).font(k.ty.text_xsmall_medium).color(ink).nowrap())
        .child(
            text(r.text.clone())
                .font(k.ty.text_xsmall)
                .color(if r.kind == ReceiptKind::Removed { k.c.text_faint } else { k.c.text_base })
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if r.added && r.kind != ReceiptKind::Removed && editable {
        if let Some(check) = s.checks(tid).iter().find(|c| c.id == r.id).cloned() {
            let th = tid.to_owned();
            head = head.child(
                Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help("Remove this safeguard (Undo puts it back)")
                    .on_press(move |s: &mut UiState| remove(s, &th, &check))
                    .build(k)
                    .press_scale(theme::motion::PRESS_SCALE)
                    .label(format!("Remove safeguard {}", r.text))
                    .key(format!("report:{item_n}:guard:{}:remove", r.id)),
            );
        } else {
            head = head.child(text("Removed").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap().key(format!("report:{item_n}:guard:{}:removed", r.id)));
        }
    }
    let mut entry = col().key(format!("report:{item_n}:guard:{idx}")).w_full().gap(2.0).role("listitem").label(format!("{verb}: {}", r.text)).child(head);
    if let Some(why) = r.why.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        let line = if why.to_ascii_lowercase().starts_with("because ") { why.to_owned() } else { format!("Because {why}") };
        entry = entry.child(row().w_full().pl(22.0).child(text(line).font(k.ty.text_xsmall).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0)));
    }
    if let Some(ev) = r.evidence.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        let mut ev_row = row().w_full().pl(22.0).gap(6.0).center_y().min_w(0.0).child(trunc::end(text(ev.to_owned()).font(mono_sm).color(k.c.text_faint), ev.to_owned()).shrink().min_w(0.0));
        if let Some(tag) = seen_label(k, format!("report:{item_n}:guard:{idx}:seen"), r.seen) {
            ev_row = ev_row.child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()).child(tag);
        }
        entry = entry.child(ev_row);
    }
    entry
}

/// Compact safeguard receipts under a thread report card's summary: shows what this turn added
/// (with `why` and inline Remove + Undo), verified, failed, flagged as Needs you, or removed.
pub fn report_receipts(s: &UiState, k: &Kit, tid: &str, item_n: u64, receipts: &[checks::Receipt], editable: bool) -> El {
    let mut rows = col().w_full().gap(6.0).role("list").label("Safeguard changes");
    for (idx, r) in receipts.iter().enumerate() {
        rows = rows.child(receipt_entry(s, k, tid, item_n, idx, r, editable));
    }
    col()
        .key(format!("report:{item_n}:safeguards"))
        .w_full()
        .px(14.0)
        .pb(10.0)
        .gap(8.0)
        .child(rune::el().w_full().h(1.0).fill(k.c.border_weak).a11y_hidden())
        .child(rows)
}

fn unsettled_chip(k: &Kit, settled: usize, total: usize, list: &[Check], head: Option<&str>) -> El {
    let ink = k.c.warning.icon;
    row()
        .key("review-safeguards")
        .h(24.0)
        .px(7.0)
        .gap(5.0)
        .center_y()
        .radius(k.radius.md)
        .fill(ink.alpha(if k.dark { 0.14 } else { 0.10 }))
        .help(format!("{}: shown below", count_text(list, head)))
        .child(rune::icon(&theme::SHIELD, 13.0).color(ink).a11y_hidden())
        .child(theme::tech(k, format!("{settled}/{total}")).color(ink).key("review-safeguards-count").nowrap())
}

/// Safeguards chip in the 40 pt Review strip (smart-collapse):
/// - When all safeguards are verified or there are none (and the thread is editable): a compact
///   interactive chip (`🛡 4/4 ▾` or `🛡 0 ▾`) that opens a Floating popover to inspect or add.
/// - When any safeguard is unsettled: a compact amber indicator (`🛡 1/4`) while the full v2
///   lifted card auto-expands inline directly below the strip (`review_section`).
/// - When merged with zero safeguards: hidden.
pub fn review_chip(s: &UiState, k: &Kit, tid: &str, editable: bool, layer: &mut Vec<El>) -> Option<El> {
    let shown = super::board::checks_shown(s, tid);
    let list = shown.as_slice();
    if !editable && list.is_empty() {
        return None;
    }
    let head = s.thread(tid).and_then(|t| t.git.head.as_deref());
    let total = list.len();
    let settled = list.iter().filter(|c| c.settled(head)).count();
    if settled < total {
        return Some(unsettled_chip(k, settled, total, list, head));
    }
    let (ink, fill, count, help) = if total == 0 {
        (k.c.text_muted, k.c.hover, "0".to_owned(), "No safeguards yet. Press to add one.")
    } else {
        let ink = k.c.success.icon;
        (ink, ink.alpha(if k.dark { 0.14 } else { 0.10 }), format!("{settled}/{total}"), "All safeguards verified. Press to inspect or add one.")
    };
    let key = format!("review-safeguards:{tid}");
    let open = s.open_menu.as_deref() == Some(key.as_str());
    let spoken = format!("Safeguards, {}", count_text(list, head));
    let button = k
        .interactive(
            row()
                .key("review-safeguards")
                .h(24.0)
                .px(7.0)
                .gap(5.0)
                .center_y()
                .radius(k.radius.md)
                .fill(fill)
                .role("button")
                .label(spoken.clone())
                .has_popup(rune::HasPopup::Dialog)
                .expanded(open)
                .help(if open { "Hide safeguards" } else { help })
                .focusable(true)
                .child(rune::icon(&theme::SHIELD, 13.0).color(ink).a11y_hidden())
                .child(theme::tech(k, count).color(ink).key("review-safeguards-count").nowrap())
                .child(rune::icon(&theme::CHEVRON_DOWN, 11.0).color(ink.alpha(0.75)).a11y_hidden()),
        )
        .on_press(move |s: &mut UiState| {
            s.open_menu = if s.open_menu.as_deref() == Some(key.as_str()) { None } else { Some(key.clone()) };
        });
    if open {
        layer.push(review_popover(s, k, tid, list, head, editable, &spoken));
    }
    Some(button)
}

fn review_popover(s: &UiState, k: &Kit, tid: &str, list: &[Check], head: Option<&str>, editable: bool, spoken: &str) -> El {
    let tile = super::review::all_safeguards_verified(list, head).then(|| theme::woven_mail_tile(k, &theme::SHIELD, k.c.success.icon).key("review-checks-woven-tile"));
    let header = row().w_full().gap(10.0).center_y().children(tile)
        .child(text("Safeguards").font(k.ty.ui_medium).color(k.c.text_base))
        .child(theme::faint(k, count_text(list, head)).nowrap().key("review-checks-count")).child(spacer());
    let body = if list.is_empty() {
        theme::faint(k, EMPTY_HINT).wrap().key("review-checks-empty")
    } else {
        let mut items = col().key("review-check-list").w_full().gap(2.0).role("list").label("Safeguards");
        for c in list {
            items = items.child(popover_row(s, k, tid, c, head, editable));
            if let Some(why) = s.writes.error(&loom_core::hub::check_write_key(tid, c.id)) {
                items = items.child(row().w_full().pl(38.0).child(text(format!("Not saved: {why}")).key(format!("strip-check:{}:error", c.id)).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap()));
            }
        }
        if list.len() > 4 || list.iter().any(|c| s.expanded_checks.contains(&(tid.to_owned(), c.id))) {
            k.scroll_bar(col().w_full().max_h(340.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(items.pb(4.0)))
        } else { items }
    };
    let mut panel = col().key("review-safeguards-popover").w(500.0).padding(12.0).gap(8.0).radius(k.radius.lg).fill(k.c.surface_raised).clip_rounded(k.radius.lg)
        .role("dialog").label(spoken.to_owned()).modal(true, |s: &mut UiState| s.open_menu = None).focus_return("review-safeguards")
        .anchored_fit("review-safeguards", Side::Bottom, Align::Start, 6.0).anchored_in("main-pane").origin(0.0, 0.0).child(header).child(body);
    if editable { panel = panel.child(add_row(s, k, tid, "review-check-input", "review-check-add")); }
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

fn review_section_header(k: &Kit, tid: &str, list: &[Check], head: Option<&str>, unsettled_count: usize, editable: bool, open_advisor: &[Check]) -> El {
    let mut title_row = row().w_full().gap(8.0).center_y()
        .child(text("Safeguards").font(k.ty.ui_medium).color(k.c.text_base))
        .child(text(count_text(list, head)).font(k.ty.text_xsmall).color(k.c.warning.icon).nowrap().key("review-checks-count"))
        .child(spacer());
    if editable && open_advisor.len() >= 2 {
        let (th, batch) = (tid.to_owned(), open_advisor.to_vec());
        title_row = title_row.child(
            Button::new(format!("Dismiss {} Advisor checks", batch.len()))
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .help("Dismiss all open Advisor safeguards so Merge does not wait for them (Undo puts them back)")
                .on_press(move |s: &mut UiState| dismiss_advisor_batch(s, &th, &batch))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-dismiss-advisor-checks"),
        );
    }
    row().w_full().gap(10.0).center_y()
        .child(theme::state_tile(k, &theme::WARN, k.c.warning.icon).key("review-checks-tile"))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0)
            .child(title_row)
            .child(text(format!("{} must be verified or confirmed before merge.", loom_core::words::plural(unsettled_count, "unsettled safeguard"))).font(k.ty.caption()).color(k.c.text_muted).wrap()))
}

pub fn review_section(s: &UiState, k: &Kit, tid: &str, editable: bool, layer: &mut Vec<El>) -> Option<El> {
    let shown = super::board::checks_shown(s, tid);
    let list = shown.as_slice();
    let head = s.thread(tid).and_then(|t| t.git.head.as_deref());
    let unsettled_count = checks::unsettled(list, head).len();
    if unsettled_count == 0 { return None; }
    let open_advisor: Vec<Check> = list.iter().filter(|c| c.origin == Origin::Advisor && !c.settled(head)).cloned().collect();
    let mut rows = col().key("review-check-list").w_full().gap(2.0);
    for t in list {
        rows = rows.child(row_for(s, k, tid, t, head, editable, layer));
        if let Some(why) = s.writes.error(&loom_core::hub::check_write_key(tid, t.id)) {
            rows = rows.child(row().w_full().pl(40.0).child(text(format!("Not saved: {why}")).key(format!("check:{}:error", t.id)).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap()));
        }
    }
    let mut c = theme::lifted_card(k).key("review-checks").w_full().max_w(theme::WIDE).px(14.0).py(12.0).gap(8.0)
        .role("group").label("Safeguards").child(review_section_header(k, tid, list, head, unsettled_count, editable, &open_advisor)).child(rows);
    if editable {
        c = c.child(add_row(s, k, tid, "review-check-input", "review-check-add"));
    }
    Some(col().key("review-checks-wrap").w_full().px(16.0).pb(10.0).child(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::checks::{Check, CheckSource, Evidence, Origin, Seen, Status};

    #[test]
    fn kv_contrast_meets_aa_in_dark_and_light_themes() {
        for dark in [true, false] {
            let k = theme::kit(dark);
            let sel_l01 = k.c.layer_01.mix(k.c.text_accent, theme::selected_fill(&k).a).mix(k.c.layer_02, 0.55);
            for (surf, bg) in [
                ("layer_01", k.c.layer_01),
                ("surface_raised", k.c.surface_raised),
                ("drawer_well", drawer_well_bg(&k, false)),
                ("drawer_well_selected", drawer_well_bg(&k, true)),
                ("drawer_well_selected_on_l01", sel_l01),
            ] {
                for (name, fg) in [
                    ("base", k.c.text_base),
                    ("muted", k.c.text_muted),
                    ("sub", kv_sub_ink(&k, bg)),
                    ("success", kv_state_ink(&k, k.c.success.icon, bg)),
                    ("warning", kv_state_ink(&k, k.c.warning.icon, bg)),
                    ("danger", kv_state_ink(&k, k.c.danger.icon, bg)),
                ] {
                    let r = theme::contrast(fg, bg);
                    assert!(r >= 4.5, "dark={dark} surf={surf}: {name} {r:.2}:1");
                }
            }
            let well = theme::log_well(&k);
            for (name, fg) in [("chip-base", k.c.text_base), ("chip-path", theme::value_inks(&k).path)] {
                let r = theme::contrast(fg, well);
                assert!(r >= 4.5, "dark={dark}: {name} on log_well {r:.2}:1");
            }
        }
    }

    #[test]
    fn ratchet_parser_and_collapsed_humanizer_strip_raw_units_and_thread_ids() {
        let raw = "metric=44236800 exceeded baseline=41943040 (+2293760 bytes)";
        let r = parse_ratchet(raw).expect("ratchet reading");
        assert_eq!(r.human_measured(), "44.2 MB");
        assert_eq!(r.human_baseline(), "41.9 MB");
        assert!(r.collapsed_summary().contains("44.2 MB") && r.collapsed_summary().contains("over baseline"), "{}", r.collapsed_summary());
        assert_eq!(r.raw_measured_sub(), "44,236,800 bytes (metric=44236800)");
        assert_eq!(r.raw_baseline_sub(), "41,943,040 bytes · ratchet_baselines.json");
        assert_eq!(r.raw_delta_sub(), "+2,293,760 bytes");

        let zero = parse_ratchet("metric=41943040 baseline=41943040 bytes").expect("zero delta ratchet");
        assert_eq!(zero.collapsed_summary(), "41.9 MB (at baseline)");
        assert_eq!(zero.expanded_delta(), "At baseline (0.0%)");
        assert_eq!(zero.raw_delta_sub(), "0 bytes");

        // Plain count ratchets (even with "number"/"embed" or >= 1,000,000) must not be mislabeled as bytes.
        let count = parse_ratchet("metric=44662 baseline=44700 lines, number of items").expect("count ratchet");
        assert!(!count.is_bytes && count.collapsed_summary() == "44,662 (-38 under baseline)", "{}", count.collapsed_summary());
        let big = parse_ratchet("metric=1500000 baseline=1200000 embedded items").expect("large count ratchet");
        assert!(!big.is_bytes && big.human_measured() == "1,500,000", "{}", big.human_measured());
        assert_eq!(humanize_collapsed_with("metric=1500000 embedded items", |_| None), "1,500,000 embedded items");

        let clean = humanize_collapsed_with("Waited 28800s for t-0327 (+2293760 bytes)", |id| {
            (id == "t-0327").then(|| "Progressive KV disclosure".to_owned())
        });
        assert_eq!(clean, "Waited 8h for Progressive KV disclosure (+2.3 MB)");
        assert!(!clean.contains("28800s") && !clean.contains("t-0327") && !clean.contains("2293760"));

        let edge = humanize_collapsed_with("metric=44236800 exceeded 44236800B and 44236800 B after 120.5s", |_| None);
        assert_eq!(edge, "44.2 MB exceeded 44.2 MB and 44.2 MB after 2m 1s");

        assert_eq!(compact_age(1_000, 960), "now");
        assert_eq!(compact_age(1_000, 760), "4m");
        assert_eq!(compact_age(10_000, 2_800), "2h");
        assert_eq!(compact_age(300_000, 100_000), "2d");
        assert_eq!(compact_age(1_000, 0), "");
    }

    #[test]
    fn non_expandable_when_no_evidence_why_or_source() {
        let bare = Check { id: 1, text: "Verified on external display".into(), status: Status::Confirmed, origin: Origin::User, ..Check::default() };
        assert!(!is_expandable(&bare));

        let with_ev = Check { evidence: Some(Evidence { text: "cargo test: 1 passed".into(), seen: Seen::Ran, ..Evidence::default() }), ..bare.clone() };
        assert!(is_expandable(&with_ev));

        let with_why = Check { why: Some("Guard contrast".into()), ..bare.clone() };
        assert!(is_expandable(&with_why));

        let with_src = Check {
            source: Some(CheckSource { thread: "t-0001".into(), path: "src/a.rs".into(), side: loom_core::comments::Side::New, line: 10, end_line: 10, line_text: String::new(), comment: 1 }),
            ..bare
        };
        assert!(is_expandable(&with_src));
    }
}
