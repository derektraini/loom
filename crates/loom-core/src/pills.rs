//! Status pills and lead labels: `[[Word]]` and `**Finding:**` in agent prose. One table says
//! which words are pills and which group colours each; another says which bold lead labels take
//! an icon. The coordinator prompt and the worker brief document them from the same tables, and
//! the app draws them from these tables too. A token whose word is unknown, or that sits in
//! inline code or a fenced code block, is plain text.

use std::ops::Range;

/// How a pill is coloured: by what it says about the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillTone {
    /// Something is wrong.
    Error,
    /// Look here.
    Warning,
    /// Settled.
    Success,
    /// A consequence: money, deletion, no way back.
    Danger,
    /// The kind of work a reply does.
    Kind,
    /// Who owns what a change touches.
    Ownership,
    /// Context for a claim: inferred, new, changed, optional.
    Context,
}

impl PillTone {
    /// The group's name and what it means, as the prompts say it.
    pub const fn meaning(self) -> (&'static str, &'static str) {
        match self {
            PillTone::Error => ("Error", "something is wrong"),
            PillTone::Warning => ("Warning", "look here"),
            PillTone::Success => ("Success", "settled"),
            PillTone::Danger => ("Danger", "a consequence the user must accept"),
            PillTone::Kind => ("Kind of work", "what this reply does"),
            PillTone::Ownership => ("Ownership", "who owns what it touches"),
            PillTone::Context => ("Context", "how sure or how new a claim is"),
        }
    }
}

/// Every group, in the order the prompts list them.
pub const TONES: [PillTone; 7] = [PillTone::Error, PillTone::Warning, PillTone::Success, PillTone::Danger, PillTone::Kind, PillTone::Ownership, PillTone::Context];

/// The canonical pills: label and tone. The only place a pill word is defined.
pub const PILLS: &[(&str, PillTone)] = &[
    ("Blocked", PillTone::Error),
    ("Failed", PillTone::Error),
    ("Broken", PillTone::Error),
    ("Unsafe", PillTone::Error),
    ("Rejected", PillTone::Error),
    ("Down", PillTone::Error),
    ("Needs you", PillTone::Warning),
    ("Decision", PillTone::Warning),
    ("Unverified", PillTone::Warning),
    ("In progress", PillTone::Warning),
    ("Partial", PillTone::Warning),
    ("Skipped", PillTone::Warning),
    ("Pending", PillTone::Warning),
    ("At risk", PillTone::Warning),
    ("Review", PillTone::Warning),
    ("Todo", PillTone::Warning),
    ("Stale", PillTone::Warning),
    ("Draft", PillTone::Warning),
    ("Done", PillTone::Success),
    ("Passed", PillTone::Success),
    ("Fixed", PillTone::Success),
    ("Verified", PillTone::Success),
    ("Recommended", PillTone::Success),
    ("Observed", PillTone::Success),
    ("Live", PillTone::Success),
    ("Keep", PillTone::Success),
    ("Ready", PillTone::Success),
    ("Merged", PillTone::Success),
    ("Safe", PillTone::Success),
    ("Shipped", PillTone::Success),
    ("Approved", PillTone::Success),
    ("Healthy", PillTone::Success),
    ("Destructive", PillTone::Danger),
    ("Irreversible", PillTone::Danger),
    ("Costs money", PillTone::Danger),
    ("Brainstorm", PillTone::Kind),
    ("Investigate", PillTone::Kind),
    ("Preview", PillTone::Kind),
    ("Implement", PillTone::Kind),
    ("Qualify", PillTone::Kind),
    ("Owned", PillTone::Ownership),
    ("Shared", PillTone::Ownership),
    ("Foreign", PillTone::Ownership),
    ("Inferred", PillTone::Context),
    ("New", PillTone::Context),
    ("Changed", PillTone::Context),
    ("Optional", PillTone::Context),
];

/// Lowercase synonym to canonical label.
const SYNONYMS: &[(&str, &str)] = &[
    ("ok", "Passed"),
    ("pass", "Passed"),
    ("green", "Passed"),
    ("success", "Passed"),
    ("complete", "Done"),
    ("completed", "Done"),
    ("finished", "Done"),
    ("resolved", "Fixed"),
    ("confirmed", "Verified"),
    ("wip", "In progress"),
    ("running", "In progress"),
    ("working", "In progress"),
    ("error", "Failed"),
    ("fail", "Failed"),
    ("failing", "Failed"),
    ("red", "Failed"),
    ("bug", "Broken"),
    ("stuck", "Blocked"),
    ("risky", "Destructive"),
    ("dangerous", "Destructive"),
    ("permanent", "Irreversible"),
    ("paid", "Costs money"),
    ("needs input", "Needs you"),
    ("needs-you", "Needs you"),
    ("waiting", "Needs you"),
    ("action needed", "Needs you"),
    ("needs review", "Review"),
    ("untested", "Unverified"),
    ("unconfirmed", "Unverified"),
    ("choice", "Decision"),
    ("suggested", "Recommended"),
];

/// Bold lead labels that take an icon: at the start of a line or list item (`**Finding:**`), or
/// as a `##` heading (`## Plan`).
pub const LEAD_LABELS: &[&str] = &[
    "Finding", "Result", "Status", "Evidence", "Cause", "Effect", "Fix", "Risk", "Limits", "Cost", "Decision", "Options", "Plan", "Next", "Why", "How", "Rule", "Example", "Checked", "Verdict", "Rollback", "Undo", "Review", "Scoreboard",
];

/// Bold action lead-ins that take an icon anywhere in a line, colon required (`**Check:**`), so
/// the action after a pill is easy to find.
pub const ACTIONS: &[&str] = &["Check", "Do", "Next", "Unblock", "Left", "Run", "Guard", "Undo", "See"];

/// A pill's longest label, detail included; a longer token stays as typed.
pub const MAX_LABEL: usize = 32;

/// The canonical label and tone for `word`: a canonical label or a synonym, case-insensitive,
/// surrounding space ignored. `None` for anything else.
pub fn lookup(word: &str) -> Option<(&'static str, PillTone)> {
    let w = word.trim();
    if w.is_empty() {
        return None;
    }
    if let Some(p) = PILLS.iter().find(|(l, _)| l.eq_ignore_ascii_case(w)) {
        return Some(*p);
    }
    let (_, canon) = SYNONYMS.iter().find(|(s, _)| s.eq_ignore_ascii_case(w))?;
    PILLS.iter().find(|(l, _)| l == canon).copied()
}

/// [`lookup`] that also takes a detail after a known word: `Passed 12/12`, `Failed: 3 tests`,
/// `In progress 40%`. Gives the canonical label, its tone, and the detail as written (with its
/// separator, so `": 3 tests"`), the longest known word winning.
pub fn lookup_with_detail(inner: &str) -> Option<(&'static str, PillTone, &str)> {
    let w = inner.trim();
    if w.chars().count() > MAX_LABEL {
        return None;
    }
    if let Some((label, tone)) = lookup(w) {
        return Some((label, tone, ""));
    }
    let words = PILLS.iter().map(|(l, _)| *l).chain(SYNONYMS.iter().map(|(s, _)| *s));
    let best = words
        .filter(|word| w.len() > word.len() && w.is_char_boundary(word.len()) && w[..word.len()].eq_ignore_ascii_case(word) && matches!(w.as_bytes()[word.len()], b' ' | b':'))
        .max_by_key(|word| word.len())?;
    let (label, tone) = lookup(best)?;
    let detail = &w[best.len()..];
    (!detail.trim_start_matches([':', ' ']).is_empty()).then_some((label, tone, detail))
}

/// One pill token found in prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pill {
    /// Byte range of the whole `[[...]]` token.
    pub range: Range<usize>,
    pub label: &'static str,
    pub tone: PillTone,
    /// What follows the word, as written (`" 12/12"`, `": 3 tests"`), or empty.
    pub detail: String,
}

fn check_fence_line(src: &str, b: &[u8], i: usize, fence: &mut Option<(u8, usize)>) -> Option<usize> {
    let mut j = i;
    while j < b.len() && j - i < 4 && b[j] == b' ' {
        j += 1;
    }
    if j - i >= 4 || j >= b.len() || (b[j] != b'`' && b[j] != b'~') {
        return None;
    }
    let ch = b[j];
    let mut n = 0;
    while j + n < b.len() && b[j + n] == ch {
        n += 1;
    }
    let eol = src[j + n..].find('\n').map_or(b.len(), |p| j + n + p);
    match *fence {
        None if n >= 3 && !(ch == b'`' && src[j + n..eol].contains('`')) => {
            *fence = Some((ch, n));
            Some(eol)
        }
        Some((c, m)) if c == ch && n >= m && src[j + n..eol].trim().is_empty() => {
            *fence = None;
            Some(eol)
        }
        _ => None,
    }
}

fn skip_inline_code(b: &[u8], i: usize) -> usize {
    let mut n = 0;
    while i + n < b.len() && b[i + n] == b'`' {
        n += 1;
    }
    let mut k = i + n;
    while k < b.len() {
        if b[k] == b'`' {
            let mut m = 0;
            while k + m < b.len() && b[k + m] == b'`' {
                m += 1;
            }
            if m == n {
                return k + m;
            }
            k += m;
        } else {
            k += 1;
        }
    }
    i + n
}

/// Every known `[[Word]]` token in `src`, in order, skipping inline code and fenced code blocks.
pub fn find(src: &str) -> Vec<Pill> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    let mut fence: Option<(u8, usize)> = None;
    while i < b.len() {
        if line_start
            && let Some(eol) = check_fence_line(src, b, i, &mut fence)
        {
            i = eol;
            line_start = false;
            continue;
        }
        let c = b[i];
        line_start = c == b'\n';
        if fence.is_some() {
            i += 1;
            continue;
        }
        if c == b'`' {
            i = skip_inline_code(b, i);
            continue;
        }
        if c == b'[' && b.get(i + 1) == Some(&b'[') {
            let rest = &src[i + 2..];
            if let Some(end) = rest.find("]]") {
                let inner = &rest[..end];
                if !inner.contains(['[', ']', '\n', '`'])
                    && let Some((label, tone, detail)) = lookup_with_detail(inner)
                {
                    let stop = i + 2 + end + 2;
                    out.push(Pill { range: i..stop, label, tone, detail: detail.to_owned() });
                    i = stop;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// How agents should write pills and labels: the reply-style section of the worker brief, built
/// from [`PILLS`], [`LEAD_LABELS`] and [`ACTIONS`] so the rules and the drawing never disagree.
pub fn reply_style() -> String {
    let mut out = String::from("Your prose is drawn with status pills and labelled lines, so the user can scan it.\n\n");
    out.push_str("- Pills: write [[Word]] beside the thing it describes. The word picks the colour and icon:\n");
    for tone in TONES {
        let (name, means) = tone.meaning();
        let words: Vec<String> = PILLS.iter().filter(|(_, t)| *t == tone).map(|(l, _)| format!("[[{l}]]")).collect();
        out.push_str(&format!("  - {name} ({means}): {}\n", words.join(", ")));
    }
    out.push_str("- A pill may carry a short detail after its word: [[Passed 12/12]], [[Failed: 3 tests]], [[In progress 40%]]. Use only these words, and never inside code.\n");
    out.push_str("- Every failure, every ask and every claim you did not check gets its pill. Follow an attention pill with the action it calls for (for example the fastest check after [[Unverified]]).\n");
    out.push_str(&format!("- Lead labels: start a line or list item with a bold label to give it an icon: {}. A `##` heading with one of these words takes the icon too.\n", LEAD_LABELS.iter().map(|l| format!("**{l}:**")).collect::<Vec<_>>().join(", ")));
    out.push_str(&format!("- Actions: put a bold action lead-in before the step it names, anywhere in a line, colon required: {}.\n", ACTIONS.iter().map(|l| format!("**{l}:**")).collect::<Vec<_>>().join(", ")));
    out.push_str("- Marks: write \u{2713} for a check that passed, \u{2717} for one that failed, and \u{2192} between steps of a sequence. Write labels as plain words; the app adds the icons.\n");
    out.push_str(&format!("- {SHELL_BLOCK_RULE}\n"));
    out
}

/// How agents hand the user a shell command, so the app can offer Run and Copy on it.
/// Shared by the thread brief (through [`reply_style`]) and the coordinator `SYSTEM` prompt.
pub const SHELL_BLOCK_RULE: &str = "When the user should run a shell command, put it in its own ```sh block, one task per block, and say which folder it runs in if it is not the project repo or your worktree.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_labels_and_tones() {
        for (label, tone) in PILLS {
            assert_eq!(lookup(label), Some((*label, *tone)));
        }
        assert_eq!(lookup("Blocked"), Some(("Blocked", PillTone::Error)));
        assert_eq!(lookup("Needs you"), Some(("Needs you", PillTone::Warning)));
        assert_eq!(lookup("Recommended"), Some(("Recommended", PillTone::Success)));
        assert_eq!(lookup("Costs money"), Some(("Costs money", PillTone::Danger)));
    }

    #[test]
    fn synonyms_map_to_canonical_labels() {
        for (s, want) in [("ok", "Passed"), ("pass", "Passed"), ("green", "Passed"), ("wip", "In progress"), ("running", "In progress"), ("broken", "Broken"), ("error", "Failed"), ("risky", "Destructive"), ("dangerous", "Destructive"), ("needs input", "Needs you"), ("waiting", "Needs you")] {
            assert_eq!(lookup(s).map(|p| p.0), Some(want), "{s}");
        }
        for (s, _) in SYNONYMS {
            assert!(lookup(s).is_some(), "synonym {s} has no canonical label");
        }
    }

    #[test]
    fn lookup_ignores_case_and_edge_space() {
        assert_eq!(lookup("PASSED"), lookup("passed"));
        assert_eq!(lookup("  needs YOU "), Some(("Needs you", PillTone::Warning)));
        assert_eq!(lookup("WIP").map(|p| p.0), Some("In progress"));
    }

    #[test]
    fn unknown_words_are_not_pills() {
        assert_eq!(lookup("Banana"), None);
        assert_eq!(lookup(""), None);
        assert_eq!(lookup("  "), None);
        assert!(find("see [[Banana]] and [[]] and [[ ]]").is_empty());
    }

    #[test]
    fn finds_tokens_with_ranges() {
        let src = "Build [[Passed]], tests [[wip]], deploy [[Costs money]].";
        let p = find(src);
        assert_eq!(p.len(), 3);
        assert_eq!(&src[p[0].range.clone()], "[[Passed]]");
        assert_eq!((p[0].label, p[0].tone), ("Passed", PillTone::Success));
        assert_eq!(&src[p[1].range.clone()], "[[wip]]");
        assert_eq!((p[1].label, p[1].tone), ("In progress", PillTone::Warning));
        assert_eq!((p[2].label, p[2].tone), ("Costs money", PillTone::Danger));
    }

    #[test]
    fn inline_code_is_skipped() {
        assert!(find("use `[[Passed]]` literally").is_empty());
        assert!(find("use ``a [[Done]] b`` literally").is_empty());
        let p = find("`x` then [[Done]]");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].label, "Done");
        // An unclosed tick is literal text.
        assert_eq!(find("a ` b [[Done]]").len(), 1);
    }

    #[test]
    fn fenced_code_is_skipped() {
        let src = "[[Done]]\n```\n[[Failed]]\n```\n[[Blocked]]\n~~~md\n[[Fixed]]\n~~~\n";
        let labels: Vec<_> = find(src).iter().map(|p| p.label).collect();
        assert_eq!(labels, ["Done", "Blocked"]);
    }

    #[test]
    fn malformed_tokens_are_left_alone() {
        assert!(find("[Done] and [[Done] and [[Done").is_empty());
        assert!(find("[[Do\nne]]").is_empty());
        assert_eq!(find("[[[Done]]]").len(), 1);
    }

    #[test]
    fn a_known_word_may_carry_a_detail() {
        assert_eq!(lookup_with_detail("Passed 12/12"), Some(("Passed", PillTone::Success, " 12/12")));
        assert_eq!(lookup_with_detail("Failed: 3 tests"), Some(("Failed", PillTone::Error, ": 3 tests")));
        // The longest known word wins: "In progress", not a shorter word.
        assert_eq!(lookup_with_detail("in progress 40%"), Some(("In progress", PillTone::Warning, " 40%")));
        // A synonym with a detail displays as its canonical word.
        assert_eq!(lookup_with_detail("completed 6").map(|p| (p.0, p.2)), Some(("Done", " 6")));
        // A word glued to more letters, a bare separator, or a label over 32 characters is not a pill.
        for bad in ["Donezo", "Done:", "Done ", "Passed and then some more words past the limit"] {
            assert_eq!(lookup_with_detail(bad).filter(|p| !p.2.is_empty()), None, "{bad}");
        }
        let p = find("tests [[Passed 212/212]] then [[Failed: migration]]");
        assert_eq!(p.iter().map(|p| (p.label, p.detail.as_str())).collect::<Vec<_>>(), [("Passed", " 212/212"), ("Failed", ": migration")]);
    }

    #[test]
    fn every_group_has_words_and_the_reply_style_names_them_all() {
        for tone in TONES {
            assert!(PILLS.iter().any(|(_, t)| *t == tone), "{tone:?} has no word");
        }
        assert_eq!(lookup("Brainstorm"), Some(("Brainstorm", PillTone::Kind)));
        assert_eq!(lookup("shared"), Some(("Shared", PillTone::Ownership)));
        assert_eq!(lookup("Inferred"), Some(("Inferred", PillTone::Context)));
        assert_eq!(lookup("pending"), Some(("Pending", PillTone::Warning)));
        let style = reply_style();
        for (label, _) in PILLS {
            assert!(style.contains(&format!("[[{label}]]")), "reply style misses {label}");
        }
        for l in LEAD_LABELS.iter().chain(ACTIONS) {
            assert!(style.contains(&format!("**{l}:**")), "reply style misses {l}");
        }
    }
}
