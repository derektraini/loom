//! break-ui audit: the worst realistic data in the queue rail, the thread centre and the Overview
//! sheet, held to DESIGN.md's layout rules. The Truthful Cut Rule: text that does not fit is cut
//! by `trunc.rs` (middle, end with the full text on hover, or wrap to two lines), and nothing
//! overflows its card. Hit areas: the conversation, the queue and the Overview sheet use Regular
//! (24 pt) controls. Each state starts from a scene and is pushed harder here, at the data.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use rune::{App, ElementInfo, Env, Runtime};

/// A real MCP tool name: `mcp__<server>__<tool>`, no spaces to break at.
const MCP_TOOL: &str = "mcp__github_enterprise__create_pull_request_review_comment";
/// A 38-character answer label (under the 40-character limit), in Chinese: twice as wide as Latin.
const CJK_LABEL: &str = "使用网页版文案并更新所有九个语言的iOS字符串文件然后提交合并请求等待审核通过";

#[cfg(test)]
fn scene(name: &str, s: &mut UiState) {
    (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1)(s);
}

fn render(size: (f32, f32), dark: bool, build: impl FnOnce(&mut UiState) + 'static) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            build(&mut s);
            s
        })
        .headless_runtime(size, Env::new(dark, 2.0));
    rt.frame(0.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

fn live(rt: &Runtime<UiState>) -> Vec<ElementInfo> {
    rt.elements().into_iter().filter(|e| !e.exiting && e.opacity > 0.01).collect()
}

#[cfg(test)]
fn keyed(all: &[ElementInfo], key: &str) -> ElementInfo {
    all.iter().find(|e| e.key.as_deref() == Some(key)).cloned().unwrap_or_else(|| panic!("no element keyed {key}"))
}

/// The elements inside `root` (by tree path).
fn under(all: &[ElementInfo], root: &ElementInfo) -> Vec<ElementInfo> {
    let prefix = format!("{}/", root.path);
    all.iter().filter(|e| e.path.starts_with(&prefix)).cloned().collect()
}

#[cfg(test)]
/// The text inside `root` that contains `needle`.
fn text_in(all: &[ElementInfo], root: &ElementInfo, needle: &str) -> ElementInfo {
    under(all, root).into_iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains(needle))).unwrap_or_else(|| panic!("no text with {needle:?} under {:?}", root.key))
}

/// The width a text element draws its glyphs in, and the room its box leaves for them.
fn ink_and_room(e: &ElementInfo) -> (f32, f32) {
    (e.text_size.map_or(0.0, |s| s[0]), e.rect[2] - e.inset[0] - e.inset[2])
}

fn right(r: [f32; 4]) -> f32 {
    r[0] + r[2]
}

#[cfg(test)]
fn queue_worst_with_tool(tool: &'static str) -> impl FnOnce(&mut UiState) {
    move |s: &mut UiState| {
        scene("queue-worst", s);
        let v = s.view_mut().expect("current project view");
        if let Some(loom_core::model::Item::Permission(it)) = v.transcripts.get_mut("t-0009").expect("t-0009 transcript").iter_mut().map(|i| &mut i.body).find(|b| matches!(b, loom_core::model::Item::Permission(_))) {
            it.tool = tool.into();
        }
    }
}

/// DESIGN.md, The queue: a tool request shows a verb-specific heading (or "Allow <tool>?" for
/// MCP tools). The Truthful Cut Rule: nothing overflows its card; text that does not fit is cut,
/// with the full text on hover.
#[test]
fn a_long_mcp_tool_name_stays_inside_its_queue_card() {
    let rt = render((1280.0, 690.0), true, queue_worst_with_tool(MCP_TOOL));
    let all = live(&rt);
    let card = keyed(&all, "needs-ask:t-0009");
    let heading = text_in(&all, &card, "Allow ");
    let (ink, room) = ink_and_room(&heading);
    let fits = ink <= room + 1.0 && right(heading.rect) <= right(card.rect) + 0.5;
    let cut_truthfully = heading.text_cut && heading.help.as_deref().is_some_and(|h| h.contains(MCP_TOOL));
    assert!(
        fits || cut_truthfully,
        "the permission heading draws {ink:.0} pt of text in {room:.0} pt of room (card right edge {:.0}, text runs to {:.0}); it is neither wrapped nor cut (truncate={}, wrap={}, text_cut={}, help={:?})",
        right(card.rect),
        heading.rect[0] + heading.inset[0] + ink,
        heading.truncate,
        heading.wrap,
        heading.text_cut,
        heading.help
    );
}

/// DESIGN.md, Thread: the permission card in the thread names the tool. The Truthful Cut Rule:
/// a card never clips text silently; what does not fit wraps or is cut with the full text on hover.
/// The queue at its 720 pt maximum in a 1440 pt window leaves the centre about 470 pt.
#[test]
fn a_long_mcp_tool_name_is_not_silently_clipped_on_the_thread_permission_card() {
    let rt = render((1440.0, 800.0), true, |s| {
        queue_worst_with_tool(MCP_TOOL)(s);
        s.inspector.set_width(720.0);
        s.open_thread("t-0009");
    });
    let all = live(&rt);
    let card = keyed(&all, "item:1");
    let heading = text_in(&all, &card, "Allow ");
    let (ink, room) = ink_and_room(&heading);
    let fits = ink <= room + 1.0;
    let cut_truthfully = heading.text_cut && heading.help.as_deref().is_some_and(|h| h.contains(MCP_TOOL));
    assert!(
        fits || cut_truthfully,
        "the thread's permission heading draws {ink:.0} pt of text in {room:.0} pt and the card clips the rest (visible to x={:.0} of {:.0}); not wrapped, not cut, no tooltip (truncate={}, wrap={}, text_cut={}, help={:?})",
        right(heading.visible),
        heading.rect[0] + heading.inset[0] + ink,
        heading.truncate,
        heading.wrap,
        heading.text_cut,
        heading.help
    );
}

/// DESIGN.md, The queue: a decision shows one Regular button per answer (labels up to 40
/// characters). Nothing overflows its card; a label that does not fit is cut with its full text
/// on hover. In the 384 pt floating panel of a 900 x 560 window, light theme.
#[test]
fn a_wide_answer_label_stays_inside_its_button_and_card_in_the_floating_queue() {
    let rt = render((900.0, 560.0), false, |s| {
        scene("queue-float", s);
        let v = s.view_mut().unwrap();
        if let Some(loom_core::model::Item::Report(card)) = v.transcripts.get_mut("t-0003").unwrap().iter_mut().map(|i| &mut i.body).find(|b| matches!(b, loom_core::model::Item::Report(_))) {
            card.options[0].label = CJK_LABEL.into();
        }
    });
    let all = live(&rt);
    let card = keyed(&all, "needs-ask:t-0003");
    let button = keyed(&all, "needs-answer:t-0003:0");
    let label = text_in(&all, &button, "使用网页版文案");
    let inside = label.rect[0] >= button.rect[0] - 0.5 && right(label.rect) <= right(button.rect) + 0.5 && label.rect[0] >= card.rect[0] - 0.5 && right(label.rect) <= right(card.rect) + 0.5;
    assert!(
        inside,
        "the answer label spans x {:.0}..{:.0}; its button is {:.0}..{:.0} and its card {:.0}..{:.0} (text_cut={}, help={:?})",
        label.rect[0],
        right(label.rect),
        button.rect[0],
        right(button.rect),
        card.rect[0],
        right(card.rect),
        label.text_cut,
        label.help.as_ref().or(button.help.as_ref())
    );
    if label.text_cut {
        let help = label.help.as_ref().or(button.help.as_ref());
        assert!(help.is_some_and(|h| h.contains(CJK_LABEL)), "the label is cut but its tooltip does not carry it: {help:?}");
    }
}

/// DESIGN.md, Soft and tactile: "every button in ... the Overview sheet ... is Regular (24 pt)".
#[test]
fn the_overview_sheet_close_button_is_regular() {
    let rt = render((1280.0, 690.0), true, |s| {
        scene("queue-worst", s);
        s.open_overview(loom_app::state::OverviewTab::Plan);
    });
    let all = live(&rt);
    let dialog = keyed(&all, "overview-dialog");
    let small: Vec<String> = under(&all, &dialog)
        .into_iter()
        .filter(|e| e.role == "button" && e.visible[2] > 0.0 && e.visible[3] > 0.0 && (e.rect[3] < 23.5 || e.rect[2] < 23.5))
        .map(|e| format!("{} ({:?}) {:.0}x{:.0}", e.key.unwrap_or_default(), e.label.unwrap_or_default(), e.rect[2], e.rect[3]))
        .collect();
    assert!(small.is_empty(), "buttons in the Overview sheet under the 24 pt Regular hit area: {small:?}");
}

/// DESIGN.md, The Truthful Cut Rule: when a queue decision answer is cut at the end, hovering it
/// still shows both the full label and its consequence tooltip.
#[test]
fn a_truncated_queue_answer_keeps_its_consequence_in_its_tooltip() {
    let mut rt = render((1280.0, 900.0), false, |s| scene("queue-worst", s));
    let (x, y) = rt.find("needs-answer:t-0003:3").expect("recommended answer button");
    rt.pointer_move(x, y);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let tip = rt.help_tooltip().map(|(t, _)| t.to_owned());
    assert!(
        tip.as_deref().is_some_and(|t| t.contains("Ask the localisation team which locale list is right before I go on") && t.contains("Recommended.")),
        "hovering needs-answer:t-0003:3 showed {tip:?}; expected full label and consequence"
    );
}

/// DESIGN.md, Toasts: a toast's text stays inside its card. A path has no spaces to break at, so
/// it breaks inside itself; the close button keeps its place beside the text.
#[test]
fn a_long_path_in_a_toast_stays_inside_the_toast() {
    const MSG: &str = "Schedules now run while Loom is closed. Agent: ~/Library/LaunchAgents/dev.loom.scheduler.0123abcd.plist";
    let rt = render((1280.0, 690.0), false, |s| {
        scene("toast", s);
        s.toasts.clear();
        s.toast(MSG);
    });
    let all = live(&rt);
    let card = all.iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("toast:"))).cloned().expect("the toast");
    let title = text_in(&all, &card, "Schedules now run");
    let close = under(&all, &card).into_iter().find(|e| e.key.as_deref() == Some("close")).expect("the close button");
    let (ink, room) = ink_and_room(&title);
    assert!(ink <= room + 1.0, "the toast draws {ink:.0} pt of text in {room:.0} pt (wrap={}, text_cut={})", title.wrap, title.text_cut);
    assert!(right(title.rect) <= close.rect[0] + 0.5, "the text runs to {:.0}, under the close button at {:.0}", right(title.rect), close.rect[0]);
    assert!(right(close.rect) <= right(card.rect) + 0.5, "the close button runs past the card: {:.0} > {:.0}", right(close.rect), right(card.rect));
    assert!(title.rect[3] > 30.0, "the path wraps onto more lines: {:?}", title.rect);
}

#[cfg(test)]
/// The Cite chip and the line of the selection it sits on: the chip, the anchor it is placed
/// from (the selection's own line box), and the drawn text that holds the selected words.
fn cite_parts(all: &[ElementInfo], words: &str) -> (ElementInfo, ElementInfo, ElementInfo) {
    let text = all.iter().find(|e| !e.path.contains("#mark") && e.text.as_deref().is_some_and(|t| t.contains(words))).cloned().unwrap_or_else(|| panic!("no text with {words:?}"));
    (keyed(all, "cite-chip"), keyed(all, "cite-anchor"), text)
}

/// T2.3: the Cite chip over a selection sits just above its first line, centred on it, in a
/// reply under six turns (each draws a hairline above its message) and in a thread reply. It is
/// a Regular (24 pt) button that stands apart from the page in both themes (WCAG 1.4.11: 3:1
/// for a control, 4.5:1 for its label), and the conversation, followed to its end, ends at the
/// bottom of its viewport.
#[test]
fn the_cite_chip_sits_just_above_the_selection_and_stands_out_in_both_themes() {
    for dark in [true, false] {
        let page = loom_app::theme::kit(dark).c.bg_base;
        for (name, words) in [("prose-cite-chip-coordinator", "has no header inside the centre pane"), ("prose-cite-chip", "The failure only happens")] {
            let rt = render((1280.0, 800.0), dark, move |s| scene(name, s));
            let all = live(&rt);
            let (chip, anchor, text) = cite_parts(&all, words);
            let at = format!("{name} (dark={dark})");
            assert!((anchor.rect[1] - text.rect[1]).abs() < 0.5, "{at}: the selection's first line box is at y {:.1}, but its text is drawn at y {:.1}", anchor.rect[1], text.rect[1]);
            let gap = text.rect[1] - (chip.rect[1] + chip.rect[3]);
            assert!((6.0..=10.0).contains(&gap), "{at}: the chip's bottom is {gap:.1} pt above the selected line (chip {:?}, line {:?})", chip.rect, text.rect);
            let (mid, line_mid) = (chip.rect[0] + chip.rect[2] / 2.0, anchor.rect[0] + anchor.rect[2] / 2.0);
            assert!((mid - line_mid).abs() < 1.0, "{at}: the chip is centred at x {mid:.1}, the selected line at x {line_mid:.1}");
            assert!(chip.rect[3] >= 23.5, "{at}: the chip is {:.0} pt tall, under the 24 pt Regular hit area", chip.rect[3]);
            let label = under(&all, &chip).into_iter().find(|e| e.text.as_deref() == Some("Cite")).expect("the chip's label");
            let (fill, ink) = (chip.fill, label.text_color.expect("the label's ink"));
            assert!(loom_app::theme::contrast(fill, page) >= 3.0, "{at}: the chip's fill {fill:?} is {:.2}:1 on the page", loom_app::theme::contrast(fill, page));
            assert!(loom_app::theme::contrast(ink, fill) >= 4.5, "{at}: the chip's label is {:.2}:1 on its fill", loom_app::theme::contrast(ink, fill));
            if name == "prose-cite-chip-coordinator" {
                let (list, viewport) = (keyed(&all, "conv-list"), keyed(&all, "conv"));
                let (end, bottom) = (list.rect[1] + list.rect[3], viewport.rect[1] + viewport.rect[3]);
                assert!((end - bottom).abs() < 0.5, "{at}: the conversation ends at y {end:.1}, its viewport at y {bottom:.1}");
            }
        }
    }
}

/// T2.3: the Cite chip follows its selection when the conversation scrolls, goes while the
/// selection is out of sight, so it never floats over the composer or the toolbar, and comes
/// back with it.
#[test]
fn the_cite_chip_follows_a_scroll_and_hides_when_the_selection_leaves_the_viewport() {
    let words = "has no header inside the centre pane";
    let mut rt = render((1280.0, 800.0), true, |s| scene("prose-cite-chip-coordinator", s));
    let conv = keyed(&live(&rt), "conv");
    let (x, y) = (conv.rect[0] + 200.0, conv.rect[1] + 200.0);
    let scroll = |rt: &mut Runtime<UiState>, dy: f32| {
        rt.pointer_move(x, y);
        rt.wheel(x, y, dy);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    };
    scroll(&mut rt, 60.0);
    let all = live(&rt);
    let (chip, _, text) = cite_parts(&all, words);
    let gap = text.rect[1] - (chip.rect[1] + chip.rect[3]);
    assert!(text.rect[1] > conv.rect[1] + 30.0 && (6.0..=10.0).contains(&gap), "after a scroll the chip's bottom is {gap:.1} pt above the selected line (chip {:?}, line {:?})", chip.rect, text.rect);
    scroll(&mut rt, 800.0);
    let all = live(&rt);
    let text = all.iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains(words)));
    assert!(text.is_none_or(|t| t.rect[1] > conv.rect[1] + conv.rect[3]), "the selection is still in sight: {:?}", text.map(|t| t.rect));
    assert!(!all.iter().any(|e| e.key.as_deref() == Some("cite-chip")), "the chip floats on with its selection out of sight");
    assert!(rt.state.cite_chip.is_some(), "scrolling away only hides the chip; the selection still stands");
    scroll(&mut rt, -800.0);
    let (chip, _, text) = cite_parts(&live(&rt), words);
    let gap = text.rect[1] - (chip.rect[1] + chip.rect[3]);
    assert!((6.0..=10.0).contains(&gap), "back in sight, the chip's bottom is {gap:.1} pt above the selected line");
}

/// Long unbroken paths and URLs in user message bubbles (both Coordinator and Thread views) wrap
/// inside the bubble with zero horizontal overflow past the bubble border, while short messages
/// still shrink-wrap and normal prose wraps at word boundaries.
fn assert_bubble_contained(rt: &Runtime<UiState>, label: &str, bubble_key: &str, needle: &str) {
    let all = live(rt);
    let bubble = keyed(&all, bubble_key);
    let body = text_in(&all, &bubble, needle);
    let (ink, room) = ink_and_room(&body);
    let ink_right = body.rect[0] + body.inset[0] + ink;
    let bubble_inner_right = right(bubble.rect) - bubble.inset[2];
    assert!(
        ink <= room + 1.0 && right(body.rect) <= right(bubble.rect) + 0.5 && ink_right <= bubble_inner_right + 1.0,
        "{label}: text draws {ink:.1} pt in {room:.1} pt room (ink_right={ink_right:.1} > bubble_inner_right={bubble_inner_right:.1}, bubble={:?}, body={:?})",
        bubble.rect,
        body.rect,
    );
    assert!(body.rect[3] > 30.0, "{label}: unbroken token should wrap onto multiple lines (body={:?})", body.rect);
}

#[cfg(test)]
fn assert_prose_bubble_matches_word_wrap(rt: &Runtime<UiState>, size: (f32, f32), tag: &str, prose_n: u64, normal_prose: &'static str) {
    let all = live(rt);
    let prose_bubble = keyed(&all, &format!("entry:{prose_n}:bubble"));
    let prose_text = text_in(&all, &prose_bubble, "The coordinator locks");
    let (ink, room) = ink_and_room(&prose_text);
    assert!(ink <= room + 1.0, "{tag}/prose: ink {ink:.1} > room {room:.1}");
    let bubble_w = prose_bubble.rect[2];
    let spec = rune::AppSpec {
        fonts: loom_app::theme::FONTS,
        families: loom_app::theme::FAMILIES,
        ..rune::AppSpec::new("ref", size, || (0.0f32, ""), |(w, prose): &(f32, &'static str), cx: &mut rune::Cx<(f32, &'static str)>| {
            let k = loom_app::theme::kit(cx.system_dark());
            rune::col().w_full().child(rune::col().w(*w).px(14.0).py(9.0).child(rune::text(*prose).key("ref-prose").font(k.ty.body).color(k.c.text_base).wrap()))
        })
    };
    let mut ref_rt = App::new(spec).init(move || (bubble_w, normal_prose)).headless_runtime(size, Env::new(true, 2.0));
    ref_rt.frame(0.0);
    let ref_all = ref_rt.elements();
    let ref_text = keyed(&ref_all, "ref-prose");
    let (got_sz, ref_sz) = (prose_text.text_size.expect("prose text_size"), ref_text.text_size.expect("ref text_size"));
    assert!((got_sz[0] - ref_sz[0]).abs() < 0.5 && (got_sz[1] - ref_sz[1]).abs() < 0.5, "{tag}/prose: wrap_anywhere diverged from word-boundary wrap ({got_sz:?} vs {ref_sz:?})");
}

#[test]
fn unbroken_paths_and_urls_stay_inside_user_message_bubbles() {
    const REPORTED_PATH: &str = "/opt/homebrew/Cellar/python@3.15/3.15.3/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python:";
    const LONG_URL: &str = "https://github.com/derektraini/loom/blob/main/crates/loom-app/src/view/conversation.rs#L1171-L1190";
    const NORMAL_PROSE: &str = "The coordinator locks messages and the composer into a centred column so normal prose wraps cleanly at word boundaries.";
    const SHORT_MSG: &str = "Sounds good.";

    for (size, tag) in [((1280.0, 800.0), "coord-1280"), ((900.0, 560.0), "coord-900")] {
        let rt = render(size, true, move |s| {
            scene("conversation", s);
            let v = s.view_mut().unwrap();
            let next = v.conv.last().map_or(1, |e| e.n + 1);
            v.conv.push(loom_core::model::ConvEntry { n: next, ts: 1000, body: loom_core::model::ConvBody::User { text: format!("can't run:\n{REPORTED_PATH}\n{LONG_URL}"), attachments: Vec::new() } });
            v.conv.push(loom_core::model::ConvEntry { n: next + 1, ts: 1001, body: loom_core::model::ConvBody::User { text: NORMAL_PROSE.into(), attachments: Vec::new() } });
            v.conv.push(loom_core::model::ConvEntry { n: next + 2, ts: 1002, body: loom_core::model::ConvBody::User { text: SHORT_MSG.into(), attachments: Vec::new() } });
        });
        let next = rt.state.view().unwrap().conv.len();
        let (path_n, prose_n, short_n) = (rt.state.view().unwrap().conv[next - 3].n, rt.state.view().unwrap().conv[next - 2].n, rt.state.view().unwrap().conv[next - 1].n);
        assert_bubble_contained(&rt, &format!("{tag}/path"), &format!("entry:{path_n}:bubble"), REPORTED_PATH);
        assert_prose_bubble_matches_word_wrap(&rt, size, tag, prose_n, NORMAL_PROSE);
        let all = live(&rt);
        let short_bubble = keyed(&all, &format!("entry:{short_n}:bubble"));
        assert!(short_bubble.rect[2] < 200.0, "{tag}/short: short bubble should shrink-wrap, got width {:.1}", short_bubble.rect[2]);
    }
    for (size, tag) in [((1280.0, 800.0), "thread-1280"), ((900.0, 560.0), "thread-900")] {
        let rt = render(size, true, move |s| {
            scene("thread-open", s);
            let tid = s.open_thread.clone().expect("open thread");
            let items = s.view_mut().unwrap().transcripts.get_mut(&tid).expect("thread transcript");
            let next = items.last().map_or(1, |i| i.n + 1);
            items.push(loom_core::model::TranscriptItem { n: next, ts: 1000, body: loom_core::model::Item::User { text: format!("output:\n{REPORTED_PATH}\n{LONG_URL}"), status: loom_core::model::Delivery::Sent, steer: None } });
            items.push(loom_core::model::TranscriptItem { n: next + 1, ts: 1001, body: loom_core::model::Item::User { text: SHORT_MSG.into(), status: loom_core::model::Delivery::Sent, steer: None } });
        });
        let tid = rt.state.open_thread.clone().expect("open thread");
        let items = &rt.state.view().unwrap().transcripts[&tid];
        let (path_n, short_n) = (items[items.len() - 2].n, items[items.len() - 1].n);
        assert_bubble_contained(&rt, &format!("{tag}/path"), &format!("item:{path_n}:bubble"), REPORTED_PATH);
        let all = live(&rt);
        let short_bubble = keyed(&all, &format!("item:{short_n}:bubble"));
        assert!(short_bubble.rect[2] < 200.0, "{tag}/short: short bubble should shrink-wrap, got width {:.1}", short_bubble.rect[2]);
    }
}

fn assert_prose_contained(rt: &Runtime<UiState>, label: &str, entry_key: &str, viewport_key: &str) {
    let all = live(rt);
    let entry = keyed(&all, entry_key);
    let viewport = keyed(&all, viewport_key);
    assert!(entry.rect[2] <= loom_app::theme::COLUMN + 0.5, "{label}: entry width {:.1} exceeds COLUMN ({:.1})", entry.rect[2], loom_app::theme::COLUMN);
    let prefix = format!("{}/", entry.path);
    let texts: Vec<_> = all.iter().filter(|e| e.path.starts_with(&prefix) && e.text.is_some() && e.text_size.is_some()).collect();
    assert!(!texts.is_empty(), "{label}: expected rendered text elements under {entry_key}");
    let mut wrapped_any = false;
    for t in texts {
        let (ink, room) = ink_and_room(t);
        let (ink_right, entry_right, vp_right) = (t.rect[0] + t.inset[0] + ink, right(entry.rect), right(viewport.rect));
        assert!(
            ink <= room + 1.5 && right(t.rect) <= entry_right + 1.0 && ink_right <= entry_right + 1.5 && ink_right <= vp_right + 1.0,
            "{label}: text {:?} overflows (ink={ink:.1}, room={room:.1}, ink_right={ink_right:.1}, entry_right={entry_right:.1}, vp_right={vp_right:.1}, rect={:?})",
            t.text.as_deref().unwrap_or("").chars().take(60).collect::<String>(),
            t.rect,
        );
        if t.text.as_deref().is_some_and(|s| { let clean = loom_app::prose::copied(s); clean.contains("parser-config-dynamic-discovery") || clean.contains("conversation.rs#L1234567890") }) {
            assert!(t.rect[3] > 30.0, "{label}: long path/URL should wrap onto multiple lines: rect={:?} text={:?}", t.rect, t.text);
            wrapped_any = true;
        }
    }
    assert!(wrapped_any, "{label}: did not find any wrapped long path/URL text nodes under {entry_key}");
}

#[cfg(test)]
fn assert_normal_md_matches_words(rt: &Runtime<UiState>, size: (f32, f32), dark: bool, tag: &str, prose_n: u64, normal_prose: &'static str) {
    let all = live(rt);
    let prose_entry = keyed(&all, &format!("entry:{prose_n}"));
    let prose_text = text_in(&all, &prose_entry, "The coordinator locks");
    let entry_w = prose_entry.rect[2];
    let spec = rune::AppSpec {
        fonts: loom_app::theme::FONTS,
        families: loom_app::theme::FAMILIES,
        ..rune::AppSpec::new("ref-md", size, || (0.0f32, ""), |(w, prose): &(f32, &'static str), cx: &mut rune::Cx<(f32, &'static str)>| {
            let k = loom_app::theme::kit(cx.system_dark());
            let links = loom_app::prose::Links::default();
            let target = loom_app::view::openui::ActionTarget::ReadOnly;
            rune::col().w_full().child(rune::col().w(*w).child(loom_app::prose::markdown(&k, prose, "ref-md", loom_app::prose::Wrap::Words, loom_app::prose::Body::Settled, &links, &target)))
        })
    };
    let mut ref_rt = App::new(spec).init(move || (entry_w, normal_prose)).headless_runtime(size, Env::new(dark, 2.0));
    ref_rt.frame(0.0);
    let ref_all = ref_rt.elements();
    let ref_text = ref_all.iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains("The coordinator locks"))).expect("ref prose text");
    let (got_sz, ref_sz) = (prose_text.text_size.expect("prose text_size"), ref_text.text_size.expect("ref text_size"));
    assert!((got_sz[0] - ref_sz[0]).abs() < 0.5 && (got_sz[1] - ref_sz[1]).abs() < 0.5, "{tag}/normal-prose: Wrap::Anywhere diverged from Wrap::Words ({got_sz:?} vs {ref_sz:?})");
}

#[test]
fn long_path_links_and_urls_wrap_inside_chat_prose_column() {
    const LONG_PATH_1: &str = "/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration.patch";
    const LONG_PATH_2: &str = "/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration-plan.md";
    const LONG_URL: &str = "https://github.com/derektraini/loom/blob/main/crates/loom-app/src/view/conversation.rs#L1234567890-L1234567999";
    const NORMAL_PROSE: &str = "The coordinator locks messages and the composer into a centred column so normal prose wraps cleanly at word boundaries.";
    let prose_doc = format!(
        "Because both projects live on your machine, you can point at the artifacts directly:\n\n\
         - **Patch:** `{LONG_PATH_1}`\n- **Plan:** [{LONG_PATH_2}]({LONG_PATH_2})\n- **URL:** {LONG_URL}\n\n\
         Paragraph with link [{LONG_PATH_1}]({LONG_PATH_1}), inline code `{LONG_PATH_2}`, bare path /Users/you/Library/ApplicationSupport/Loom/projects/demo-app/library/artifacts/t-0011/very-long-unspaced-filename-that-must-wrap.md, and URL {LONG_URL}."
    );
    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        for (size, tag) in [((1280.0, 800.0), "1280"), ((900.0, 560.0), "900")] {
            let doc = prose_doc.clone();
            let rt = render(size, dark, move |s| {
                scene("conversation", s);
                let v = s.view_mut().unwrap();
                let next = v.conv.last().map_or(1, |e| e.n + 1);
                v.conv.push(loom_core::model::ConvEntry { n: next, ts: 1000, body: loom_core::model::ConvBody::Coordinator { text: doc, turn: 1, ui: Vec::new(), event: String::new() } });
                v.conv.push(loom_core::model::ConvEntry { n: next + 1, ts: 1001, body: loom_core::model::ConvBody::Coordinator { text: NORMAL_PROSE.into(), turn: 2, ui: Vec::new(), event: String::new() } });
                v.busy = true;
                v.stream = format!("- **Patch:** `{LONG_PATH_1}`");
            });
            let conv = &rt.state.view().unwrap().conv;
            let (long_n, prose_n) = (conv[conv.len() - 2].n, conv[conv.len() - 1].n);
            assert_prose_contained(&rt, &format!("coord-{mode}-{tag}/settled"), &format!("entry:{long_n}"), "conv");
            assert_prose_contained(&rt, &format!("coord-{mode}-{tag}/stream"), "conv-stream", "conv");
            assert_normal_md_matches_words(&rt, size, dark, &format!("coord-{mode}-{tag}"), prose_n, NORMAL_PROSE);
        }
    }
    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        for (size, tag) in [((1280.0, 800.0), "1280"), ((900.0, 560.0), "900")] {
            let doc = prose_doc.clone();
            let rt = render(size, dark, move |s| {
                scene("thread-open", s);
                let tid = s.open_thread.clone().expect("open thread");
                let items = s.view_mut().unwrap().transcripts.get_mut(&tid).expect("thread transcript");
                let next = items.last().map_or(1, |i| i.n + 1);
                items.push(loom_core::model::TranscriptItem { n: next, ts: 1000, body: loom_core::model::Item::Assistant { text: doc } });
            });
            let tid = rt.state.open_thread.clone().expect("open thread");
            let long_n = rt.state.view().unwrap().transcripts[&tid].last().unwrap().n;
            assert_prose_contained(&rt, &format!("thread-{mode}-{tag}/settled"), &format!("item:{long_n}"), "thread-scroll");
        }
    }
}

/// F-06, F-09, F-10, F-17: Safeguards popovers & Review ⋯ menus stay clamped inside `main-pane`
/// with zero row-4 Confirm clipping; Overview Plan|Files tabs use `.fit()` with the project mark
/// inline in the heading; narrow floating Needs-you drawer has a 32 pt Close × button and a
/// subtle Light-mode scrim; macOS menu bar exposes Project, View, and Thread commands.
#[test]
fn track_b_popovers_overview_floating_queue_and_menu_bar() {
    for dark in [true, false] {
        // F-06a: Thread Details popover (356 pt) stays inside main-pane.
        let rt = render((1280.0, 800.0), dark, |s| scene("thread-safeguards-popover", s));
        let all = live(&rt);
        let pane = keyed(&all, "main-pane");
        let pop = keyed(&all, "thread-details-popover");
        assert!(pop.rect[0] >= pane.rect[0] - 0.5 && pop.rect[0] + pop.rect[2] <= pane.rect[0] + pane.rect[2] + 0.5,
            "dark={dark}: thread-details-popover {:?} spilled outside main-pane {:?}", pop.rect, pane.rect);
        assert!(pop.rect[1] >= pane.rect[1] - 0.5 && pop.rect[1] + pop.rect[3] <= pane.rect[1] + pane.rect[3] + 0.5,
            "dark={dark}: thread-details-popover {:?} spilled vertically outside main-pane {:?}", pop.rect, pane.rect);

        // F-06b: Review safeguard row ⋯ menu stays inside main-pane & row 4 Confirm is unclipped.
        let rt = render((1280.0, 800.0), dark, |s| scene("review-checks-menu", s));
        let all = live(&rt);
        let pane = keyed(&all, "main-pane");
        let menu = all.iter().find(|e| e.role == "menu").expect("open safeguard row menu");
        assert!(menu.rect[0] >= pane.rect[0] - 0.5 && menu.rect[0] + menu.rect[2] <= pane.rect[0] + pane.rect[2] + 0.5,
            "dark={dark}: safeguard ⋯ menu {:?} spilled outside main-pane {:?}", menu.rect, pane.rect);
        let confirm4 = keyed(&all, "check:4:confirm");
        let input = keyed(&all, "review-check-input");
        assert!(confirm4.rect[1] + confirm4.rect[3] <= input.rect[1] + 0.5,
            "dark={dark}: row 4 Confirm {:?} clipped behind review-check-input {:?}", confirm4.rect, input.rect);

        // F-09: Overview Plan|Files|Scheduled segmented control uses .fit() and project icon sits in header.
        let rt = render((1280.0, 800.0), dark, |s| scene("overview-plan", s));
        let all = live(&rt);
        let tabs = keyed(&all, "overview-tabs");
        let head = keyed(&all, "overview-head");
        let icon = keyed(&all, "overview-icon");
        assert!(tabs.rect[2] < 320.0, "dark={dark}: overview-tabs stretched wide: {:?}", tabs.rect);
        assert!(icon.rect[1] >= head.rect[1] - 0.5 && icon.rect[1] + icon.rect[3] <= head.rect[1] + head.rect[3] + 0.5,
            "dark={dark}: overview-icon {:?} must sit inline inside overview-head {:?}", icon.rect, head.rect);

        // F-17: Narrow floating Needs-you drawer has a 32 pt Close × button and Light-mode scrim.
        let mut rt = render((900.0, 560.0), dark, |s| scene("queue-float", s));
        let all = live(&rt);
        let close = keyed(&all, "needs-float-close");
        let catcher = keyed(&all, "needs-float-catcher");
        assert!(close.rect[2] >= 31.5 && close.rect[3] >= 31.5, "dark={dark}: close button hit target < 32pt: {:?}", close.rect);
        if dark {
            assert!(catcher.fill.a < 0.01, "dark mode catcher stays transparent: {:?}", catcher.fill);
        } else {
            assert!((0.08..=0.18).contains(&catcher.fill.a), "light mode catcher needs subtle ~12% scrim: {:?}", catcher.fill);
        }
        let (cx, cy) = (close.rect[0] + close.rect[2] * 0.5, close.rect[1] + close.rect[3] * 0.5);
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.queue.overlay, "dark={dark}: Close × must dismiss floating Needs-you panel");
    }

    // F-10: macOS menu bar populates Project, View, and Thread commands with valid shortcuts.
    let items = loom_app::menu_items();
    let by_menu = |name: &str| items.iter().filter(|i| matches!(i.location(), rune::MenuLocation::Named(m) if m == name) && !i.is_separator()).count();
    assert_eq!(by_menu("Project"), 8, "Project menu: New Project, Quick Jump, Improve Prompt, Plan, Files, Scheduled, Idea Constellation, Project Settings");
    assert_eq!(by_menu("View"), 6, "View menu: Sidebar, Hide Sidebar Completely, Needs You, Terminal, Split Right, Split Down");
    assert_eq!(by_menu("Thread"), 3, "Thread menu: Thread Details, Review Changes, Checkpoints…");
    assert_eq!(by_menu("Help"), 2, "Help menu: What's New in Loom…, Start Interactive Tour");
}

#[test]
fn f02_thread_details_scroll_gutter_and_expanded_safeguards_plus_steps_scroll_cleanly() {
    use loom_app::state::Disclosure;
    use loom_core::steps::{Step, StepStatus, TaskList};

    for dark in [true, false] {
        for size in [(1280.0, 800.0), (1000.0, 620.0)] {
            let mut rt = render(size, dark, |s| {
                scene("thread-header-crowded", s);
                let now = s.now();
                let v = s.view_mut().expect("project view");
                v.threads[0].steps = Some(TaskList {
                    written_at: now - 10,
                    steps: (1..=6)
                        .map(|i| Step {
                            id: format!("s{i}"),
                            content: format!("Step {i}: verify thread details layout and scrolling"),
                            status: if i <= 3 { StepStatus::Completed } else if i == 4 { StepStatus::InProgress } else { StepStatus::Pending },
                            active: String::new(),
                        })
                        .collect(),
                });
                s.disclosures.thread_details_checks = Disclosure::Open;
                s.disclosures.thread_details_steps = Disclosure::Open;
                s.open_menu = Some("thread-details:t-0001".into());
            });
            let all = live(&rt);
            let pane = keyed(&all, "main-pane");
            let pop = keyed(&all, "thread-details-popover");
            let scroll_area = keyed(&all, "thread-details-scroll-scroll-area");
            let scroll = keyed(&all, "thread-details-scroll");
            assert!(pop.rect[0] >= pane.rect[0] - 0.5 && pop.rect[0] + pop.rect[2] <= pane.rect[0] + pane.rect[2] + 0.5,
                "dark={dark} size={size:?}: popover {:?} spilled horizontally outside main-pane {:?}", pop.rect, pane.rect);
            assert!(pop.rect[1] >= pane.rect[1] - 0.5 && pop.rect[1] + pop.rect[3] <= pane.rect[1] + pane.rect[3] + 0.5,
                "dark={dark} size={size:?}: popover {:?} spilled vertically outside main-pane {:?}", pop.rect, pane.rect);

            // Right-hand scroll gutter keeps every trailing button clear of the vertical scrollbar.
            let all_els = rt.elements();
            let sb = all_els.iter().find(|e| e.key.as_deref() == Some("scroll-bar") && e.path.starts_with(&scroll_area.path)).expect("details vertical scrollbar");
            for key in ["thread-branch", "thread-back-research", "thread-details-pr-open", "thread-details-safeguards-toggle", "thread-details-steps-toggle", "thread-details-quiet-toggle"] {
                let el = keyed(&all, key);
                assert!(el.rect[0] + el.rect[2] <= sb.rect[0] + 0.5,
                    "dark={dark} size={size:?}: {key} {:?} overlapped vertical scrollbar {:?}", el.rect, sb.rect);
            }

            // Expanding Safeguards + Steps makes Steps and Runtime reachable by scrolling thread-details-scroll.
            let quiet_before = keyed(&all, "thread-details-quiet").rect;
            let scroll_bottom = scroll.rect[1] + scroll.rect[3];
            assert!(quiet_before[1] + quiet_before[3] > scroll_bottom, "expanded Safeguards + Steps overflows viewport and requires scrolling");
            let (mx, my) = (scroll.rect[0] + scroll.rect[2] * 0.5, scroll.rect[1] + scroll.rect[3] * 0.5);
            for _ in 0..12 {
                rt.wheel(mx, my, -80.0);
                rt.frame(1.0 / 60.0);
            }
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            let after = live(&rt);
            let scroll_after = keyed(&after, "thread-details-scroll").rect;
            let quiet_after = keyed(&after, "thread-details-quiet").rect;
            assert!(quiet_after[1] < quiet_before[1] - 40.0, "dark={dark} size={size:?}: thread-details-scroll did not scroll Runtime into view ({quiet_before:?} -> {quiet_after:?})");
            assert!(quiet_after[1] + quiet_after[3] <= scroll_after[1] + scroll_after[3] + 2.0,
                "dark={dark} size={size:?}: Runtime row {:?} still clipped after scrolling viewport {:?}", quiet_after, scroll_after);
        }
    }
}

fn click_el(rt: &mut Runtime<UiState>, key: &str) {
    let el = keyed(&live(rt), key);
    let (x, y) = (el.rect[0] + el.rect[2] * 0.5, el.rect[1] + el.rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

fn make_land_op(tid: &str, title: &str, head: &str, now: i64, reason: &str, blocker: Option<&str>) -> loom_core::remote::RemoteOpRecord {
    use loom_core::pr::{Mergeable, PrState};
    use loom_core::remote::{Lease, PrPreview, PushRelation, RemoteOpKind, RemoteOpRecord, RemoteOpStatus};
    RemoteOpRecord {
        id: "rop-audit-land".into(),
        op: RemoteOpKind::Land,
        status: RemoteOpStatus::Open,
        repo: "loom".into(),
        remote_url: "https://github.com/derektraini/loom.git".into(),
        host: Some("github.com".into()),
        thread: Some(tid.into()),
        thread_title: Some(title.into()),
        branch: Some(format!("loom/{tid}")),
        base: "main".into(),
        reason: Some(reason.into()),
        suggested: true,
        sign_and_ready: false,
        head: Some(head.into()),
        lease: Some(Lease::Oid(head.into())),
        relation: Some(PushRelation::FastForward),
        added: Vec::new(),
        added_total: 2,
        dropped_total: 0,
        behind_base: 0,
        unsigned_commits: 1,
        pr: Some(PrPreview {
            number: 42,
            url: "https://github.com/derektraini/loom/pull/42".into(),
            state: PrState::Open,
            review: Some("Approved".into()),
            mergeable: Some(Mergeable::Mergeable),
            head_oid: Some(head.into()),
            failing_checks: Vec::new(),
            pending_checks: Vec::new(),
            passed_checks: 3,
            unresolved_threads: 0,
        }),
        sync: None,
        unsettled_safeguards: Vec::new(),
        blocker: blocker.map(str::to_owned),
        previewed_at: now - 10,
        result: None,
    }
}

#[test]
fn f01_sidebar_rail_and_toolbar_badge_never_disagree_for_land_op_or_needs_you_safeguard() {
    use loom_core::checks::{Check, Origin, Status};
    use loom_core::model::{StateKind, ThreadState};

    // 1. Pending Coordinator Land op on the sole Ready thread must NOT double-count "+1 ready".
    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("board-ready", s);
        let now = s.now();
        let v = s.view_mut().unwrap();
        v.threads.retain(|t| t.id == "t-0001");
        v.checks.clear();
        let head = v.threads[0].git.head.clone().unwrap_or_else(|| "abc1234".into());
        let title = v.threads[0].title.clone();
        v.remote_ops.push(make_land_op("t-0001", &title, &head, now, "All checks verified.", None));
    });
    let all = live(&rt);
    let slug = rt.state.current.clone().unwrap();
    let st_el = keyed(&all, &format!("project:{slug}:status"));
    assert!(st_el.text.as_deref().is_some_and(|t| t.starts_with("Waiting on you · land ")), "got {:?}", st_el.text);
    assert!(!all.iter().any(|e| e.key.as_deref() == Some(&format!("project:{slug}:secondary"))), "sole Land target must not emit duplicate +1 ready suffix");
    assert!(all.iter().any(|e| e.key.as_deref() == Some("needs-remote:rop-audit-land")));
    assert_eq!(keyed(&all, "needs-count").text.as_deref(), Some("1"));
    rt.update(|s, _| s.inspector.set_open(false));
    rt.frame(1.0 / 60.0);
    assert!(live(&rt).iter().any(|e| e.key.as_deref() == Some("needs-badge")));

    // 2. Non-landable Idle thread with Status::NeedsYou safeguard syncs Sidebar, Right Rail, and hidden badge.
    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("board-ready", s);
        let now = s.now();
        let v = s.view_mut().unwrap();
        v.threads.retain(|t| t.id == "t-0001");
        v.threads[0].state = ThreadState::from(StateKind::Idle);
        v.threads[0].git.ahead = 0;
        v.threads[0].git.landed = false;
        v.threads[0].pr = None;
        let mut chk = Check::new(1, "Verify physical device output", Origin::Agent, now - 20);
        chk.status = Status::NeedsYou;
        v.checks.insert("t-0001".into(), vec![chk]);
    });
    let all = live(&rt);
    let slug = rt.state.current.clone().unwrap();
    assert!(keyed(&all, &format!("project:{slug}:status")).text.as_deref().is_some_and(|t| t.contains("confirm 1 safeguard")));
    assert!(all.iter().any(|e| e.key.as_deref() == Some("needs-safeguard:t-0001")));
    assert_eq!(keyed(&all, "needs-count").text.as_deref(), Some("1"));
    rt.update(|s, _| s.inspector.set_open(false));
    rt.frame(1.0 / 60.0);
    assert!(live(&rt).iter().any(|e| e.key.as_deref() == Some("needs-badge")));
    rt.update(|s, _| s.inspector.set_open(true));
    rt.frame(1.0 / 60.0);
    click_el(&mut rt, "needs-safeguard:t-0001:1:confirm");
    let after = live(&rt);
    assert!(!after.iter().any(|e| e.key.as_deref() == Some("needs-safeguard:t-0001")));
    assert!(after.iter().any(|e| e.key.as_deref() == Some("needs-all-clear")));
    assert!(!keyed(&after, &format!("project:{slug}:status")).text.as_deref().unwrap_or("").starts_with("Waiting on you"));
}

#[test]
fn f09_ready_details_land_preview_wraps_without_clipping_and_toggle_says_hide_details() {
    let long_reason = "Safeguards verified across Dark and Light themes with zero layout shift; all branch commits are clean and ready to land onto main.";
    let long_blocker = "Waiting for branch protection status check ci/build-macos-arm64 to report passing before Land can proceed.";
    for dark in [true, false] {
        for rail_w in [340.0_f32, 290.0_f32] {
            let mut rt = render((1280.0, 800.0), dark, move |s| {
                scene("board-ready", s);
                s.inspector.set_width(rail_w);
                let now = s.now();
                let v = s.view_mut().unwrap();
                let head = v.threads[0].git.head.clone().unwrap_or_else(|| "abc1234".into());
                let title = v.threads[0].title.clone();
                v.remote_ops.push(make_land_op("t-0001", &title, &head, now, long_reason, Some(long_blocker)));
            });
            let before = live(&rt);
            let toggle_closed = keyed(&before, "needs-ready-toggle:t-0001");
            assert_eq!(text_in(&before, &toggle_closed, "Details").text.as_deref(), Some("Details"));
            click_el(&mut rt, "needs-ready-toggle:t-0001");
            let after = live(&rt);
            let toggle_open = keyed(&after, "needs-ready-toggle:t-0001");
            assert_eq!(text_in(&after, &toggle_open, "Hide details").text.as_deref(), Some("Hide details"));
            assert!((toggle_open.rect[2] - toggle_closed.rect[2]).abs() < 0.5, "dark={dark} rail={rail_w}: Details <-> Hide details width shifted");
            let card = keyed(&after, "needs-ready:t-0001");
            for key in ["board-ready:t-0001:land-reason", "board-ready:t-0001:land-blocker"] {
                let note = keyed(&after, key);
                assert!(note.wrap, "dark={dark} rail={rail_w}: {key} must wrap");
                let text_h = note.text_size.map_or(0.0, |s| s[1]);
                assert!(text_h <= note.rect[3] + 1.5, "dark={dark} rail={rail_w}: {key} clipped vertically ({text_h} > {})", note.rect[3]);
                assert!(right(note.rect) <= right(card.rect) + 0.5, "dark={dark} rail={rail_w}: {key} overflowed card");
            }
            let refresh = keyed(&after, "board-ready:t-0001:refresh-preview");
            assert!(right(refresh.rect) <= right(card.rect) + 0.5, "dark={dark} rail={rail_w}: Refresh clipped outside card");
        }
    }
}

#[test]
fn f14_rail_scope_segmented_control_sizes_intrinsically_with_zero_cls() {
    for dark in [true, false] {
        let rt = render((1280.0, 800.0), dark, |s| scene("cross-project-all", s));
        let all = live(&rt);
        let head = keyed(&all, "needs-scope-head");
        let seg = keyed(&all, "needs-scope");
        assert!(seg.rect[2] < head.rect[2] - 40.0, "dark={dark}: needs-scope ({:.1}) must size intrinsically inside head ({:.1})", seg.rect[2], head.rect[2]);
    }
}

#[test]
fn f16_expanded_done_mounts_show_fewer_in_section_header() {
    use loom_core::model::{StateKind, ThreadState};

    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("board-ready", s);
        let now = s.now();
        let v = s.view_mut().unwrap();
        let template = v.threads[0].clone();
        v.threads.clear();
        for i in 1..=20 {
            let mut t = template.clone();
            t.id = format!("t-{i:04}");
            t.title = format!("Completed task {i}");
            t.state = ThreadState::from(StateKind::Resolved);
            t.pr = None;
            t.git.landed = true;
            t.updated = now - (i as i64 * 60);
            v.threads.push(t);
        }
    });
    assert!(!live(&rt).iter().any(|e| e.key.as_deref() == Some("needs-done-fewer")));
    click_el(&mut rt, "needs-done-all");
    assert!(rt.state.queue.done_all);
    let expanded = live(&rt);
    let done_head = keyed(&expanded, "needs-done");
    let fewer = keyed(&expanded, "needs-done-fewer");
    assert!(fewer.path.starts_with(&done_head.path), "Show fewer must live inside Done section header");
    click_el(&mut rt, "needs-done-fewer");
    assert!(!rt.state.queue.done_all);
    assert!(!live(&rt).iter().any(|e| e.key.as_deref() == Some("needs-done-fewer")));
}

#[test]
fn f19_f24_sidebar_a11y_order_tooltips_distinct_icons_and_project_show_menu() {
    use loom_core::model::SidebarMode;
    use rune::accesskit::Action as Ak;

    // 1. Distinct Loom Settings (gear) vs Project Settings (sliders) glyphs.
    assert_eq!(loom_app::theme::GEAR.name, "loom-gear");
    assert_eq!(loom_app::theme::SLIDERS.name, "loom-sliders");
    assert_ne!(loom_app::theme::GEAR.body, loom_app::theme::SLIDERS.body);

    // 2. sidebar-toggle sits at the leading position in AX tree order (before sidebar & toolbar),
    //    expanded tooltips use standardized macOS shortcut glyphs, and project rows expose ShowContextMenu.
    let mut rt = render((1280.0, 800.0), true, |s| scene("sidebar-icons", s));
    let all = live(&rt);
    let ax_json = rt.accessibility_json().to_string();
    let ax_pos = |needle: &str| ax_json.find(needle).unwrap_or_else(|| panic!("missing {needle} in AX tree"));
    assert!(ax_pos("Collapse sidebar") < ax_pos("New project"), "sidebar-toggle must precede sidebar items in AXWindow");
    assert!(ax_pos("Collapse sidebar") < ax_pos("Project Settings"), "sidebar-toggle must precede trailing toolbar in AXWindow");
    assert_eq!(keyed(&all, "settings-open").help.as_deref(), Some("Project Settings · ⌘;"));
    assert!(keyed(&all, "sidebar-new").help.as_deref().is_some_and(|h| h.contains("· ⌘N")));
    assert!(keyed(&all, "sidebar-palette").help.as_deref().is_some_and(|h| h.contains("· ⌘K")));
    assert!(keyed(&all, "sidebar-loom-settings").help.as_deref().is_some_and(|h| h.contains("· ⌘,")));

    let first_slug = rt.state.projects[0].slug.clone();
    let row_key = format!("project:{first_slug}");
    assert!(ax_json.contains("\"context-menu\"") && ax_json.contains("\"Show menu\""), "project row must advertise ShowContextMenu and Show menu custom action");
    assert!(rt.accessibility_action(&row_key, Ak::ShowContextMenu, None), "project row must support ShowContextMenu");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.project_menu.as_ref().is_some_and(|(sl, _)| sl == &first_slug), "ShowContextMenu must open project menu");
    rt.update(|s, _| s.project_menu = None);
    rt.frame(1.0 / 60.0);

    // 3. Collapsed mode preserves standardized .help() tooltips with macOS glyph shortcuts.
    rt.update(|s, _| s.sidebar_mode = SidebarMode::Collapsed);
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let collapsed = live(&rt);
    assert_eq!(keyed(&collapsed, "sidebar-new").help.as_deref(), Some("New project · ⌘N"));
    assert_eq!(keyed(&collapsed, "sidebar-palette").help.as_deref(), Some("Quick jump · ⌘K"));
    assert_eq!(keyed(&collapsed, "sidebar-loom-settings").help.as_deref(), Some("Loom Settings · ⌘,"));
    assert!(rt.accessibility_action(&row_key, Ak::ShowContextMenu, None), "collapsed project tile must support ShowContextMenu");
}

#[test]
fn f26_opening_modal_sheet_or_popover_clears_sidebar_hover_and_tooltips() {
    use loom_app::state::RailHoverTarget;
    use loom_core::model::SidebarMode;

    // 1. Collapsed sidebar rail_hover_card clears immediately when a modal or popover opens.
    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("sidebar-icons", s);
        s.sidebar_mode = SidebarMode::Collapsed;
        let slug = s.projects[0].slug.clone();
        s.sidebar_ui.rail_hover = Some(RailHoverTarget::Project(slug));
    });
    assert!(live(&rt).iter().any(|e| e.key.as_deref() == Some("sidebar-rail-hover-card")));
    rt.update(|s, tx| s.open_palette(tx));
    rt.frame(1.0 / 60.0);
    assert!(!live(&rt).iter().any(|e| e.key.as_deref() == Some("sidebar-rail-hover-card")));
    assert!(rt.state.sidebar_ui.rail_hover.is_none());

    // 2. Expanded sidebar .help() tooltip clears when a popover/sheet opens.
    let mut rt = render((1280.0, 800.0), true, |s| scene("sidebar-icons", s));
    let btn = keyed(&live(&rt), "sidebar-loom-settings");
    rt.pointer_move(btn.rect[0] + btn.rect[2] * 0.5, btn.rect[1] + btn.rect[3] * 0.5);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.help_tooltip().is_some(), "hovering sidebar-loom-settings opens tooltip");
    rt.update(|s, _| s.open_menu = Some("sidebar-sort".into()));
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.help_tooltip().is_none(), "opening popover must clear active sidebar tooltip");
}

#[test]
fn f27_in_progress_subtitle_clears_progress_bar_and_review_demotes_rail_sign_merge() {
    let rt = render((1280.0, 800.0), true, |s| scene("board-progress", s));
    let all = live(&rt);
    let sub = keyed(&all, "needs-line:t-0002:sub");
    let bar = keyed(&all, "needs-line:t-0002:progress");
    assert!(bar.rect[1] - (sub.rect[1] + sub.rect[3]) >= 6.0, "subtitle {:?} needs >= 6 pt clearance above progress bar {:?}", sub.rect, bar.rect);

    // Opening Review for a ReadyToSign thread demotes its Right Rail Sign & Merge CTA off Contrast
    // (both while loading and once loaded, and inside an expanded Details Land preview).
    let k = loom_app::theme::kit(true);
    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("autopilot-tripped", s);
        let now = s.now();
        let v = s.view_mut().unwrap();
        let head = v.threads[0].git.head.clone().unwrap_or_else(|| "abc1234".into());
        let title = v.threads[0].title.clone();
        v.remote_ops.push(make_land_op("t-0001", &title, &head, now, "Ready to land.", None));
        s.board.open = Some("t-0001".into());
    });
    let before = live(&rt);
    let land_before = keyed(&before, "needs-land:t-0001");
    assert_eq!(land_before.fill, k.c.bg_contrast, "before Review opens, rail Sign & Merge is Contrast");

    rt.update(|s, _| {
        s.open_thread("t-0001");
        s.screen = loom_app::state::Screen::Review;
        s.review = None;
    });
    rt.frame(1.0 / 60.0);
    let loading = live(&rt);
    assert_ne!(keyed(&loading, "needs-land:t-0001").fill, k.c.bg_contrast, "loading Review must demote rail Sign & Merge off Contrast");
    assert_ne!(keyed(&loading, "board-ready:t-0001:confirm-land").fill, k.c.bg_contrast, "loading Review must demote Details Land CTA off Contrast");
}

/// F26: Opening any modal, sheet, or popover clears active sidebar hover cards and suppresses
/// stale native sidebar `.help()` tooltips.
#[test]
fn f26_opening_popover_clears_sidebar_rail_hover_and_help_tooltips() {
    use loom_app::state::RailHoverTarget;
    use loom_core::model::SidebarMode;

    // 1. Collapsed sidebar rail hover card clears when a popover opens.
    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("sidebar-icons", s);
        s.set_sidebar_mode(SidebarMode::Collapsed);
        let slug = s.projects[0].slug.clone();
        s.sidebar_ui.rail_hover = Some(RailHoverTarget::Project(slug));
    });
    assert!(live(&rt).iter().any(|e| e.key.as_deref() == Some("sidebar-rail-hover-card")), "rail hover card shows before popover opens");
    rt.update(|s, _| s.open_menu = Some("composer-model".into()));
    rt.frame(1.0 / 60.0);
    assert!(live(&rt).iter().all(|e| e.key.as_deref() != Some("sidebar-rail-hover-card")), "opening a popover must hide sidebar-rail-hover-card");
    assert!(rt.state.sidebar_ui.rail_hover.is_none(), "poll must clear stale sidebar_ui.rail_hover while popover is open");

    // 2. Expanded sidebar `.help()` goal tooltip dismisses when a non-modal popover opens.
    let mut rt = render((1280.0, 800.0), true, |s| scene("sidebar-icons", s));
    let slug = rt.state.projects.iter().find(|p| !p.goal.trim().is_empty()).expect("project with goal").slug.clone();
    let row_key = format!("project:{slug}");
    let row = keyed(&live(&rt), &row_key);
    assert!(row.help.is_some(), "project row carries goal tooltip at rest");
    rt.pointer_move(row.rect[0] + row.rect[2] * 0.5, row.rect[1] + row.rect[3] * 0.5);
    for _ in 0..40 {
        rt.frame(0.05);
    }
    assert!(rt.help_tooltip().is_some(), "hovering project row opens native .help() tooltip");

    rt.update(|s, _| s.open_menu = Some("composer-model".into()));
    for _ in 0..20 {
        rt.frame(0.05);
    }
    assert!(rt.help_tooltip().is_none(), "opening Model popover must clear stale sidebar .help() tooltip");
    assert!(keyed(&live(&rt), &row_key).help.is_none(), "sidebar row suppresses .help() while popover is open");

    rt.update(|s, _| s.open_menu = None);
    rt.frame(1.0 / 60.0);
    assert!(keyed(&live(&rt), &row_key).help.is_some(), "closing popover restores sidebar row .help()");
}

/// F02 remainder: Thread Details (⌃⌘I) anchors horizontally to the Details trigger button (not
/// centered mid-transcript) and includes a top-right Close ('×') button alongside the ⌃⌘I hint.
#[test]
fn f02_thread_details_anchors_to_trigger_with_close_button() {
    let mut rt = render((1600.0, 1000.0), true, |s| {
        scene("thread-header-crowded", s);
        s.open_menu = Some("thread-details:t-0001".into());
    });
    let all = live(&rt);
    let trig = keyed(&all, "thread-details").rect;
    let pop = keyed(&all, "thread-details-popover").rect;
    let pane = keyed(&all, "main-pane").rect;
    let (trig_cx, pop_cx, pane_cx) = (trig[0] + trig[2] * 0.5, pop[0] + pop[2] * 0.5, pane[0] + pane[2] * 0.5);
    assert!(trig_cx >= pop[0] && trig_cx <= pop[0] + pop[2], "Details trigger center {trig_cx} must sit over popover {pop:?}");
    assert!((pop_cx - trig_cx).abs() < (pop_cx - pane_cx).abs(), "popover center {pop_cx} should anchor to trigger {trig_cx}, not mid-transcript {pane_cx}");

    let close = keyed(&all, "thread-details-close").rect;
    assert!(close[2] >= 31.5 && close[3] >= 31.5, "Close button must meet 32 pt hit target: {close:?}");
    rt.pointer_move(close[0] + close[2] * 0.5, close[1] + close[3] * 0.5);
    rt.pointer_down(close[0] + close[2] * 0.5, close[1] + close[3] * 0.5);
    rt.pointer_up(close[0] + close[2] * 0.5, close[1] + close[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open_menu.is_none() && live(&rt).iter().all(|e| e.key.as_deref() != Some("thread-details-popover")));
}

/// F27: Checkpoints modal sizes height to its content (max 560 pt) so 2 checkpoints leave no void.
#[test]
fn f27_checkpoints_modal_sizes_to_content_max_560() {
    fn mk_cp(id: u64, turn: u32, kind: &str) -> loom_core::checkpoint::Checkpoint {
        serde_json::from_value(serde_json::json!({
            "id": id, "ts": 1_700_000_000_i64 + id as i64 * 60, "turn": turn, "kind": kind,
            "summary": format!("Checkpoint summary for turn {turn}"), "files_changed": 2,
            "transcript_n": id, "oid": "abc1234", "native_session_id": "s", "state": "ready_for_review", "reason": ""
        })).unwrap()
    }
    let rt_small = render((1280.0, 800.0), true, |s| {
        scene("thread-header-crowded", s);
        s.view_mut().unwrap().checkpoints.insert("t-0001".into(), loom_app::state::CheckpointList { items: vec![mk_cp(1, 0, "start"), mk_cp(2, 1, "turn")], files_note: None, turn_changes: Vec::new() });
        s.checkpoints = Some("t-0001".into());
    });
    let small_h = keyed(&live(&rt_small), "checkpoints-dialog").rect[3];
    assert!(small_h < 420.0, "2 checkpoints must fit compactly without ~240 pt void, got {small_h}");

    let rt_tall = render((1280.0, 800.0), true, |s| {
        scene("thread-header-crowded", s);
        let items = (1..=12).map(|i| mk_cp(i, i as u32, if i == 1 { "start" } else { "turn" })).collect();
        s.view_mut().unwrap().checkpoints.insert("t-0001".into(), loom_app::state::CheckpointList { items, files_note: None, turn_changes: Vec::new() });
        s.checkpoints = Some("t-0001".into());
    });
    let tall_h = keyed(&live(&rt_tall), "checkpoints-dialog").rect[3];
    assert!((500.0..=560.5).contains(&tall_h), "12 checkpoints must cap at 560 pt max, got {tall_h}");
}

/// F27: Report safeguard `[✓] Verified` top-aligns with line 1 of multi-line titles, and PR URLs
/// in thread system rows render as clickable links.
#[test]
fn f27_report_safeguard_top_aligns_and_system_pr_url_is_clickable() {
    use loom_core::model::TranscriptItem;
    const PR_URL: &str = "https://github.com/derektraini/loom/pull/407";

    let mut rt = render((1280.0, 800.0), true, |s| {
        scene("thread-header-crowded", s);
        let now = s.now();
        let ts = s.view_mut().unwrap().transcripts.entry("t-0001".into()).or_default();
        ts.clear();
        ts.push(TranscriptItem {
            n: 1, ts: now - 20,
            body: loom_core::model::Item::Report(loom_core::model::TurnReport {
                status: loom_core::report::ReportStatus::Done, text: "All checks verified.".into(), question: String::new(), options: Vec::new(), multi_select: false, recommended: None, picked: None, decision: None,
                safeguards: vec![loom_core::checks::Receipt { id: 1, text: "Empty Needs you state uses the 40 pt inline 'All clear' header with truthful live Tech summary in both This project and All scopes across Dark and Light themes".into(), kind: loom_core::checks::ReceiptKind::Verified, added: false, why: None, evidence: Some("./bin/agent-cli gate --changed".into()), seen: loom_core::checks::Seen::default() }],
                detail: String::new(), ui: Vec::new(),
            }),
        });
        ts.push(TranscriptItem { n: 2, ts: now - 10, body: loom_core::model::Item::System { text: format!("Pushed the branch and opened pull request #407: {PR_URL}"), mark: None } });
    });
    let all = live(&rt);
    let guard = keyed(&all, "report:1:guard:0");
    let guard_texts: Vec<_> = all.iter().filter(|e| e.path.starts_with(&guard.path) && e.text.is_some()).collect();
    let verb_el = guard_texts.iter().find(|e| e.text.as_deref() == Some("Verified")).expect("Verified label");
    let title_el = guard_texts.iter().find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Empty Needs you"))).expect("multi-line safeguard title");
    assert!(title_el.rect[3] >= 30.0, "safeguard title should wrap to >= 2 lines: {:?}", title_el.rect);
    assert!((verb_el.rect[1] - title_el.rect[1]).abs() <= 3.0, "Verified {:?} must top-align with line 1 of {:?}", verb_el.rect, title_el.rect);

    let (click_x, click_y) = rt.find(PR_URL).expect("system row PR URL must be a clickable link");
    rt.pointer_move(click_x, click_y);
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), vec![PR_URL.to_owned()]);
}

/// F27: In-progress rows keep clean descender clearance above the 3 pt progress bar.
#[test]
fn f27_in_progress_clearance_above_progress_bar() {
    let rt_prog = render((1440.0, 900.0), true, |s| { scene("board-progress", s); s.inspector.set_open(true); });
    let all = live(&rt_prog);
    let sub = keyed(&all, "needs-line:t-0002:sub").rect;
    let bar = keyed(&all, "needs-line:t-0002:progress").rect;
    assert!(bar[1] - (sub[1] + sub[3]) >= 6.0, "In-progress subtitle {:?} needs >= 6 pt clearance above bar {:?}", sub, bar);
}

#[cfg(test)]
fn assert_openui_metrics_contained(rt: &Runtime<UiState>, openui_key: &str, label: &str) {
    let all = live(rt);
    let card = keyed(&all, openui_key);
    let card_right = right(card.rect);
    let prefix = format!("{}/", card.path);

    let texts: Vec<_> = all.iter().filter(|e| e.path.starts_with(&prefix) && e.text.is_some()).collect();
    assert!(!texts.is_empty(), "{label}: expected text nodes under {openui_key}");
    for t in &texts {
        let ink_w = t.text_size.map_or(0.0, |sz| sz[0]);
        let ink_right = t.rect[0] + ink_w;
        assert!(
            ink_w <= t.rect[2] + 1.5 && right(t.rect) <= card_right + 1.0 && ink_right <= card_right + 1.5,
            "{label}: text {:?} overflows box or card (ink_w={ink_w:.1}, box_w={:.1}, ink_right={ink_right:.1}, card_right={card_right:.1}, rect={:?})",
            t.text, t.rect[2], t.rect,
        );
    }

    let values = ["Rust + Axum", "Pre-Rust HTML", "Blocks MCP 15m", "Native Kit (~1-2h)"];
    let mut tile_rects = Vec::with_capacity(values.len());
    for v in values {
        let val_el = texts.iter().find(|e| e.text.as_deref() == Some(v)).expect("metric value element");
        let val_row_path = val_el.path.rsplit_once('/').expect("val_row parent").0;
        let tile_path = val_row_path.rsplit_once('/').expect("tile grandparent").0;
        let tile = all.iter().find(|e| e.path == tile_path).expect("metric tile container");
        let tile_right = right(tile.rect);
        let ink_right = val_el.rect[0] + val_el.text_size.map_or(0.0, |sz| sz[0]);
        assert!(
            right(val_el.rect) <= tile_right + 1.0 && ink_right <= tile_right + 1.5 && tile_right <= card_right + 1.0,
            "{label}: value {v:?} overflows tile (val_rect={:?}, ink_right={ink_right:.1}, tile_rect={:?}, card_right={card_right:.1})",
            val_el.rect, tile.rect,
        );
        tile_rects.push((v, tile.rect));
    }

    for i in 0..tile_rects.len() {
        for j in (i + 1)..tile_rects.len() {
            let (a_name, a) = tile_rects[i];
            let (b_name, b) = tile_rects[j];
            let overlap_x = a[0] < right(b) - 0.5 && b[0] < right(a) - 0.5;
            let overlap_y = a[1] < b[1] + b[3] - 0.5 && b[1] < a[1] + a[3] - 0.5;
            assert!(!(overlap_x && overlap_y), "{label}: tiles {a_name:?} ({a:?}) and {b_name:?} ({b:?}) overlap");
        }
    }

    let unbroken = texts.iter().find(|e| e.text.as_deref().is_some_and(|s| s.contains("v2026.12.21-release-candidate"))).expect("unbroken token");
    assert!(unbroken.rect[3] >= 35.0, "{label}: unbroken token should wrap to >= 2 lines: {:?}", unbroken.rect);
}

#[test]
fn openui_metrics_long_values_stay_contained_in_tiles_and_card() {
    const PROGRAM: &str = r#"```openui
root = Card([verdict, standalone], title: "TasteLab × Loom Verdict", badge: "Cherry-pick")
verdict = Metrics([
  {label: "TasteLab Stack", value: "Rust + Axum"},
  {label: "Core Fit", value: "Pre-Rust HTML"},
  {label: "Main Clash", value: "Blocks MCP 15m"},
  {label: "Recommended", value: "Native Kit (~1-2h)"}
])
standalone = Row([
  Metric("Unbroken Token", "v2026.12.21-release-candidate-0123456789", delta: "+12%", tone: "warning"),
  Metric("Long Verdict", "Native Kit (~1-2h) with zero overflow", delta: "OK", tone: "success")
], gap: 8)
```"#;

    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        for (size, queue_open, tag) in [
            ((1280.0, 800.0), false, "1280-wide"),
            ((1280.0, 800.0), true, "1280-queue"),
            ((900.0, 560.0), false, "900"),
        ] {
            let rt_coord = render(size, dark, move |s| {
                scene("conversation", s);
                s.inspector.set_open(queue_open);
                let v = s.view_mut().unwrap();
                v.conv.drain(1..);
                v.conv.push(loom_core::model::ConvEntry {
                    n: 2, ts: 1000,
                    body: loom_core::model::ConvBody::Coordinator { text: PROGRAM.into(), turn: 1, ui: Vec::new(), event: String::new() },
                });
            });
            assert_openui_metrics_contained(&rt_coord, "entry:2:openui:0", &format!("coord-{mode}-{tag}"));

            let rt_thread = render(size, dark, move |s| {
                scene("thread-open", s);
                s.inspector.set_open(queue_open);
                let tid = s.open_thread.clone().expect("open thread");
                let items = s.view_mut().unwrap().transcripts.get_mut(&tid).expect("thread transcript");
                items.clear();
                items.push(loom_core::model::TranscriptItem {
                    n: 1, ts: 1000,
                    body: loom_core::model::Item::Assistant { text: PROGRAM.into() },
                });
            });
            assert_openui_metrics_contained(&rt_thread, "item:1:openui:0", &format!("thread-{mode}-{tag}"));
        }
    }
}

#[test]
fn openui_charts_tables_and_forms_contain_long_text() {
    const PROGRAM: &str = r#"```openui
root = Card([viz_row, tbl, form], title: "Containment Audit")
viz_row = Row([donut, ring], gap: 12)
donut = DonutChart([{label: "very-long-unbroken-segment-label-that-must-truncate-cleanly", value: 75, tone: "success"}, {label: "Other", value: 25, tone: "warning"}], center: "1234567890")
ring = Ring(88, max: 100, label: "coverage-across-crates-loom-app-src-view-openui-charts-rs", tone: "success")
tbl = Table(["Name", "Value"], [["alpha", "1"], ["beta", "2"]], caption: "A very long table caption with an unbroken token https://example.com/very/long/caption/path/that/must/wrap/beside/copy-csv")
form = Form([sel, step, sld])
sel = Select("Deployment target with a very long label that must wrap cleanly", ["us-west-2-production-cluster-canary-ring-zero-deployment-target", "eu-west-1"], bind: $env, value: "us-west-2-production-cluster-canary-ring-zero-deployment-target")
step = Stepper("Maximum concurrent rollout replicas across all availability zones", bind: $rep, value: 4, min: 1, max: 12)
sld = Slider("Canary traffic percentage allocated to the experimental ring", bind: $pct, value: 25, min: 0, max: 100, step: 5, unit: "%")
```"#;

    for (size, tag) in [((1280.0, 800.0), "1280"), ((900.0, 560.0), "900")] {
        let rt = render(size, true, move |s| {
            scene("conversation", s);
            s.inspector.set_open(true);
            let v = s.view_mut().unwrap();
            v.conv.drain(1..);
            v.conv.push(loom_core::model::ConvEntry {
                n: 2, ts: 1000,
                body: loom_core::model::ConvBody::Coordinator { text: PROGRAM.into(), turn: 1, ui: Vec::new(), event: String::new() },
            });
        });
        let all = live(&rt);
        let card = keyed(&all, "entry:2:openui:0");
        let card_right = right(card.rect);
        let prefix = format!("{}/", card.path);
        let texts: Vec<_> = all.iter().filter(|e| e.path.starts_with(&prefix) && e.text.is_some()).collect();
        assert!(!texts.is_empty(), "{tag}: expected text nodes");
        for t in &texts {
            let ink_w = t.text_size.map_or(0.0, |sz| sz[0]);
            let ink_right = t.rect[0] + ink_w;
            assert!(
                ink_w <= t.rect[2] + 1.5 && right(t.rect) <= card_right + 1.0 && ink_right <= card_right + 1.5,
                "{tag}: text {:?} overflows box or card (ink_w={ink_w:.1}, box_w={:.1}, ink_right={ink_right:.1}, card_right={card_right:.1}, rect={:?})",
                t.text, t.rect[2], t.rect,
            );
        }
    }
}

/// Regression for sidebar project card & collapsed rail hover card status overflow: a long
/// `Waiting on you · answer "..."` line containing a 64-char SHA-256 hex token must truncate
/// cleanly with ellipsis inside its card bounds and never bleed across adjacent panes.
#[test]
fn sidebar_project_card_and_hover_card_truncate_long_waiting_status_without_overflow() {
    const SHA: &str = "a880bd5e5e05bcb136acaddcb2854e672a1cb4d2de7bfb3b71f11fd25f09b9cd";
    let question = format!(
        "Signed tag v0.13.0 is pushed and Loom-0.13.0.dmg is built (sha256: {SHA}). Approve running `gh release create v0.13.0` on github.com/derektraini/loom?"
    );
    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        // 1. Expanded sidebar project row with a single waiting thread (`Waiting on you · answer "..."`)
        //    at both default (248 pt) and minimum (180 pt) widths.
        for sb_w in [248.0_f32, 180.0] {
            let q1 = question.clone();
            let rt_exp = render((1280.0, 800.0), dark, move |s| {
                scene("queue-worst", s);
                s.sidebar_mode = loom_core::model::SidebarMode::Expanded;
                s.sidebar.set_width(sb_w);
                let slug = s.current.clone().unwrap();
                let v = s.views.get_mut(&slug).unwrap();
                v.threads.retain(|t| t.id == "t-0003");
                v.threads[0].title = "Publish Loom v0.13.0 via host shell (tag, DMG, GitHub Release, cask)".into();
                v.threads[0].state = loom_core::model::ThreadState::WaitingOnYou(loom_core::model::Wait::Asked { text: q1 });
            });
            let slug = rt_exp.state.current.clone().unwrap();
            let all = live(&rt_exp);
            let (sb, row, st) = (keyed(&all, "sidebar"), keyed(&all, &format!("project:{slug}")), keyed(&all, &format!("project:{slug}:status")));
            let (ink, room) = ink_and_room(&st);
            assert!(
                st.truncate && st.text_cut && ink <= room + 1.5 && right(st.rect) <= right(row.rect) + 0.5 && right(row.rect) <= right(sb.rect) + 0.5,
                "{mode} (sb={sb_w}) expanded sidebar status overflowed: ink={ink:.1}, room={room:.1}, st_right={:.1}, row_right={:.1}, sb_right={:.1}",
                right(st.rect), right(row.rect), right(sb.rect),
            );
            assert!(st.help.as_deref().is_some_and(|h| h.contains("Waiting on you") && h.contains(SHA)), "{mode} (sb={sb_w}) tooltip lost full text: {:?}", st.help);
        }

        // 2. Collapsed rail hover card (the exact surface from the bug report).
        let q2 = question.clone();
        let rt_col = render((1280.0, 800.0), dark, move |s| {
            scene("queue-worst", s);
            s.sidebar_mode = loom_core::model::SidebarMode::Collapsed;
            let slug = s.current.clone().unwrap();
            let v = s.views.get_mut(&slug).unwrap();
            let t = v.threads.iter_mut().find(|t| t.id == "t-0003").unwrap();
            t.title = "Publish Loom v0.13.0 via host shell (tag, DMG, GitHub Release, cask)".into();
            t.state = loom_core::model::ThreadState::WaitingOnYou(loom_core::model::Wait::Asked { text: q2 });
            s.sidebar_ui.rail_hover = Some(loom_app::state::RailHoverTarget::Project(slug));
        });
        let all = live(&rt_col);
        let (card, st) = (keyed(&all, "sidebar-rail-hover-card"), keyed(&all, "rail-hover-status-text"));
        let (ink, room) = ink_and_room(&st);
        assert!(card.rect[2] <= 261.0, "{mode} collapsed rail hover card grew past max_w(260): width={:.1}", card.rect[2]);
        assert!(
            st.truncate && st.text_cut && ink <= room + 1.5 && right(st.rect) <= right(card.rect) + 0.5,
            "{mode} collapsed rail hover card status overflowed: ink={ink:.1}, room={room:.1}, st_right={:.1}, card_right={:.1}",
            right(st.rect), right(card.rect),
        );
        for el in under(&all, &card).into_iter().filter(|e| e.text.is_some()) {
            let (ew, er) = ink_and_room(&el);
            assert!(ew <= er + 1.5 && right(el.rect) <= right(card.rect) + 0.5, "{mode} hover card text {:?} overflowed", el.text);
        }
    }
}

/// Regression for expanded sidebar secondary urgent counts (`Waiting on you · +1 failed · +1 ready`)
/// at minimum sidebar width (180 pt): stays inside row and sidebar bounds with full tooltip.
#[test]
fn sidebar_secondary_status_line_stays_inside_minimum_width_sidebar() {
    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        let rt = render((1280.0, 800.0), dark, |s| {
            scene("queue-worst", s);
            s.sidebar_mode = loom_core::model::SidebarMode::Expanded;
            s.sidebar.set_width(180.0);
        });
        let slug = rt.state.current.clone().unwrap();
        let all = live(&rt);
        let (sb, row) = (keyed(&all, "sidebar"), keyed(&all, &format!("project:{slug}")));
        let (st, sec) = (keyed(&all, &format!("project:{slug}:status")), keyed(&all, &format!("project:{slug}:secondary")));
        for el in [&st, &sec] {
            let (ink, room) = ink_and_room(el);
            assert!(
                ink <= room + 1.5 && right(el.rect) <= right(row.rect) + 0.5 && right(row.rect) <= right(sb.rect) + 0.5,
                "{mode} (sb=180 secondary) {:?} overflowed: ink={ink:.1}, room={room:.1}, el_right={:.1}, row_right={:.1}, sb_right={:.1}",
                el.key, right(el.rect), right(row.rect), right(sb.rect),
            );
        }
        assert!(st.help.as_deref().is_some_and(|h| h.contains("Waiting on you") && h.contains("+1 failed")), "{mode} secondary status tooltip: {:?}", st.help);
    }
}

/// Regression for Needs-you queue card overflow: a 64-char SHA-256 hex token or long unbroken URL
/// inside an `AskUserQuestion` or decision card must wrap strictly within the card border.
#[test]
fn needs_you_queue_cards_contain_long_unbroken_tokens() {
    const SHA: &str = "a880bd5e5e05bcb136acaddcb2854e672a1cb4d2de7bfb3b71f11fd25f09b9cd";
    const URL: &str = "https://github.com/derektraini/loom/releases/download/v0.13.0/Loom-0.13.0-universal.dmg";
    let ask_q = format!("Signed tag v0.13.0 is pushed and Loom-0.13.0.dmg is built (sha256: {SHA}). Approve running `gh release create v0.13.0` on {URL}?");
    let ask_detail = serde_json::json!([{
        "header": "Release", "question": ask_q,
        "options": [{"label": "Approve", "description": "Publish the release"}, {"label": "Cancel", "description": "Hold off"}]
    }]).to_string();

    for dark in [true, false] {
        let (mode, detail, dec_q) = (if dark { "dark" } else { "light" }, ask_detail.clone(), ask_q.clone());
        let rt = render((1280.0, 800.0), dark, move |s| {
            scene("queue-worst", s);
            let v = s.view_mut().unwrap();
            if let Some(loom_core::model::Item::Permission(it)) = v.transcripts.get_mut("t-0009").unwrap().iter_mut().map(|i| &mut i.body).find(|b| matches!(b, loom_core::model::Item::Permission(_))) {
                it.tool = "AskUserQuestion".into();
                it.detail = detail;
            }
            if let Some(loom_core::model::Item::Report(r)) = v.transcripts.get_mut("t-0003").unwrap().iter_mut().map(|i| &mut i.body).find(|b| matches!(b, loom_core::model::Item::Report(_))) {
                r.question = dec_q;
            }
        });
        let all = live(&rt);
        for card_key in ["needs-ask:t-0009", "needs-ask:t-0003"] {
            let card = keyed(&all, card_key);
            let card_right = right(card.rect);
            let texts: Vec<_> = under(&all, &card).into_iter().filter(|e| e.text.is_some()).collect();
            assert!(texts.iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(SHA))), "{mode} {card_key}: expected SHA-256 text inside card");
            for t in &texts {
                let (ink, room) = ink_and_room(t);
                let ink_right = t.rect[0] + t.inset[0] + ink;
                assert!(
                    ink <= room + 1.5 && right(t.rect) <= card_right + 0.5 && ink_right <= card_right + 1.5,
                    "{mode} {card_key}: text {:?} overflowed card (ink={ink:.1}, room={room:.1}, ink_right={ink_right:.1}, card_right={card_right:.1}, rect={:?})",
                    t.text, t.rect,
                );
            }
        }
    }
}

fn assert_card_text_contained(all: &[ElementInfo], card_key: &str, needle: &str, tag: &str) {
    let card = keyed(all, card_key);
    let card_right = right(card.rect);
    let texts: Vec<_> = under(all, &card).into_iter().filter(|e| e.text.is_some()).collect();
    assert!(texts.iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(needle))), "{tag} {card_key}: expected {needle:?} inside card");
    for t in &texts {
        let (ink, room) = ink_and_room(t);
        let ink_right = t.rect[0] + t.inset[0] + ink;
        assert!(
            ink <= room + 1.5 && right(t.rect) <= card_right + 0.5 && ink_right <= card_right + 1.5,
            "{tag} {card_key}: text {:?} overflowed card (ink={ink:.1}, room={room:.1}, ink_right={ink_right:.1}, card_right={card_right:.1}, rect={:?})",
            t.text, t.rect,
        );
    }
}

/// Regression covering every Needs-you card variant (`ask_card` permission details, `coord_ask_card`,
/// `safeguard_card`, `autopilot_card`, and `stalled_card` with `PlannedWaitOverran`) with long
/// unbroken tokens (64-char SHA-256 hex, long file path, long URL).
#[test]
fn all_needs_you_card_variants_wrap_long_unbroken_tokens_inside_card_bounds() {
    use loom_core::autopilot::AutopilotStage;
    use loom_core::checks::{Check, Status};
    use loom_core::model::{ConvBody, ConvEntry, ThreadState};
    use loom_core::stall::{Stall, StallKind};

    const SHA: &str = "a880bd5e5e05bcb136acaddcb2854e672a1cb4d2de7bfb3b71f11fd25f09b9cd";
    const PATH: &str = "/Users/you/Library/ApplicationSupport/Loom/worktrees/loom/t-0412-very-long-unbroken-worktree-path/crates/loom-app/src/view/queue.rs";
    const URL: &str = "https://github.example.com/example-org/loom/releases/download/v0.13.0/Loom-0.13.0-universal.dmg";

    let rt = render((1280.0, 1600.0), true, |s| {
        scene("queue-worst", s);
        let slug = s.current.clone().unwrap();
        if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) { p.autopilot = Some(true); }
        let v = s.views.get_mut(&slug).unwrap();
        if let Some(loom_core::model::Item::Permission(it)) = v.transcripts.get_mut("t-0009").unwrap().iter_mut().map(|i| &mut i.body).find(|b| matches!(b, loom_core::model::Item::Permission(_))) {
            it.tool = "Bash".into();
            it.detail = format!("shasum -a 256 {PATH} && echo {SHA}");
        }
        v.conv.push(ConvEntry {
            n: 999, ts: v.conv.last().map_or(1000, |e| e.ts + 1),
            body: ConvBody::RouteChoice { text: format!("Please verify artifact {URL} (sha256={SHA}) before publishing."), attachments: Vec::new(), route: None },
        });
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0004") {
            t.autopilot = Some(true);
            t.autopilot_state.stage = AutopilotStage::CircuitTripped;
            t.autopilot_state.reason = Some(format!("Verification failed on commit {SHA} at {PATH}"));
        }
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0005") {
            t.state = ThreadState::Working;
            v.stalls.insert("t-0005".into(), Stall { tid: "t-0005".into(), since: t.updated.saturating_sub(1800), kind: StallKind::PlannedWaitOverran { job: URL.into(), until: t.updated.saturating_sub(300) } });
        }
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0006") {
            t.state = ThreadState::Idle { why: "Done".into() };
            v.checks.insert("t-0006".into(), vec![Check { id: 1, text: format!("Verify {PATH} matches {SHA}"), why: Some("Release integrity".into()), status: Status::NeedsYou, updated: t.updated, ..Check::default() }]);
        }
    });
    let all = live(&rt);
    assert_card_text_contained(&all, "needs-ask:t-0009", PATH, "permission");
    assert_card_text_contained(&all, "needs-unrouted:0", URL, "coord_ask");
    assert_card_text_contained(&all, "needs-autopilot:t-0004", SHA, "autopilot");
    assert_card_text_contained(&all, "needs-stall:t-0005", URL, "stalled");
    assert_card_text_contained(&all, "needs-safeguard:t-0006", PATH, "safeguard");
}

fn sample_schedules_fixture() -> loom_core::schedule::ProjectSchedules {
    use loom_core::schedule::{ProjectSchedules, ScheduleOutcome, SchedulePauseReason, SchedulePreset, ScheduleScope, ScheduledJob};
    ProjectSchedules {
        month_key: "2026-12".into(),
        month_spend_usd: 0.42,
        jobs: vec![
            ScheduledJob {
                id: "sched-nightly".into(), name: "Nightly dependency audit".into(), prompt: "Audit dependencies".into(),
                preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research,
                last_outcome: Some(ScheduleOutcome::Clean { summary: "All clean".into(), spend_usd: 0.24, at: 1_800_000_000, thread_id: None }),
                ..ScheduledJob::default()
            },
            ScheduledJob {
                id: "sched-triage".into(), name: "Inbox & PR triage".into(), prompt: "Triage PRs".into(),
                preset: SchedulePreset::Weekdays { hour: 9, minute: 0 }, scope: ScheduleScope::Research,
                active_tid: Some("t-0001".into()), ..ScheduledJob::default()
            },
            ScheduledJob {
                id: "sched-sweep".into(), name: "Weekly dead-code sweep".into(), prompt: "Sweep dead code".into(),
                preset: SchedulePreset::Weekly { weekday: 1, hour: 8, minute: 0 }, scope: ScheduleScope::Worktree { repo: None },
                paused: true, pause_reason: Some(SchedulePauseReason::FailureBreaker { failures: 3, last_error: "cargo audit offline".into() }),
                consecutive_failures: 3, ..ScheduledJob::default()
            },
        ],
        ..ProjectSchedules::default()
    }
}

#[test]
fn overview_scheduled_tab_holds_640x560_geometry_with_zero_cls_in_dark_and_light() {
    use loom_app::state::{OverviewTab, ScheduleFormMode};
    for dark in [true, false] {
        let sched = sample_schedules_fixture();
        let mut rt = render((1280.0, 800.0), dark, move |s| {
            scene("overview-plan", s);
            if let Some(v) = s.view_mut() { v.schedules = sched; }
            s.open_overview(OverviewTab::Plan);
        });
        let base_rect = keyed(&live(&rt), "overview-dialog").rect;
        assert!((base_rect[2] - 640.0).abs() < 0.5 && (base_rect[3] - 560.0).abs() < 0.5, "dark={dark}: expected 640x560, got {base_rect:?}");

        type Step = (&'static str, fn(&mut UiState));
        let steps: [Step; 5] = [
            ("Files", |s| s.set_overview_tab(OverviewTab::Context)),
            ("Scheduled", |s| s.set_overview_tab(OverviewTab::Scheduled)),
            ("Scheduled+Form", |s| s.schedule_form.mode = ScheduleFormMode::Editing),
            ("Scheduled+Guardrails", |s| s.schedule_form.mode = ScheduleFormMode::Guardrails),
            ("Plan", |s| { s.schedule_form.mode = ScheduleFormMode::Closed; s.set_overview_tab(OverviewTab::Plan); }),
        ];
        for (label, step) in steps {
            rt.update(|s, _| step(s));
            for _ in 0..8 { rt.frame(1.0 / 60.0); }
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            let all = live(&rt);
            let dialog = keyed(&all, "overview-dialog");
            for i in 0..4 {
                assert!((dialog.rect[i] - base_rect[i]).abs() < 0.5, "dark={dark} step={label}: 0 px CLS violated: base={base_rect:?} now={:?}", dialog.rect);
            }
            if label == "Scheduled+Form" {
                assert!(all.iter().any(|e| e.key.as_deref() == Some("sched-form-preset-0")), "dark={dark}: first 3 presets mounted");
                assert!(all.iter().any(|e| e.key.as_deref() == Some("sched-form-preset-1")), "dark={dark}: last 3 presets (Weekly/Every 4h/Hourly) mounted");
            }
            if label.starts_with("Scheduled") {
                assert!(all.iter().any(|e| e.key.as_deref() == Some("sched-tab")));
                assert!(all.iter().any(|e| e.key.as_deref() == Some("sched-edit:sched-nightly")), "dark={dark}: Edit button mounted");
                for child in under(&all, &dialog).into_iter().filter(|c| c.rect[2] > 0.0) {
                    assert!(child.rect[0] + child.rect[2] <= dialog.rect[0] + dialog.rect[2] + 0.5, "dark={dark} step={label}: child {:?} overflowed", child.key);
                }
            }
        }
    }
}
