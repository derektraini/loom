//! Full-text message search across a project's local JSONL transcripts, bounded Damerau-Levenshtein
//! typo matching, and 14-day half-life frecency tiebreaks for the `⌘K` command palette.

use crate::files::{fold, snippet, strip_markdown_plain, word_boundary_window};
use crate::model::{ConvBody, ConvEntry, Delivery, Item, TranscriptItem, with_card_text};
use crate::store::{Line, Store};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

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

/// Pure in-memory equivalent of [`search_project`] used by the Tour sandbox (`TourSim`) so tour
/// message search never touches disk while keeping identical ranking and fallback notes.
pub fn search_in_memory(
    conv: &[ConvEntry],
    threads: &[(String, String, &[TranscriptItem])],
    query: &str,
    max_hits: usize,
) -> SearchResult {
    let titles: HashMap<&str, &str> = threads.iter().map(|(id, title, _)| (id.as_str(), title.as_str())).collect();
    run_passes(
        query,
        max_hits,
        |sub, out| {
            for entry in conv {
                if let Some((speaker, text)) = extract_conv(entry) {
                    push_exact(&SearchSource::Coordinator, entry.n, entry.ts, speaker, &text, sub, &titles, out);
                }
            }
            for (tid, title, items) in threads {
                let src = SearchSource::Thread { tid: tid.clone(), title: title.clone() };
                for item in *items {
                    if let Some((speaker, text)) = extract_item(item) {
                        push_exact(&src, item.n, item.ts, speaker, &text, sub, &titles, out);
                    }
                }
            }
            true
        },
        |word, out| {
            for entry in conv {
                if let Some((speaker, text)) = extract_conv(entry) {
                    push_typo(&SearchSource::Coordinator, entry.n, entry.ts, speaker, &text, word, &titles, out);
                }
            }
            for (tid, title, items) in threads {
                let src = SearchSource::Thread { tid: tid.clone(), title: title.clone() };
                for item in *items {
                    if let Some((speaker, text)) = extract_item(item) {
                        push_typo(&src, item.n, item.ts, speaker, &text, word, &titles, out);
                    }
                }
            }
            true
        },
    )
    .unwrap_or_default()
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
    use std::sync::atomic::{AtomicUsize, Ordering};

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
}
