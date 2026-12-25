//! Full-text message search across a project's local JSONL transcripts, bounded Damerau-Levenshtein
//! typo matching, and 14-day half-life frecency tiebreaks for the `⌘K` command palette.

use crate::files::{fold, snippet, strip_markdown_plain, word_boundary_window};
use crate::model::{ConvBody, ConvEntry, Delivery, Item, TranscriptItem, with_card_text};
use crate::store::{Line, Store};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Minimum query length (in Unicode scalar values) for 1-typo tolerance.
pub const TYPO_MIN_LEN: usize = 5;
/// Minimum query length (in Unicode scalar values) for 2-typo tolerance.
pub const TYPO2_MIN_LEN: usize = 8;
/// Score penalty per typo edit.
pub const TYPO_COST: i64 = 60;

/// Frecency half-life: 14 days in seconds (`1_209_600.0`).
pub const HALF_LIFE_SECS: f64 = 14.0 * 86_400.0;
/// Ignore repeat picks of the same palette key within 30 seconds.
pub const DEBOUNCE_SECS: i64 = 30;
/// Prune entries whose decayed score falls below this threshold.
pub const PRUNE_THRESHOLD: f64 = 0.05;
/// Hard cap on stored frecency keys.
pub const MAX_FRECENCY_ENTRIES: usize = 500;
/// Maximum frecency boost added inside a tier (never crosses a 5,000+ tier gap).
pub const MAX_FRECENCY_BOOST: f64 = 40.0;

/// One persisted frecency record for a stable palette key (`"cmd:..."`, `"project:..."`, `"thread:..."`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub score: f64,
    pub last_ts: i64,
}

/// 14-day half-life frecency table used as a gentle in-tier tiebreak (`0..=40`) in `⌘K`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrecencyTable {
    #[serde(default)]
    pub entries: BTreeMap<String, FrecencyEntry>,
}

impl FrecencyTable {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn decayed(entry: &FrecencyEntry, now: i64) -> f64 {
        if !entry.score.is_finite() || entry.score <= 0.0 {
            return 0.0;
        }
        let elapsed = (now.saturating_sub(entry.last_ts)).max(0) as f64;
        entry.score * 0.5_f64.powf(elapsed / HALF_LIFE_SECS)
    }

    /// Record a pick of `key` at Unix timestamp `now`. Returns `false` when debounced (same key
    /// picked again within [`DEBOUNCE_SECS`]).
    pub fn record(&mut self, key: &str, now: i64) -> bool {
        if let Some(prev) = self.entries.get(key)
            && now >= prev.last_ts
            && now.saturating_sub(prev.last_ts) < DEBOUNCE_SECS
        {
            return false;
        }
        let s_now = self.entries.get(key).map_or(0.0, |e| Self::decayed(e, now));
        self.entries.insert(key.to_owned(), FrecencyEntry { score: s_now + 1.0, last_ts: now });
        self.prune(now);
        true
    }

    /// In-tier boost in `0..=40` for `key` at Unix timestamp `now`.
    pub fn boost(&self, key: &str, now: i64) -> i64 {
        let Some(entry) = self.entries.get(key) else { return 0 };
        let s_now = Self::decayed(entry, now);
        if s_now <= 0.0 {
            return 0;
        }
        ((12.0 * (1.0 + s_now).ln()).min(MAX_FRECENCY_BOOST)).round() as i64
    }

    /// Drop entries decayed below [`PRUNE_THRESHOLD`] and cap the table at [`MAX_FRECENCY_ENTRIES`].
    pub fn prune(&mut self, now: i64) {
        self.entries.retain(|_, e| Self::decayed(e, now) >= PRUNE_THRESHOLD);
        if self.entries.len() > MAX_FRECENCY_ENTRIES {
            let mut ranked: Vec<(String, f64, i64)> = self
                .entries
                .iter()
                .map(|(k, e)| (k.clone(), Self::decayed(e, now), e.last_ts))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
            ranked.truncate(MAX_FRECENCY_ENTRIES);
            let keep: std::collections::HashSet<String> = ranked.into_iter().map(|(k, _, _)| k).collect();
            self.entries.retain(|k, _| keep.contains(k));
        }
    }
}

/// Bounded Damerau-Levenshtein (OSA) typo matcher with first-letter anchored at start or word
/// boundary (`/` `_` `-` `.`, whitespace, or punctuation).
///
/// - Query `< 5` chars: 0 typos (`None`).
/// - Query `5..=7` chars: max 1 typo.
/// - Query `>= 8` chars: max 2 typos.
///
/// Returns `(edits, score)` where fewer edits and shorter targets score higher.
pub fn fuzzy_typo(query: &str, text: &str) -> Option<(u8, i64)> {
    fuzzy_typo_with_pos(query, text).map(|(edits, sc, _)| (edits, sc))
}

struct DamerauBufs {
    prev2: Vec<u8>,
    prev1: Vec<u8>,
    curr: Vec<u8>,
}

fn damerau_window_best(
    q: &[char],
    t: &[char],
    start: usize,
    win_len: usize,
    max_edits: u8,
    bufs: &mut DamerauBufs,
) -> Option<(u8, bool)> {
    let qlen = q.len();
    let cap = max_edits + 1;
    let b = &t[start..start + win_len];
    for (j, slot) in bufs.prev1.iter_mut().enumerate().take(win_len + 1) {
        *slot = (j as u8).min(cap);
    }
    for i in 1..=qlen {
        bufs.curr[0] = (i as u8).min(cap);
        let mut row_min = bufs.curr[0];
        let j_lo = i.saturating_sub(usize::from(max_edits)).max(1);
        let j_hi = (i + usize::from(max_edits)).min(win_len);
        if j_lo > 1 {
            bufs.curr[j_lo - 1] = cap;
        }
        for j in j_lo..=j_hi {
            let cost = u8::from(q[i - 1] != b[j - 1]);
            let mut d = (bufs.prev1[j] + 1).min(bufs.curr[j - 1] + 1).min(bufs.prev1[j - 1] + cost);
            if i > 1 && j > 1 && q[i - 1] == b[j - 2] && q[i - 2] == b[j - 1] {
                d = d.min(bufs.prev2[j - 2] + 1);
            }
            let d = d.min(cap);
            bufs.curr[j] = d;
            row_min = row_min.min(d);
        }
        if j_hi < win_len {
            bufs.curr[j_hi + 1] = cap;
        }
        if row_min > max_edits {
            return None;
        }
        std::mem::swap(&mut bufs.prev2, &mut bufs.prev1);
        std::mem::swap(&mut bufs.prev1, &mut bufs.curr);
    }
    let j_min = qlen.saturating_sub(usize::from(max_edits));
    let mut best_j: Option<(u8, bool)> = None;
    for j in j_min..=win_len {
        let edits = bufs.prev1[j];
        if edits <= max_edits {
            let end_ok = start + j == t.len() || !t[start + j].is_alphanumeric();
            if best_j.is_none_or(|(be, bok)| edits < be || (edits == be && end_ok && !bok)) {
                best_j = Some((edits, end_ok));
            }
        }
    }
    best_j
}

fn fuzzy_typo_with_pos(query: &str, text: &str) -> Option<(u8, i64, usize)> {
    TypoMatcher::new(query)?.find(text)
}

/// One typo query with its working buffers, so matching many texts allocates once.
struct TypoMatcher {
    q: Vec<char>,
    max_edits: u8,
    t: Vec<char>,
    bufs: DamerauBufs,
}

impl TypoMatcher {
    /// `None` when `query` is too short for typo tolerance.
    fn new(query: &str) -> Option<Self> {
        let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
        if q.len() < TYPO_MIN_LEN {
            return None;
        }
        let max_edits: u8 = if q.len() >= TYPO2_MIN_LEN { 2 } else { 1 };
        let row = vec![0u8; q.len() + usize::from(max_edits) + 1];
        let bufs = DamerauBufs { prev2: row.clone(), prev1: row.clone(), curr: row };
        Some(Self { q, max_edits, t: Vec::new(), bufs })
    }

    /// The best `(edits, score, char position)` in `text`.
    fn find(&mut self, text: &str) -> Option<(u8, i64, usize)> {
        let Self { q, max_edits, t, bufs } = self;
        let (qlen, max_edits) = (q.len(), *max_edits);
        t.clear();
        t.extend(text.chars().flat_map(char::to_lowercase));
        let max_edits_usize = usize::from(max_edits);
        if t.len() + max_edits_usize < qlen {
            return None;
        }
        let first = q[0];
        let mut best: Option<(u8, i64, usize)> = None;
        let max_win = qlen + max_edits_usize;

        for start in 0..t.len() {
            if t[start] != first || (start > 0 && t[start - 1].is_alphanumeric()) {
                continue;
            }
            let win_len = max_win.min(t.len() - start);
            if win_len + max_edits_usize < qlen {
                break;
            }
            if let Some((edits, end_ok)) = damerau_window_best(q, t, start, win_len, max_edits, bufs) {
                let sc = (qlen as i64) * 10 - i64::from(edits) * TYPO_COST
                    + if start == 0 { 15 } else { 10 }
                    + if end_ok { 10 } else { 0 }
                    - (t.len() as i64) / 4;
                if best.is_none_or(|(be, bsc, _)| edits < be || (edits == be && sc > bsc)) {
                    best = Some((edits, sc, start));
                }
            }
        }
        best
    }
}

/// Where a searched message came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum SearchSource {
    Coordinator,
    Thread { tid: String, title: String },
}

/// Who wrote a searched message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SearchSpeaker {
    User,
    Coordinator,
    Assistant,
    System,
}

impl SearchSpeaker {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "You",
            Self::Coordinator => "Coordinator",
            Self::Assistant => "Thread",
            Self::System => "System",
        }
    }
}

/// One full-text match across Coordinator conversation or thread transcripts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    pub source: SearchSource,
    pub entry_n: u64,
    pub ts: i64,
    pub speaker: SearchSpeaker,
    pub snippet: String,
    pub tier: i32,
}

/// Ranked message search results plus an optional quiet fallback note.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub fallback_note: Option<String>,
}

fn join_non_empty<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for p in parts {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(p);
    }
    out
}

fn extract_conv(entry: &ConvEntry) -> Option<(SearchSpeaker, Cow<'_, str>)> {
    let res = match &entry.body {
        ConvBody::User { text, .. } => (SearchSpeaker::User, Cow::Borrowed(text.as_str())),
        ConvBody::Coordinator { text, ui, .. } => (SearchSpeaker::Coordinator, with_card_text(text, ui)),
        ConvBody::System { text, .. } => (SearchSpeaker::System, Cow::Borrowed(text.as_str())),
        ConvBody::Proposal { text, .. } => (SearchSpeaker::Coordinator, Cow::Borrowed(text.as_str())),
        ConvBody::RoutingProposal { text, evidence, rule_line, .. } => {
            (SearchSpeaker::Coordinator, Cow::Owned(join_non_empty([text.as_str(), evidence.as_str(), rule_line.as_str()])))
        }
        ConvBody::DecisionReceipt { text, asked, .. } => {
            (SearchSpeaker::User, Cow::Owned(join_non_empty([asked.as_str(), text.as_str()])))
        }
        ConvBody::Suggestions(c) | ConvBody::SafeguardsReceipt(c) | ConvBody::CheckSuggestions(c) => {
            let mut parts: Vec<&str> = Vec::with_capacity(1 + c.items.len());
            parts.push(c.text.as_str());
            for item in &c.items {
                parts.push(item.title.as_str());
            }
            (SearchSpeaker::Coordinator, Cow::Owned(join_non_empty(parts)))
        }
        ConvBody::RouteChoice { text, .. } => (SearchSpeaker::User, Cow::Borrowed(text.as_str())),
        ConvBody::Outcome(_)
        | ConvBody::ThreadCard { .. }
        | ConvBody::RemoteOp { .. }
        | ConvBody::ProjectQuery { .. }
        | ConvBody::Local { .. }
        | ConvBody::Unknown(_) => return None,
    };
    (!res.1.trim().is_empty()).then_some(res)
}

fn extract_item(item: &TranscriptItem) -> Option<(SearchSpeaker, Cow<'_, str>)> {
    let res = match &item.body {
        Item::User { text, status, .. } => {
            if matches!(status, Delivery::Queued | Delivery::Removed) {
                return None;
            }
            (SearchSpeaker::User, Cow::Borrowed(text.as_str()))
        }
        Item::Assistant { text } => (SearchSpeaker::Assistant, Cow::Borrowed(text.as_str())),
        Item::Report(r) => {
            let base = with_card_text(&r.text, &r.ui);
            let combined = if r.question.trim().is_empty() || base.contains(r.question.trim()) {
                base
            } else {
                Cow::Owned(join_non_empty([base.as_ref(), r.question.as_str()]))
            };
            (SearchSpeaker::Assistant, combined)
        }
        Item::System { text, .. } => (SearchSpeaker::System, Cow::Borrowed(text.as_str())),
        Item::Handoff { text, detail, .. } => {
            (SearchSpeaker::System, Cow::Owned(join_non_empty([detail.as_str(), text.as_str()])))
        }
        Item::Permission(p) => {
            (SearchSpeaker::System, Cow::Owned(join_non_empty([p.detail.as_str(), p.text.as_str()])))
        }
        Item::Tool(_) | Item::Local { .. } | Item::Unknown(_) => return None,
    };
    (!res.1.trim().is_empty()).then_some(res)
}

/// Resolve `@t-NNNN` mentions (and standalone `t-NNNN` tokens) via `title_of` into thread titles
/// so plain-text snippets and cards never leak raw internal thread IDs (F13).
pub fn resolve_thread_titles<'a>(text: &str, title_of: impl Fn(&str) -> Option<&'a str>) -> String {
    if !text.contains("t-") { return text.to_owned(); }
    let bytes = text.as_bytes();
    let (mut out, mut at, mut from) = (String::with_capacity(text.len()), 0, 0);
    while let Some(rel) = text[from..].find("t-") {
        let p = from + rel;
        let has_at = p > 0 && bytes[p - 1] == b'@';
        let start = if has_at { p - 1 } else { p };
        let lead_ok = text[..start].chars().next_back().is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-' && c != '/');
        let digits = bytes[p + 2..].iter().take_while(|b| b.is_ascii_digit()).count();
        let end = p + 2 + digits;
        let trail_ok = text[end..].chars().next().is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-');
        if lead_ok && digits >= 1 && (has_at || digits >= 3) && trail_ok
            && let Some(title) = title_of(&text[p..end]).map(str::trim).filter(|t| !t.is_empty())
        {
            out.push_str(&text[at..start]);
            out.push_str(title);
            at = end;
            from = end;
            continue;
        }
        from = p + 2;
    }
    if at == 0 { return text.to_owned(); }
    out.push_str(&text[at..]);
    out
}

fn match_snippet(text: &str, folded_word: &str, titles: &HashMap<&str, &str>) -> String {
    let hit_line = text.lines().find(|l| fold(l).contains(folded_word)).unwrap_or(text);
    let clean = strip_markdown_plain(&resolve_thread_titles(hit_line, |id| titles.get(id).copied()));
    snippet(&clean, folded_word)
}

fn typo_snippet(text: &str, word: &str, titles: &HashMap<&str, &str>) -> String {
    let clean = strip_markdown_plain(&resolve_thread_titles(text, |id| titles.get(id).copied()));
    let chars: Vec<char> = clean.chars().collect();
    let pos = fuzzy_typo_with_pos(word, &fold(&clean)).map_or(0, |(_, _, p)| p);
    word_boundary_window(&chars, pos, 40, 80)
}

#[inline]
fn contains_ascii_ci(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if hay.len() < needle.len() {
        return false;
    }
    let first_lo = needle[0].to_ascii_lowercase();
    let first_hi = first_lo.to_ascii_uppercase();
    let last_start = hay.len() - needle.len();
    for i in 0..=last_start {
        let b = hay[i];
        if (b == first_lo || b == first_hi)
            && hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            return true;
        }
    }
    false
}

fn raw_line_could_match(line: &str, words: &[String]) -> bool {
    if !line.is_ascii() || line.contains("\\u") {
        return true;
    }
    let bytes = line.as_bytes();
    words.iter().all(|w| {
        !w.bytes().all(|b| b.is_ascii_alphanumeric()) || contains_ascii_ci(bytes, w.as_bytes())
    })
}

/// Whether a trimmed transcript line is a tool row, which never gives a hit, judged without parsing
/// it: the line starts as Loom writes rows (`{"n":1,"ts":2,"kind":"tool"`) and holds no second
/// `kind` key, which would win over the first. Such a key shows as `"kind"` (inside a JSON string
/// its closing quote is escaped) or spells one of its letters as `\u006x`. `false` means unsure.
fn is_tool_row(line: &str) -> bool {
    fn after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
        line.trim_start_matches(|c: char| c == '-' || c.is_ascii_digit()).strip_prefix(key)
    }
    let rest = line.strip_prefix("{\"n\":").and_then(|l| after(l, ",\"ts\":")).and_then(|l| after(l, ",\"kind\":\"tool\""));
    let Some(rest) = rest else { return false };
    // Whole blocks without an early exit, so the compiler can compare many bytes at once. Each block
    // also holds the start of the next, for a key across the two.
    let bytes = rest.as_bytes();
    !(0..bytes.len()).step_by(4096).any(|from| {
        bytes[from..(from + 4096 + 5).min(bytes.len())].windows(6).fold(false, |found, w| {
            let key = (w[0] == b'"') & (w[1] == b'k') & (w[2] == b'i') & (w[3] == b'n') & (w[4] == b'd') & (w[5] == b'"');
            let escaped = (w[0] == b'\\') & (w[1] == b'u') & (w[2] == b'0') & (w[3] == b'0') & (w[4] == b'6');
            found | key | escaped
        })
    })
}

/// The few fields that decide whether most rows can match, read without building the typed row.
#[derive(Deserialize)]
struct Peek<'a> {
    n: u64,
    ts: i64,
    #[serde(borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Option<Cow<'a, str>>,
    #[serde(default)]
    ui: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    question: Option<serde::de::IgnoredAny>,
}

/// A row whose text matches. It becomes a hit once [`Pass::hit`] reads the whole row and finds that
/// this build knows it, which only the rows that are shown need.
struct Candidate<'a> {
    tier: i32,
    ts: i64,
    n: u64,
    source: &'a SearchSource,
    line: Cow<'a, str>,
}

/// Read a whole line as `n`, `ts`, who wrote it and its text, if it has text to search.
fn read_line(line: &str, source: &SearchSource) -> Option<(u64, i64, SearchSpeaker, String)> {
    if matches!(source, SearchSource::Coordinator) {
        let entry = ConvEntry::parse(line);
        extract_conv(&entry).map(|(speaker, text)| (entry.n, entry.ts, speaker, text.into_owned()))
    } else {
        let item = TranscriptItem::parse(line);
        extract_item(&item).map(|(speaker, text)| (item.n, item.ts, speaker, text.into_owned()))
    }
}

/// One try at a query: how many of its words must match, and how.
struct Pass {
    /// Every folded word of the query, shared by its passes: a pasted page makes thousands of them.
    all: Arc<[String]>,
    keep: usize,
    typo: bool,
}

impl Pass {
    fn words(&self) -> &[String] {
        &self.all[..self.keep]
    }

    /// What results of this pass for `query` say about how they matched.
    fn note(&self, query: &str) -> Option<String> {
        let orig = query.trim();
        if self.typo {
            return Some(format!("No exact match for “{orig}” · closest matches:"));
        }
        (self.keep < self.all.len()).then(|| {
            let dropped: Vec<&str> = orig.split_whitespace().skip(self.keep).collect();
            format!("No match for “{orig}” · showing without “{}”:", dropped.join(" "))
        })
    }

    /// The tier of a hit in `text`. `typo` is the matcher of a typo pass.
    fn tier(&self, typo: &mut Option<TypoMatcher>, text: &str) -> Option<i32> {
        let folded = fold(text);
        if self.typo {
            return typo.as_mut()?.find(&folded).map(|(edits, _, _)| 1 - i32::from(edits));
        }
        self.words().iter().all(|w| folded.contains(w.as_str())).then_some(2)
    }

    fn hit(&self, source: &SearchSource, (entry_n, ts, speaker, text): (u64, i64, SearchSpeaker, &str), titles: &HashMap<&str, &str>) -> Option<SearchHit> {
        let word = &self.all[0];
        let tier = self.tier(&mut self.typo.then(|| TypoMatcher::new(word)).flatten(), text)?;
        let snippet = if self.typo { typo_snippet(text, word, titles) } else { match_snippet(text, word, titles) };
        Some(SearchHit { source: source.clone(), entry_n, ts, speaker, snippet, tier })
    }

    /// The candidate in `line`. It may be a row that gives no hit, but no row that gives one is
    /// missed, and its order fields are those of the hit.
    fn candidate<'a>(&self, line: &'a str, source: &'a SearchSource, typo: &mut Option<TypoMatcher>) -> Option<Candidate<'a>> {
        let is_conv = matches!(source, SearchSource::Coordinator);
        if (!is_conv && is_tool_row(line)) || (!self.typo && !raw_line_could_match(line, self.words())) {
            return None;
        }
        if let Ok(peek) = serde_json::from_str::<Peek>(line) {
            let plain = match (is_conv, peek.kind.as_ref()) {
                (true, "outcome" | "thread_card" | "remote_op" | "project_query") | (false, "tool") => return None,
                (true, "user" | "coordinator" | "system" | "proposal" | "route_choice") | (false, "user" | "assistant" | "system" | "report") => peek.ui.is_none() && peek.question.is_none(),
                _ => false,
            };
            if plain && let Some(text) = &peek.text {
                return self.tier(typo, text).map(|tier| Candidate { tier, ts: peek.ts, n: peek.n, source, line: line.into() });
            }
        }
        // Text made of several fields, or a row this quick look cannot judge.
        let (n, ts, _, text) = read_line(line, source)?;
        Some(Candidate { tier: self.tier(typo, &text)?, ts, n, source, line: line.into() })
    }
}

/// The most threads one search uses, the calling one included.
const MAX_WORKERS: usize = 6;
/// A file longer than this is split among the workers. A shorter one is read, scanned and dropped by
/// one worker, so a search holds few files at a time.
const SPLIT_BYTES: usize = 4 * 1024 * 1024;

/// `f(0..n)` in order, on up to `workers` threads, the calling one included. `None` as soon as one
/// call gives `None` (the search is stale); the other threads then stop at their next call.
fn par_map<R: Send>(n: usize, workers: usize, f: impl Fn(usize) -> Option<R> + Sync) -> Option<Vec<R>> {
    let (next, stopped) = (AtomicUsize::new(0), AtomicBool::new(false));
    let work = || {
        let mut done = Vec::new();
        while !stopped.load(Ordering::Relaxed) {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                break;
            }
            match f(i) {
                Some(r) => done.push((i, r)),
                None => stopped.store(true, Ordering::Relaxed),
            }
        }
        done
    };
    let mut done = std::thread::scope(|scope| {
        // A thread that cannot start leaves its share to the others.
        let helpers: Vec<_> = (1..workers.min(n))
            .filter_map(|_| std::thread::Builder::new().name("loom-search-scan".into()).spawn_scoped(scope, work).ok())
            .collect();
        let mut done = work();
        for helper in helpers {
            done.extend(helper.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        }
        done
    });
    if stopped.into_inner() {
        return None;
    }
    done.sort_unstable_by_key(|(i, _)| *i);
    Some(done.into_iter().map(|(_, r)| r).collect())
}

/// Split `raw` after line ends into parts of at least `size` bytes (the last may be shorter).
fn line_chunks(mut raw: &str, size: usize) -> Vec<&str> {
    let mut out = Vec::with_capacity(raw.len() / size + 1);
    while raw.len() > size {
        let Some(end) = raw.as_bytes()[size..].iter().position(|b| *b == b'\n') else { break };
        let (chunk, rest) = raw.split_at(size + end + 1);
        out.push(chunk);
        raw = rest;
    }
    if !raw.is_empty() {
        out.push(raw);
    }
    out
}

/// The passes for `query`, best first. The first one with a hit gives the whole result.
fn passes(query: &str) -> Vec<Pass> {
    let all: Arc<[String]> = fold(query.trim()).split_whitespace().map(str::to_owned).collect();
    // Every word must appear, then one fewer from the end each time, down to the first alone.
    let mut out: Vec<Pass> = (1..=all.len()).rev().map(|keep| Pass { all: all.clone(), keep, typo: false }).collect();
    // A single word may instead have a typo (>= 5 chars, first letter kept).
    if all.len() == 1 && all[0].chars().count() >= TYPO_MIN_LEN {
        out.push(Pass { all, keep: 1, typo: true });
    }
    out
}

/// What the workers of one search share.
struct Scan<'a, F> {
    passes: Vec<Pass>,
    /// The first pass known to have a hit in some file (`passes.len()` while there is none), so
    /// that no worker tries a later one.
    best: AtomicUsize,
    titles: HashMap<&'a str, &'a str>,
    is_stale: &'a F,
}

impl<F: Fn() -> bool + Sync> Scan<'_, F> {
    /// The first pass with a hit in `raw`, and that pass's candidates there (none when a better
    /// pass has a hit elsewhere). `None` when the search went stale.
    fn part<'r>(&self, source: &'r SearchSource, raw: &str) -> Option<(usize, Vec<Candidate<'r>>)> {
        for (level, pass) in self.passes.iter().enumerate() {
            if level > self.best.load(Ordering::Relaxed) {
                break;
            }
            let mut typo = pass.typo.then(|| TypoMatcher::new(&pass.all[0])).flatten();
            let mask = if pass.typo { 127 } else { 255 };
            let mut found = Vec::new();
            for (idx, line) in raw.lines().enumerate() {
                if idx & mask == 0 && (self.is_stale)() {
                    return None;
                }
                found.extend(pass.candidate(line.trim(), source, &mut typo));
            }
            if !self.hits(&found, pass, 1)?.is_empty() {
                self.best.fetch_min(level, Ordering::Relaxed);
                // `raw` is dropped before the hits are built, so the lines are copied out of it.
                return Some((level, found.into_iter().map(|c| Candidate { line: c.line.into_owned().into(), source, ..c }).collect()));
            }
        }
        Some((self.passes.len(), Vec::new()))
    }

    /// The first `max_hits` hits that `found` gives. `None` when the search went stale.
    fn hits(&self, found: &[Candidate], pass: &Pass, max_hits: usize) -> Option<Vec<SearchHit>> {
        let mut out = Vec::new();
        for (idx, c) in found.iter().enumerate() {
            if out.len() >= max_hits {
                break;
            }
            if idx & 63 == 63 && (self.is_stale)() {
                return None;
            }
            out.extend(read_line(&c.line, c.source).and_then(|(n, ts, speaker, text)| pass.hit(c.source, (n, ts, speaker, &text), &self.titles)));
        }
        Some(out)
    }
}

/// Full-text search across one project's `conversation.jsonl` and each thread's `transcript.jsonl`
/// (`threads` should be `(tid, title)` ordered newest-updated first).
///
/// Returns `None` when cancelled early via `is_stale()`.
pub fn search_project(
    store: &Store,
    slug: &str,
    threads: &[(String, String)],
    query: &str,
    max_hits: usize,
    is_stale: impl Fn() -> bool + Sync,
) -> Option<SearchResult> {
    if query.trim().is_empty() || max_hits == 0 {
        return Some(SearchResult::default());
    }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_WORKERS);
    search_files(store, slug, threads, query, max_hits, workers, SPLIT_BYTES, &is_stale)
}

#[expect(clippy::too_many_arguments, reason = "search_project plus the worker count and split size that tests vary")]
fn search_files<F: Fn() -> bool + Sync>(
    store: &Store,
    slug: &str,
    threads: &[(String, String)],
    query: &str,
    max_hits: usize,
    workers: usize,
    split_bytes: usize,
    is_stale: &F,
) -> Option<SearchResult> {
    let sources: Vec<SearchSource> = std::iter::once(SearchSource::Coordinator)
        .chain(threads.iter().map(|(tid, title)| SearchSource::Thread { tid: tid.clone(), title: title.clone() }))
        .collect();
    let passes = passes(query);
    let scan = Scan {
        best: AtomicUsize::new(passes.len()),
        passes,
        titles: threads.iter().map(|(id, title)| (id.as_str(), title.as_str())).collect(),
        is_stale,
    };
    // Each file is read once, so every pass sees the same rows, whatever is written meanwhile.
    let mut parts = par_map(sources.len(), workers, |i| {
        if is_stale() {
            return None;
        }
        let path = match &sources[i] {
            SearchSource::Coordinator => store.conversation_path(slug),
            SearchSource::Thread { tid, .. } => store.transcript_path(slug, tid),
        };
        let raw = store.fs().read_to_string(&path).unwrap_or_default();
        if raw.len() > split_bytes {
            return Some((Some(raw), Vec::new()));
        }
        Some((None, vec![scan.part(&sources[i], &raw)?]))
    })?;
    for (source, (raw, found)) in sources.iter().zip(&mut parts) {
        if let Some(raw) = raw.take() {
            let chunks = line_chunks(&raw, (split_bytes / 8).max(1));
            *found = par_map(chunks.len(), workers, |i| scan.part(source, chunks[i]))?;
        }
    }
    let best = scan.best.load(Ordering::Relaxed);
    let Some(pass) = scan.passes.get(best) else { return Some(SearchResult::default()) };
    let mut found: Vec<Candidate> = parts.into_iter().flat_map(|(_, found)| found).filter(|(level, _)| *level == best).flat_map(|(_, found)| found).collect();
    // Stable, so rows that tie keep the order of the files and their lines.
    found.sort_by(|a, b| b.tier.cmp(&a.tier).then(b.ts.cmp(&a.ts)).then(b.n.cmp(&a.n)));
    Some(SearchResult { hits: scan.hits(&found, pass, max_hits)?, fallback_note: pass.note(query) })
}

/// Pure in-memory equivalent of [`search_project`] used by the Tour sandbox (`TourSim`) so tour
/// message search never touches disk while keeping identical ranking and fallback notes.
pub fn search_in_memory(
    conv: &[ConvEntry],
    threads: &[(String, String, &[TranscriptItem])],
    query: &str,
    max_hits: usize,
) -> SearchResult {
    let titles: HashMap<&str, &str> = threads.iter().map(|(id, title, _)| (id.as_str(), title.as_str())).collect();
    for pass in passes(query) {
        let mut hits = Vec::new();
        for entry in conv {
            hits.extend(extract_conv(entry).and_then(|(speaker, text)| pass.hit(&SearchSource::Coordinator, (entry.n, entry.ts, speaker, &text), &titles)));
        }
        for (tid, title, items) in threads {
            let src = SearchSource::Thread { tid: tid.clone(), title: title.clone() };
            hits.extend(items.iter().filter_map(|item| extract_item(item).and_then(|(speaker, text)| pass.hit(&src, (item.n, item.ts, speaker, &text), &titles))));
        }
        if !hits.is_empty() {
            hits.sort_by(|a, b| b.tier.cmp(&a.tier).then(b.ts.cmp(&a.ts)).then(b.entry_n.cmp(&a.entry_n)));
            hits.truncate(max_hits);
            return SearchResult { fallback_note: pass.note(query).filter(|_| !hits.is_empty()), hits };
        }
    }
    SearchResult::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CardStatus, Outcome, OutcomeStatus, PermissionAsk, ReqStatus, ToolCall, ToolStatus,
        TurnReport, UiPrefs,
    };
    use crate::report::ReportStatus;
    use std::path::PathBuf;

    fn tmp_store(tag: &str) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("loom-search-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("projects/demo/threads/t-0001")).unwrap();
        let store = Store::new(&dir);
        (dir, store)
    }

    fn seed_jsonl_search_rows(store: &Store) {
        let conv = vec![
            ConvEntry { n: 1, ts: 100, body: ConvBody::User { text: "Check café résumé tokens".into(), attachments: Vec::new() } },
            ConvEntry { n: 2, ts: 110, body: ConvBody::Coordinator { text: "Routing auth audit".into(), turn: 1, event: String::new(), ui: vec![serde_json::json!({ "fallback": "Card fallback sentinel" })] } },
            ConvEntry { n: 3, ts: 120, body: ConvBody::Outcome(Outcome { text: "sentinel outcome should be skipped".into(), thread: "t-0001".into(), title: "Auth".into(), status: OutcomeStatus::Ready, told: Vec::new() }) },
            ConvEntry { n: 4, ts: 130, body: ConvBody::ThreadCard { text: "sentinel card skipped".into(), thread: "t-0001".into(), asked: "sentinel".into() } },
        ];
        let items = vec![
            TranscriptItem { n: 1, ts: 140, body: Item::User { text: "queued sentinel skipped".into(), status: Delivery::Queued, steer: None } },
            TranscriptItem { n: 2, ts: 150, body: Item::Tool(ToolCall { text: "tool sentinel output skipped".into(), tool: "Bash".into(), id: "c1".into(), status: ToolStatus::Ok, detail: "echo sentinel".into(), step: String::new(), duration_ms: None, exit_code: Some(0) }) },
            TranscriptItem { n: 3, ts: 160, body: Item::Assistant { text: "Verified token expiry handling with sentinel.".into() } },
            TranscriptItem { n: 4, ts: 170, body: Item::Report(TurnReport { text: "Finished checkout patch.".into(), status: ReportStatus::NeedsInput, question: "Should we enable strict clock-skew checks?".into(), options: Vec::new(), multi_select: false, recommended: None, picked: None, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new() }) },
            TranscriptItem { n: 5, ts: 180, body: Item::Permission(PermissionAsk { text: "User denied outside write".into(), tool: "Write".into(), id: "p1".into(), status: ReqStatus::Denied, detail: "/etc/hosts".into(), scope: None, review: None }) },
            TranscriptItem { n: 6, ts: 190, body: Item::User { text: "Retry after rebase".into(), status: Delivery::Sent, steer: None } },
        ];
        crate::store::write_rows(&store.conversation_path("demo"), &conv).unwrap();
        crate::store::write_rows(&store.transcript_path("demo", "t-0001"), &items).unwrap();
    }

    #[test]
    fn jsonl_search_extracts_indexed_kinds_skips_noise_and_folds_accents() {
        let (dir, store) = tmp_store("jsonl");
        seed_jsonl_search_rows(&store);
        let threads = vec![("t-0001".to_owned(), "Auth audit".to_owned())];

        let r = search_project(&store, "demo", &threads, "cafe resume", 40, || false).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!((&r.hits[0].source, r.hits[0].entry_n, &r.fallback_note), (&SearchSource::Coordinator, 1, &None));

        let r = search_project(&store, "demo", &threads, "sentinel", 40, || false).unwrap();
        assert_eq!(r.hits.len(), 2);
        assert_eq!(r.hits[0].entry_n, 3);
        assert_eq!(r.hits[0].source, SearchSource::Thread { tid: "t-0001".into(), title: "Auth audit".into() });
        assert_eq!((r.hits[1].entry_n, &r.hits[1].source), (2, &SearchSource::Coordinator));

        let r = search_project(&store, "demo", &threads, "clock-skew", 40, || false).unwrap();
        assert_eq!((r.hits.len(), r.hits[0].entry_n), (1, 4));
        let r = search_project(&store, "demo", &threads, "/etc/hosts", 40, || false).unwrap();
        assert_eq!((r.hits.len(), r.hits[0].entry_n), (1, 5));

        let _ = CardStatus::Open;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_snippets_resolve_thread_ids_strip_markdown_and_snap_to_word_boundaries() {
        let (dir, store) = tmp_store("clean-snippet");
        let conv = vec![ConvEntry {
            n: 1,
            ts: 200,
            body: ConvBody::Coordinator {
                text: "**Question:** [[Recommended]] @t-0371 shipped `signal_ids` and improved quick-jump search across long multi-word transcripts cleanly without cutting words in half.".into(),
                turn: 1,
                event: String::new(),
                ui: Vec::new(),
            },
        }];
        crate::store::write_rows(&store.conversation_path("demo"), &conv).unwrap();
        let threads = vec![("t-0371".to_owned(), "Forward-Looking Ideas Engine".to_owned())];
        let r = search_project(&store, "demo", &threads, "signal_ids", 10, || false).unwrap();
        assert_eq!(r.hits.len(), 1);
        let snip = &r.hits[0].snippet;
        assert!(snip.contains("Forward-Looking Ideas Engine"), "must resolve @t-0371 to title: {snip}");
        assert!(!snip.contains("@t-0371") && !snip.contains("**") && !snip.contains('`') && !snip.contains("[["), "must strip raw ids & markdown: {snip}");
        // Leading/trailing cuts snap to whole words, never mid-word fragments.
        if let Some(rest) = snip.strip_prefix('…') {
            assert!(!rest.starts_with(' '), "no space right after leading ellipsis: {snip}");
        }
        let long_line = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega extra trailing words beyond eighty characters here";
        let cut = crate::files::snippet(long_line, "omicron");
        assert!(cut.starts_with('…') && cut.ends_with('…'), "expected both ellipses: {cut}");
        let inner = cut.trim_start_matches('…').trim_end_matches('…');
        let first_word = inner.split_whitespace().next().unwrap();
        let last_word = inner.split_whitespace().last().unwrap();
        assert!(long_line.split_whitespace().any(|w| w == first_word), "first word was cut mid-word: {cut}");
        assert!(long_line.split_whitespace().any(|w| w == last_word), "last word was cut mid-word: {cut}");

        // Multi-line typo hit on line 2 after Markdown + mention expansion still windows around the matched word.
        let multi = vec![ConvEntry {
            n: 2,
            ts: 250,
            body: ConvBody::Coordinator {
                text: "## **Summary** on @t-0371 with routine progress and no matching token on the first line.\n- **Detail:** @t-0371 verified **reconciliation** after `cargo test` passed across all shards.".into(),
                turn: 2,
                event: "thread_reports".into(),
                ui: Vec::new(),
            },
        }];
        let mem_threads = vec![("t-0371".to_owned(), "Forward-Looking Ideas Engine".to_owned(), &[][..])];
        let typo = search_in_memory(&multi, &mem_threads, "reconcilition", 10);
        assert_eq!(typo.hits.len(), 1);
        let tsnip = &typo.hits[0].snippet;
        assert!(tsnip.contains("reconciliation"), "multi-line typo snippet must contain matched word: {tsnip}");
        assert!(tsnip.contains("Forward-Looking Ideas Engine") && !tsnip.contains("@t-0371") && !tsnip.contains("**"), "clean snippet: {tsnip}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_typo_fallback_drop_word_and_staleness_cancel() {
        let (dir, store) = tmp_store("fallback");
        let conv = vec![
            ConvEntry { n: 1, ts: 100, body: ConvBody::User { text: "Configure checkout middleware".into(), attachments: Vec::new() } },
        ];
        crate::store::write_rows(&store.conversation_path("demo"), &conv).unwrap();

        // Single-word typo fallback (len >= 5, first letter kept).
        let r = search_project(&store, "demo", &[], "midleware", 40, || false).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.fallback_note.as_deref(), Some("No exact match for “midleware” · closest matches:"));

        // Multi-word zero-result fallback drops trailing words one at a time.
        let r = search_project(&store, "demo", &[], "checkout nonexistent extra", 40, || false).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.fallback_note.as_deref(), Some("No match for “checkout nonexistent extra” · showing without “nonexistent extra”:"));

        // Staleness cancellation returns None immediately.
        let calls = AtomicUsize::new(0);
        let cancelled = search_project(&store, "demo", &[], "checkout", 40, || {
            calls.fetch_add(1, Ordering::Relaxed) >= 1
        });
        assert!(cancelled.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frecency_decay_debounce_prune_and_atomic_uiprefs_roundtrip() {
        let mut tab = FrecencyTable::default();
        let t0 = 1_700_000_000i64;
        assert!(tab.record("cmd:open_settings", t0));
        // Debounced within 30 seconds.
        assert!(!tab.record("cmd:open_settings", t0 + 29));
        // Accepted at >= 30 seconds.
        assert!(tab.record("cmd:open_settings", t0 + 30));

        let boost_now = tab.boost("cmd:open_settings", t0 + 30);
        assert!((1..=40).contains(&boost_now));

        // 14-day half-life halves the score.
        let e = tab.entries.get("cmd:open_settings").unwrap();
        let half = FrecencyTable::decayed(e, t0 + 30 + HALF_LIFE_SECS as i64);
        assert!((half - e.score * 0.5).abs() < 1e-6);

        // Pruning drops entries decayed below 0.05 and caps at 500.
        let far_future = t0 + 100 * 86_400; // ~7.1 half-lives -> 2 * 2^-7.1 < 0.02 < 0.05
        tab.prune(far_future);
        assert!(tab.is_empty());

        for i in 0..520 {
            tab.record(&format!("cmd:k{i:03}"), t0 + i);
        }
        assert_eq!(tab.entries.len(), MAX_FRECENCY_ENTRIES);
        assert!(tab.boost("cmd:k519", t0 + 520) <= 40);

        // Atomic round-trip inside UiPrefs (Option B).
        let (dir, store) = tmp_store("frecency");
        let path = dir.join("state.json");
        let prefs = UiPrefs { palette_frecency: tab.entries.clone(), ..Default::default() };
        store.write_json(&path, &prefs).unwrap();
        let loaded: UiPrefs = store.read_json(&path).unwrap();
        assert_eq!(loaded.palette_frecency.len(), MAX_FRECENCY_ENTRIES);
        assert_eq!(loaded.palette_frecency.get("cmd:k519"), prefs.palette_frecency.get("cmd:k519"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// xorshift: repeatable randomness for the equivalence tests.
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 16) % n as u64) as usize
        }
        fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
            xs[self.below(xs.len())]
        }
        fn text(&mut self) -> String {
            const WORDS: &[&str] = &[
                "checkout", "chekcout", "check\nout", "Router", "café", "Résumé", "İstanbul", "straße", "@t-0001", "t-0002", "**bold**", "`code`",
                "reconciliation", "\"kind\":\"tool\"", "{\"n\":1,\"ts\":2,\"kind\":\"tool\"", "\\u0063heckout", "\u{1b}[31m", "日本語", "\t", "\r\n", "\n", "clock-skew", "a", "",
            ];
            (0..self.below(9)).map(|_| self.pick(WORDS)).collect::<Vec<_>>().join(self.pick(&[" ", " ", "", "/"]))
        }
        /// `s` as a JSON string, sometimes with letters spelled as `\u` escapes.
        fn json(&mut self, s: &str) -> String {
            if self.below(6) > 0 {
                return serde_json::to_string(s).unwrap();
            }
            format!("\"{}\"", s.encode_utf16().map(|u| format!("\\u{u:04x}")).collect::<String>())
        }
        #[expect(clippy::too_many_lines, reason = "one table of every row shape and defect")]
        fn row(&mut self, conv: bool) -> String {
            let kinds: &[&str] = if conv {
                &["user", "coordinator", "system", "proposal", "route_choice", "routing_proposal", "decision_receipt", "suggestions", "outcome", "thread_card", "remote_op", "project_query", "future"]
            } else {
                &["tool", "tool", "tool", "user", "user", "assistant", "assistant", "assistant", "system", "report", "report", "permission", "handoff", "future"]
            };
            let kind = self.pick(kinds);
            let status = match kind {
                "user" => self.pick(&["sent", "sent", "queued", "removed"]),
                "tool" => self.pick(&["ok", "running", "nonsense"]),
                "report" => self.pick(&["done", "needs_input"]),
                "permission" => self.pick(&["denied", "allowed"]),
                "handoff" => self.pick(&["done", "ready", "running"]),
                "outcome" => "ready",
                _ => "open",
            };
            let mut fields: Vec<(String, String)> = vec![
                ("n".into(), self.pick(&["1", "2", "2", "3", "3", "4", "4", "4", "5", "5", "99", "-1", "1.0"]).into()),
                ("ts".into(), self.pick(&["7", "7", "7", "7", "7", "8", "8", "9", "9", "-3", "\"x\""]).into()),
                ("kind".into(), format!("\"{kind}\"")),
            ];
            let text = self.text();
            fields.push(("text".into(), self.json(&text)));
            if !matches!(kind, "assistant" | "coordinator" | "system" | "remote_op" | "project_query") && !(conv && kind == "user") {
                fields.push(("status".into(), format!("\"{status}\"")));
            }
            let mut extra = |rng: &mut Self, key: &str, odds: usize| {
                if rng.below(odds) == 0 {
                    let text = rng.text();
                    fields.push((key.into(), rng.json(&text)));
                }
            };
            match kind {
                "tool" | "permission" | "handoff" => extra(self, "detail", 2),
                "report" => extra(self, "question", 2),
                "routing_proposal" => extra(self, "evidence", 1),
                "decision_receipt" | "thread_card" => { extra(self, "asked", 2); extra(self, "thread", 1); }
                "outcome" => extra(self, "thread", 1),
                "remote_op" => extra(self, "op_id", 1),
                "project_query" => extra(self, "query_id", 1),
                "suggestions" => fields.push(("items".into(), "[{\"title\":\"Fix checkout\",\"prompt\":\"p\",\"repo\":null}]".into())),
                _ => {}
            }
            if matches!(kind, "report" | "coordinator") && self.below(2) == 0 {
                fields.push(("ui".into(), self.pick(&["[{\"kind\":\"tool\",\"fallback\":\"router checkout\"}]", "[]", "null", "[{\"a\":[{\"kind\":\"tool\"}]}]"]).into()));
            }
            let change = self.below(14);
            if matches!(change, 1 | 2) {
                fields.truncate(4); // so that the row is valid as the second kind
            }
            match change {
                // A field this build does not know, a second `kind` (the last one wins), and one spelled with an escape.
                0 => fields.push(("later".into(), "{\"kind\":\"tool\",\"x\":1}".into())),
                1 => fields.push(("kind".into(), self.pick(&["\"tool\"", "\"assistant\"", "\"system\""]).into())),
                2 => fields.push((self.pick(&["\\u006bind", "k\\u0069nd", "ki\\u006Ed", "kin\\u0064"]).into(), "\"assistant\"".into())),
                3 => fields.push(("text".into(), "\"checkout twice\"".into())),
                4 => { let (a, b) = (self.below(fields.len()), self.below(fields.len())); fields.swap(a, b); }
                _ => {}
            }
            let (colon, comma) = if self.below(8) == 0 { (" : ", " , ") } else { (":", ",") };
            let mut line = format!("{{{}}}", fields.iter().map(|(k, v)| format!("\"{k}\"{colon}{v}")).collect::<Vec<_>>().join(comma));
            if self.below(25) == 0 {
                let mut cut = self.below(line.len());
                while !line.is_char_boundary(cut) { cut -= 1; }
                line.truncate(cut);
            }
            line
        }
        fn file(&mut self, conv: bool, rows: usize) -> String {
            let mut out = String::new();
            for _ in 0..self.below(rows) {
                out.push_str(&self.row(conv));
                out.push_str(self.pick(&["\n", "\n", "\n", "\r\n", "\n\n", "  \n"]));
            }
            if self.below(3) == 0 {
                out.push_str(&self.row(conv)); // no line end, as after a crash
            }
            out
        }
    }

    const QUERIES: &[&str] = &[
        "checkout", "check", "e", "ch", "cafe resume", "café", "istanbul", "strasse", "chekout", "chcekout", "rooter", "reconcilation", "reconciliaton", "clock-skew",
        "clok-skew", "kind", "\"kind\":\"tool\"", "日本語", "日本語日本", "tool", "checkout zzz", "router checkout zzz yyy", "zzzzz", "zzzzzzzzz", "u0063heckout", "code bold", "  ",
    ];

    #[test]
    fn random_corpora_give_the_same_result_as_the_old_search() {
        let (dir, store) = tmp_store("oracle");
        let threads: Vec<(String, String)> = [("t-0001", "Auth **audit**"), ("t-0002", ""), ("t-0003", "Checkout"), ("t-0004", "Missing")].map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        for (tid, _) in &threads[..3] {
            std::fs::create_dir_all(store.thread_dir("demo", tid)).unwrap();
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut exact, mut fallback, mut empty) = (0, 0, 0);
        for round in 0..30 {
            // Small corpora leave words out, so the typo and dropped-word passes run too.
            let rows = [3, 8, 60][round % 3];
            std::fs::write(store.conversation_path("demo"), rng.file(true, rows)).unwrap();
            for (tid, _) in &threads[..3] {
                let mut bytes = rng.file(false, rows).into_bytes();
                if rng.below(40) == 0 {
                    bytes.push(0xff); // not UTF-8: the file is left out
                }
                std::fs::write(store.transcript_path("demo", tid), bytes).unwrap();
            }
            let conv: Vec<ConvEntry> = crate::store::read_rows(&store.conversation_path("demo"));
            let items: Vec<Vec<TranscriptItem>> = threads.iter().map(|(tid, _)| crate::store::read_rows(&store.transcript_path("demo", tid))).collect();
            let in_memory: Vec<(String, String, &[TranscriptItem])> = threads.iter().zip(&items).map(|((tid, title), items)| (tid.clone(), title.clone(), items.as_slice())).collect();
            for q in QUERIES {
                for max_hits in [1, 3, 40, usize::MAX] {
                    let old = oracle::search_project(&store, "demo", &threads, q, max_hits, || false).unwrap();
                    for (workers, split) in [(1, SPLIT_BYTES), (1, 0), (6, 200)] {
                        let new = search_files(&store, "demo", &threads, q, max_hits, workers, split, &|| false).unwrap();
                        assert_eq!(new, old, "round {round} query {q:?} max_hits {max_hits} workers {workers} split {split}");
                    }
                    assert_eq!(search_in_memory(&conv, &in_memory, q, max_hits), old, "round {round} query {q:?} max_hits {max_hits} in memory");
                    match (&old.fallback_note, old.hits.is_empty()) {
                        (_, true) => empty += 1,
                        (Some(_), _) => fallback += 1,
                        _ => exact += 1,
                    }
                }
            }
        }
        assert!(exact > 200 && fallback > 200 && empty > 200, "one-sided corpus: {exact} exact, {fallback} fallback, {empty} empty");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pasted_page_is_not_copied_for_every_pass() {
        let page = "word ".repeat(20_000);
        let passes = passes(&page);
        assert_eq!(passes.len(), 20_000);
        assert!(passes.iter().all(|p| Arc::ptr_eq(&p.all, &passes[0].all)));
        assert_eq!((passes[0].words().len(), passes[19_999].words().len()), (20_000, 1));
    }

    #[test]
    fn only_real_tool_rows_are_skipped_unparsed() {
        let tool = r#"{"n":1,"ts":-2,"kind":"tool","text":"\"kind\":\"user\" \u001b[31m","tool":"Bash","id":"a","status":"ok"}"#;
        assert!(is_tool_row(tool));
        let long = tool.replace("Bash", &"x".repeat(20_000));
        assert!(is_tool_row(&long));
        for pad in 4070..4110 {
            // A second `kind` is seen wherever it falls between two blocks.
            let line = format!(r#"{{"n":1,"ts":2,"kind":"tool","text":"{}","kind":"assistant"}}"#, "x".repeat(pad));
            assert!(!is_tool_row(&line) && !is_tool_row(&line.replace(r#","kind":"assistant"#, r#","\u006bind":"assistant"#)), "pad {pad}");
        }
        for unsure in [
            r#"{"n":1,"ts":2,"kind":"assistant","text":"\"kind\":\"tool\""}"#,
            r#"{"n":1,"ts":2,"kind":"report","text":"x","status":"done","ui":[{"kind":"tool"}]}"#,
            r#"{"kind":"tool","n":1,"ts":2,"text":"","status":"ok"}"#,
            r#"{"n": 1,"ts":2,"kind":"tool"}"#,
            r#"{"n":1,"ts":2,"kind":"tools"}"#,
            "", "{", r#"{"n":"#,
        ] {
            assert!(!is_tool_row(unsure), "{unsure}");
        }
    }

    #[test]
    fn a_stale_search_stops_every_worker_and_a_file_that_changes_is_read_once() {
        let (dir, store) = tmp_store("stale");
        let row = |n: u64| TranscriptItem { n, ts: n as i64, body: Item::Assistant { text: format!("checkout {n}") } }.line().unwrap() + "\n";
        let threads: Vec<(String, String)> = (1..=12).map(|t| (format!("t-{t:04}"), format!("Thread {t}"))).collect();
        for (tid, _) in &threads {
            std::fs::create_dir_all(store.thread_dir("demo", tid)).unwrap();
            std::fs::write(store.transcript_path("demo", tid), (1..=600).map(row).collect::<String>()).unwrap();
        }
        // However late the query is replaced, the answer is None or the whole answer.
        let full = oracle::search_project(&store, "demo", &threads, "chekcout", 40, || false).unwrap();
        for workers in [1, 6] {
            let calls = AtomicUsize::new(0);
            let never = search_files(&store, "demo", &threads, "chekcout", 40, workers, 4096, &|| { calls.fetch_add(1, Ordering::Relaxed); false });
            assert_eq!(never.as_ref(), Some(&full));
            let total = calls.into_inner();
            for at in (0..total).step_by(7).chain([total - 1]) {
                let calls = AtomicUsize::new(0);
                let r = search_files(&store, "demo", &threads, "chekcout", 40, workers, 4096, &|| calls.fetch_add(1, Ordering::Relaxed) >= at);
                assert!(r.is_none(), "stale from check {at} of {total} on {workers} workers");
                assert!(calls.into_inner() <= at + workers, "each worker stops at its first stale check");
            }
        }
        // Rows appended and files replaced while searches run: each search sees whole reads.
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let path = store.transcript_path("demo", "t-0001");
                let mut n = 600;
                while !stop.load(Ordering::Relaxed) {
                    n += 1;
                    store.fs().append_line(&path, row(n).as_bytes()).unwrap();
                    if n.is_multiple_of(50) {
                        crate::store::write_rows(&path, &(1..=n).map(|n| TranscriptItem { n, ts: n as i64, body: Item::Assistant { text: format!("checkout {n}") } }).collect::<Vec<_>>()).unwrap();
                    }
                }
            });
            for _ in 0..40 {
                let r = search_project(&store, "demo", &threads, "checkout", usize::MAX, || false).unwrap();
                let live: Vec<u64> = r.hits.iter().filter(|h| matches!(&h.source, SearchSource::Thread { tid, .. } if tid == "t-0001")).map(|h| h.entry_n).collect();
                assert!(live.len() >= 600 && live.iter().rev().copied().eq(1..=live.len() as u64), "a hole or a repeat in {} rows", live.len());
            }
            stop.store(true, Ordering::Relaxed);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// About 30% prose rows and 70% tool rows, as in a coding thread, from a 4,000-word vocabulary.
    fn seed_mixed_corpus(store: &Store, threads: usize, items: u64, one_big: bool) -> (Vec<(String, String)>, u64) {
        use std::io::Write;
        let word = |mut k: usize| (0..4).map(|_| { let s = ["ba", "re", "ti", "mo", "lu", "ka", "se", "ni", "do", "pu"][k % 10]; k /= 10; s }).collect::<String>();
        let mut rng = Rng(42);
        let mut prose = |bytes: usize| {
            let mut s = String::with_capacity(bytes + 16);
            while s.len() < bytes {
                s.push_str(&word(rng.below(4000)));
                s.push(if rng.below(256) == 0 { '\n' } else { ' ' });
            }
            s
        };
        let mut total = 0;
        let mut list = Vec::new();
        for t in 0..=threads {
            let tid = format!("t-{t:04}");
            let path = if t == 0 { store.conversation_path("demo") } else { store.transcript_path("demo", &tid) };
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
            let rows = if t == 0 { 1000 } else if one_big { items } else { [1, 4, 7][t % 3] * items / 4 };
            for n in 1..=rows {
                let ts = 1_800_000_000 + n as i64;
                let line = if t == 0 {
                    ConvEntry { n, ts, body: ConvBody::Coordinator { text: prose(400), turn: n, event: String::new(), ui: Vec::new() } }.line()
                } else {
                    let body = match n % 20 {
                        0 => Item::User { text: prose(300), status: Delivery::Sent, steer: None },
                        1..=5 => Item::Assistant { text: prose(350) },
                        k => Item::Tool(ToolCall { text: prose(if k % 2 == 0 { 200 + (n as usize * 997) % 5800 } else { 380 }), tool: "Bash".into(), id: format!("tc-{n}"), status: ToolStatus::Ok, detail: "cargo test -p checkout --lib".into(), step: String::new(), duration_ms: Some(420), exit_code: Some(0) }),
                    };
                    TranscriptItem { n, ts, body }.line()
                }.unwrap() + "\n";
                total += line.len() as u64;
                f.write_all(line.as_bytes()).unwrap();
            }
            f.flush().unwrap();
            if t > 0 {
                list.push((tid, format!("Thread {t}")));
            }
        }
        (list, total)
    }

    /// The old search against this one, taking turns on the same files. `LOOM_SEARCH_BENCH` picks a
    /// size (`200`, `400` threads, or `big`: one transcript of about 100 MB); `LOOM_SEARCH_SIDE`
    /// runs one side only (`old`, `new`), to compare the peak memory of two processes.
    #[test]
    #[ignore = "82 to 440 MB search benchmark run on demand"]
    fn bench_search_old_and_new() {
        let size = std::env::var("LOOM_SEARCH_BENCH").unwrap_or_else(|_| "200".into());
        let side = std::env::var("LOOM_SEARCH_SIDE").unwrap_or_default();
        let (dir, store) = tmp_store(&format!("bench-{size}"));
        let (threads, items, big) = match size.as_str() { "big" => (1, 64_000, true), "400" => (400, 800, false), _ => (200, 300, false) };
        let (threads, bytes) = seed_mixed_corpus(&store, threads, items, big);
        println!("{size}: {} threads, {:.0} MB", threads.len(), bytes as f64 / 1e6);
        let timed = |f: &dyn Fn() -> SearchResult, times: &mut Vec<f64>| {
            let t = std::time::Instant::now();
            let r = f();
            times.push(t.elapsed().as_secs_f64() * 1e3);
            r
        };
        for (kind, q) in [("word", "lumotire"), ("two letters", "lu"), ("typo", "lumtoire"), ("no match", "zqxjvkww"), ("dropped word", "lumotire zqxjvkww")] {
            let (mut old, mut one, mut new) = (vec![], vec![], vec![]);
            for _ in 0..9 {
                let mut results = Vec::new();
                if side != "new" { results.push(timed(&|| oracle::search_project(&store, "demo", &threads, q, 40, || false).unwrap(), &mut old)); }
                if side.is_empty() { results.push(timed(&|| search_files(&store, "demo", &threads, q, 40, 1, SPLIT_BYTES, &|| false).unwrap(), &mut one)); }
                if side != "old" { results.push(timed(&|| search_project(&store, "demo", &threads, q, 40, || false).unwrap(), &mut new)); }
                assert!(results.windows(2).all(|w| w[0] == w[1]));
            }
            let show = |v: &mut Vec<f64>| { v.sort_by(f64::total_cmp); v.first().map_or_else(String::new, |min| format!("{:.1} ({min:.1})", v[v.len() / 2])) };
            println!("  {kind:12} median (min) ms: old {} | 1 worker {} | new {}", show(&mut old), show(&mut one), show(&mut new));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn seed_bench_corpus(dir: &std::path::Path, store: &Store, slug: &str) -> (Vec<(String, String)>, u64) {
        std::fs::create_dir_all(dir.join("projects/bench/threads")).unwrap();
        let pad = "The checkout service processes payment intents, tax rounding, retry queues, and webhook reconciliation across regional workers. ".repeat(11);
        let conv: Vec<ConvEntry> = (1..=500u64)
            .map(|i| {
                let text = match i % 25 {
                    0 => format!("Coordinate Apple Pay fallback rollout checkpoint #{i}. {pad}"),
                    7 => format!("Investigate café résumé token expiry clock-skew race #{i}. {pad}"),
                    13 => format!("Verify rate-limit middleware Retry-After 429 budget #{i}. {pad}"),
                    _ => format!("Coordinator status update #{i}: reviewing routine thread progress. {pad}"),
                };
                let body = if i % 2 == 0 {
                    ConvBody::Coordinator { text, turn: i, event: String::new(), ui: Vec::new() }
                } else {
                    ConvBody::User { text, attachments: Vec::new() }
                };
                ConvEntry { n: i, ts: 1_700_000_000 + i as i64 * 10, body }
            })
            .collect();
        crate::store::write_rows(&store.conversation_path(slug), &conv).unwrap();

        let mut threads = Vec::with_capacity(50);
        for t in 1..=50usize {
            let tid = format!("t-{t:04}");
            std::fs::create_dir_all(store.thread_dir(slug, &tid)).unwrap();
            let items: Vec<TranscriptItem> = (1..=200u64)
                .map(|i| {
                    let ts = 1_700_000_000 + (t as i64) * 1000 + i as i64;
                    let body = match i % 10 {
                        0 => Item::User { text: format!("Please verify safeguard check #{i} on thread {t}. {pad}"), status: Delivery::Sent, steer: None },
                        1..=5 => Item::Tool(ToolCall { text: format!("cargo test output line #{i} thread {t} ok. {pad}"), tool: "Bash".into(), id: format!("tc-{t}-{i}"), status: ToolStatus::Ok, detail: "cargo test -p checkout".into(), step: "Running tests".into(), duration_ms: Some(42), exit_code: Some(0) }),
                        6 => Item::Report(TurnReport { text: format!("Summary for thread {t} turn {i}: bounded LRU eviction verified. {pad}"), status: ReportStatus::Done, question: String::new(), options: Vec::new(), multi_select: false, recommended: None, picked: None, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new() }),
                        _ => {
                            let extra = if t == 17 && i == 147 { "Unique cobalt-beacon milestone verified on strict clock-skew middleware." } else if t == 42 && i == 88 { "Discovered amber-lantern webhook idempotency corner case." } else { "Inspected payment router and updated unit assertions." };
                            Item::Assistant { text: format!("{extra} {pad}") }
                        }
                    };
                    TranscriptItem { n: i, ts, body }
                })
                .collect();
            crate::store::write_rows(&store.transcript_path(slug, &tid), &items).unwrap();
            threads.push((tid, format!("Checkout worker thread {t}")));
        }
        let mut total_bytes = std::fs::metadata(store.conversation_path(slug)).unwrap().len();
        for (tid, _) in &threads {
            total_bytes += std::fs::metadata(store.transcript_path(slug, tid)).unwrap().len();
        }
        (threads, total_bytes)
    }

    #[test]
    #[ignore = "synthetic 10,500-line (~15 MB) latency benchmark run on demand"]
    fn bench_10500_line_jsonl_latency() {
        use std::time::Instant;

        let (dir, store) = tmp_store("bench10500");
        let slug = "bench";
        let (threads, total_bytes) = seed_bench_corpus(&dir, &store, slug);
        let queries = [
            "cobalt-beacon", "amber-lantern", "apple pay", "apple pay fallback", "cafe resume",
            "rate-limit middleware", "Retry-After 429", "bounded LRU eviction", "safeguard check",
            "payment router", "tax rounding", "webhook reconciliation", "clock-skew race",
            "strict clock-skew middleware", "idempotency corner case", "midleware", "reconcilation",
            "apple pay nonexistent", "bounded LRU nonexistent xyz", "zzzzzzqqqqq",
        ];
        let run_pass = || -> Vec<f64> {
            queries.iter().map(|q| {
                let t0 = Instant::now();
                let res = search_project(&store, slug, &threads, q, 40, || false).unwrap();
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                if *q != "zzzzzzqqqqq" {
                    assert!(!res.hits.is_empty(), "expected hits for query {q:?}");
                }
                ms
            }).collect()
        };
        let (mut cold, mut warm) = (run_pass(), run_pass());
        cold.sort_by(f64::total_cmp);
        warm.sort_by(f64::total_cmp);
        let pct = |xs: &[f64], p: f64| xs[((xs.len() as f64 * p).ceil() as usize).saturating_sub(1).min(xs.len() - 1)];
        let (cold_p50, cold_p95) = (pct(&cold, 0.50), pct(&cold, 0.95));
        let (warm_p50, warm_p95) = (pct(&warm, 0.50), pct(&warm, 0.95));
        eprintln!(
            "BENCH_10500 corpus_bytes={} ({:.2} MB) lines=10500 queries={} cold_p50={:.2}ms cold_p95={:.2}ms warm_p50={:.2}ms warm_p95={:.2}ms",
            total_bytes, total_bytes as f64 / (1024.0 * 1024.0), queries.len(), cold_p50, cold_p95, warm_p50, warm_p95
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(warm_p50 < 100.0, "warm p50 {warm_p50:.2}ms exceeded 100ms budget");
        assert!(warm_p95 < 200.0, "warm p95 {warm_p95:.2}ms exceeded 200ms budget");
    }

    /// The message search as it was before it skipped rows, ran on several threads and built snippets
    /// late: one thread, every line parsed, every hit built. Tests compare
    /// [`search_project`](super::super::search_project) with it, and the benchmark measures against it. Do not
    /// optimize it.
    mod oracle {
        use super::super::{SearchHit, SearchResult, SearchSource, SearchSpeaker, TYPO_COST, TYPO_MIN_LEN, TYPO2_MIN_LEN, extract_conv, extract_item, match_snippet, resolve_thread_titles};
        use crate::files::{fold, strip_markdown_plain, word_boundary_window};
        use crate::model::{ConvEntry, TranscriptItem};
        use crate::store::{Line, Store};
        use std::collections::HashMap;

        struct DamerauBufs {
            prev2: Vec<u8>,
            prev1: Vec<u8>,
            curr: Vec<u8>,
        }

        fn damerau_window_best(
            q: &[char],
            t: &[char],
            start: usize,
            win_len: usize,
            max_edits: u8,
            bufs: &mut DamerauBufs,
        ) -> Option<(u8, bool)> {
            let qlen = q.len();
            let cap = max_edits + 1;
            let b = &t[start..start + win_len];
            for (j, slot) in bufs.prev1.iter_mut().enumerate().take(win_len + 1) {
                *slot = (j as u8).min(cap);
            }
            for i in 1..=qlen {
                bufs.curr[0] = (i as u8).min(cap);
                let mut row_min = bufs.curr[0];
                let j_lo = i.saturating_sub(usize::from(max_edits)).max(1);
                let j_hi = (i + usize::from(max_edits)).min(win_len);
                if j_lo > 1 {
                    bufs.curr[j_lo - 1] = cap;
                }
                for j in j_lo..=j_hi {
                    let cost = u8::from(q[i - 1] != b[j - 1]);
                    let mut d = (bufs.prev1[j] + 1).min(bufs.curr[j - 1] + 1).min(bufs.prev1[j - 1] + cost);
                    if i > 1 && j > 1 && q[i - 1] == b[j - 2] && q[i - 2] == b[j - 1] {
                        d = d.min(bufs.prev2[j - 2] + 1);
                    }
                    let d = d.min(cap);
                    bufs.curr[j] = d;
                    row_min = row_min.min(d);
                }
                if j_hi < win_len {
                    bufs.curr[j_hi + 1] = cap;
                }
                if row_min > max_edits {
                    return None;
                }
                std::mem::swap(&mut bufs.prev2, &mut bufs.prev1);
                std::mem::swap(&mut bufs.prev1, &mut bufs.curr);
            }
            let j_min = qlen.saturating_sub(usize::from(max_edits));
            let mut best_j: Option<(u8, bool)> = None;
            for j in j_min..=win_len {
                let edits = bufs.prev1[j];
                if edits <= max_edits {
                    let end_ok = start + j == t.len() || !t[start + j].is_alphanumeric();
                    if best_j.is_none_or(|(be, bok)| edits < be || (edits == be && end_ok && !bok)) {
                        best_j = Some((edits, end_ok));
                    }
                }
            }
            best_j
        }

        fn fuzzy_typo_with_pos(query: &str, text: &str) -> Option<(u8, i64, usize)> {
            let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
            let qlen = q.len();
            if qlen < TYPO_MIN_LEN {
                return None;
            }
            let max_edits: u8 = if qlen >= TYPO2_MIN_LEN { 2 } else { 1 };
            let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
            let max_edits_usize = usize::from(max_edits);
            if t.len() + max_edits_usize < qlen {
                return None;
            }
            let first = q[0];
            let mut best: Option<(u8, i64, usize)> = None;
            let max_win = qlen + max_edits_usize;
            let mut bufs = DamerauBufs { prev2: vec![0u8; max_win + 1], prev1: vec![0u8; max_win + 1], curr: vec![0u8; max_win + 1] };

            for start in 0..t.len() {
                if t[start] != first || (start > 0 && t[start - 1].is_alphanumeric()) {
                    continue;
                }
                let win_len = max_win.min(t.len() - start);
                if win_len + max_edits_usize < qlen {
                    break;
                }
                if let Some((edits, end_ok)) = damerau_window_best(&q, &t, start, win_len, max_edits, &mut bufs) {
                    let sc = (qlen as i64) * 10 - i64::from(edits) * TYPO_COST
                        + if start == 0 { 15 } else { 10 }
                        + if end_ok { 10 } else { 0 }
                        - (t.len() as i64) / 4;
                    if best.is_none_or(|(be, bsc, _)| edits < be || (edits == be && sc > bsc)) {
                        best = Some((edits, sc, start));
                    }
                }
            }
            best
        }

        fn typo_snippet(text: &str, word: &str, titles: &HashMap<&str, &str>) -> String {
            let clean = strip_markdown_plain(&resolve_thread_titles(text, |id| titles.get(id).copied()));
            let chars: Vec<char> = clean.chars().collect();
            let pos = fuzzy_typo_with_pos(word, &fold(&clean)).map_or(0, |(_, _, p)| p);
            word_boundary_window(&chars, pos, 40, 80)
        }

        #[inline]
        fn contains_ascii_ci(hay: &[u8], needle: &[u8]) -> bool {
            if needle.is_empty() {
                return true;
            }
            if hay.len() < needle.len() {
                return false;
            }
            let first_lo = needle[0].to_ascii_lowercase();
            let first_hi = first_lo.to_ascii_uppercase();
            let last_start = hay.len() - needle.len();
            for i in 0..=last_start {
                let b = hay[i];
                if (b == first_lo || b == first_hi)
                    && hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
                {
                    return true;
                }
            }
            false
        }

        fn raw_line_could_match(line: &str, words: &[String]) -> bool {
            if !line.is_ascii() || line.contains("\\u") {
                return true;
            }
            let bytes = line.as_bytes();
            words.iter().all(|w| {
                !w.bytes().all(|b| b.is_ascii_alphanumeric()) || contains_ascii_ci(bytes, w.as_bytes())
            })
        }

        #[expect(clippy::too_many_arguments, reason = "exact match emission carries source, metadata, text, query words, and thread title table")]
        fn push_exact(
            source: &SearchSource,
            entry_n: u64,
            ts: i64,
            speaker: SearchSpeaker,
            text: &str,
            words: &[String],
            titles: &HashMap<&str, &str>,
            out: &mut Vec<SearchHit>,
        ) {
            let folded = fold(text);
            if words.iter().all(|w| folded.contains(w.as_str())) {
                out.push(SearchHit {
                    source: source.clone(),
                    entry_n,
                    ts,
                    speaker,
                    snippet: match_snippet(text, &words[0], titles),
                    tier: 2,
                });
            }
        }

        #[expect(clippy::too_many_arguments, reason = "typo match emission carries source, metadata, text, query word, and thread title table")]
        fn push_typo(
            source: &SearchSource,
            entry_n: u64,
            ts: i64,
            speaker: SearchSpeaker,
            text: &str,
            word: &str,
            titles: &HashMap<&str, &str>,
            out: &mut Vec<SearchHit>,
        ) {
            let folded = fold(text);
            if let Some((edits, _, _)) = fuzzy_typo_with_pos(word, &folded) {
                out.push(SearchHit {
                    source: source.clone(),
                    entry_n,
                    ts,
                    speaker,
                    snippet: typo_snippet(text, word, titles),
                    tier: 1 - i32::from(edits),
                });
            }
        }

        fn scan_raw<F>(
            raw: &str,
            source: &SearchSource,
            words: &[String],
            typo: bool,
            titles: &HashMap<&str, &str>,
            out: &mut Vec<SearchHit>,
            is_stale: &F,
        ) -> bool
        where
            F: Fn() -> bool,
        {
            let is_conv = matches!(source, SearchSource::Coordinator);
            let mask = if typo { 127 } else { 255 };
            for (idx, line) in raw.lines().enumerate() {
                if idx & mask == 0 && is_stale() {
                    return false;
                }
                let line = line.trim();
                if line.is_empty() || (!typo && !raw_line_could_match(line, words)) {
                    continue;
                }
                if is_conv {
                    let entry = ConvEntry::parse(line);
                    if let Some((speaker, text)) = extract_conv(&entry) {
                        if typo {
                            push_typo(source, entry.n, entry.ts, speaker, &text, &words[0], titles, out);
                        } else {
                            push_exact(source, entry.n, entry.ts, speaker, &text, words, titles, out);
                        }
                    }
                } else {
                    let item = TranscriptItem::parse(line);
                    if let Some((speaker, text)) = extract_item(&item) {
                        if typo {
                            push_typo(source, item.n, item.ts, speaker, &text, &words[0], titles, out);
                        } else {
                            push_exact(source, item.n, item.ts, speaker, &text, words, titles, out);
                        }
                    }
                }
            }
            true
        }

        fn sort_and_cap(hits: &mut Vec<SearchHit>, max_hits: usize) {
            hits.sort_by(|a, b| b.tier.cmp(&a.tier).then(b.ts.cmp(&a.ts)).then(b.entry_n.cmp(&a.entry_n)));
            hits.truncate(max_hits);
        }

        fn run_passes(
            query: &str,
            max_hits: usize,
            mut scan_exact: impl FnMut(&[String], &mut Vec<SearchHit>) -> bool,
            mut scan_typo: impl FnMut(&str, &mut Vec<SearchHit>) -> bool,
        ) -> Option<SearchResult> {
            let orig = query.trim();
            let orig_words: Vec<&str> = orig.split_whitespace().collect();
            let words: Vec<String> = fold(orig).split_whitespace().map(str::to_owned).collect();
            if words.is_empty() || max_hits == 0 {
                return Some(SearchResult::default());
            }

            // Pass 1: exact folded word match (all words must appear).
            let mut hits = Vec::new();
            if !scan_exact(&words, &mut hits) {
                return None;
            }
            if !hits.is_empty() {
                sort_and_cap(&mut hits, max_hits);
                return Some(SearchResult { hits, fallback_note: None });
            }

            // Pass 2: single-word typo tolerance (>= 5 chars, first letter kept).
            if words.len() == 1 && words[0].chars().count() >= TYPO_MIN_LEN {
                if !scan_typo(&words[0], &mut hits) {
                    return None;
                }
                if !hits.is_empty() {
                    sort_and_cap(&mut hits, max_hits);
                    return Some(SearchResult {
                        hits,
                        fallback_note: Some(format!("No exact match for “{orig}” · closest matches:")),
                    });
                }
            }

            // Pass 3: multi-word zero-result fallback — drop trailing words one at a time down to 1 word.
            if words.len() > 1 {
                for keep in (1..words.len()).rev() {
                    if !scan_exact(&words[..keep], &mut hits) {
                        return None;
                    }
                    if !hits.is_empty() {
                        sort_and_cap(&mut hits, max_hits);
                        let dropped = orig_words.get(keep..).map_or_else(String::new, |s| s.join(" "));
                        return Some(SearchResult {
                            hits,
                            fallback_note: Some(format!("No match for “{orig}” · showing without “{dropped}”:")),
                        });
                    }
                }
            }

            Some(SearchResult::default())
        }

        /// Full-text search across one project's `conversation.jsonl` and each thread's `transcript.jsonl`
        /// (`threads` should be `(tid, title)` ordered newest-updated first).
        ///
        /// Returns `None` when cancelled early via `is_stale()`.
        pub fn search_project(
            store: &Store,
            slug: &str,
            threads: &[(String, String)],
            query: &str,
            max_hits: usize,
            is_stale: impl Fn() -> bool,
        ) -> Option<SearchResult> {
            if query.trim().is_empty() || max_hits == 0 {
                return Some(SearchResult::default());
            }
            let mut files: Vec<(SearchSource, String)> = Vec::with_capacity(1 + threads.len());
            if is_stale() {
                return None;
            }
            if let Ok(raw) = store.fs().read_to_string(&store.conversation_path(slug))
                && !raw.is_empty()
            {
                files.push((SearchSource::Coordinator, raw));
            }
            for (tid, title) in threads {
                if is_stale() {
                    return None;
                }
                if let Ok(raw) = store.fs().read_to_string(&store.transcript_path(slug, tid))
                    && !raw.is_empty()
                {
                    files.push((SearchSource::Thread { tid: tid.clone(), title: title.clone() }, raw));
                }
            }
            let titles: HashMap<&str, &str> = threads.iter().map(|(id, title)| (id.as_str(), title.as_str())).collect();
            run_passes(
                query,
                max_hits,
                |sub, out| {
                    files.iter().all(|(src, raw)| !is_stale() && scan_raw(raw, src, sub, false, &titles, out, &is_stale))
                },
                |word, out| {
                    let one = [word.to_owned()];
                    files.iter().all(|(src, raw)| !is_stale() && scan_raw(raw, src, &one, true, &titles, out, &is_stale))
                },
            )
        }
    }
}
