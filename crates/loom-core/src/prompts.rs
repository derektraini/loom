//! The prompt library: saved prompts (name, body, optional one-line description), global
//! (`LOOM_HOME/prompts.json`) and per project (`projects/<slug>/prompts.json`), and the fuzzy
//! matcher both composers' picker ranks them with.
//!
//! "Fuzzy" here means: the query is split on whitespace and every word must appear in the
//! prompt's name, description or body as a subsequence of its characters, ignoring case
//! ("rvw tst" finds "Review the tests"). Matches are scored so that contiguous runs, matches at
//! the start of a word and matches in the name rank first; ties keep project prompts before
//! global ones, then sort by name.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub body: String,
    /// One line, optional.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// The longest name and description the library keeps (the body is free-form).
pub const NAME_LIMIT: usize = 80;
pub const DESCRIPTION_LIMIT: usize = 140;

impl Prompt {
    /// Trim and bound a prompt before it is saved: one-line name and description, no empty body.
    /// `None` when it cannot be saved (no name or no body).
    pub fn cleaned(&self) -> Option<Prompt> {
        let one_line = |s: &str, max: usize| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect::<String>();
        let name = one_line(&self.name, NAME_LIMIT);
        let body = self.body.trim().to_owned();
        if name.is_empty() || body.is_empty() {
            return None;
        }
        Some(Prompt { id: self.id.trim().to_owned(), name, body, description: one_line(&self.description, DESCRIPTION_LIMIT) })
    }
}

/// The next free id in a list: `pr-001`, `pr-002`, … (`g-` for global prompts, so an id names
/// its scope and never collides across the two lists).
pub fn next_id(existing: &[Prompt], global: bool) -> String {
    let prefix = if global { "g-" } else { "pr-" };
    let n = existing.iter().filter_map(|p| p.id.strip_prefix(prefix).and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0) + 1;
    format!("{prefix}{n:03}")
}

/// Score one query word against one text, or `None` when its characters do not all appear in
/// order. Higher is better.
pub fn score_word(word: &str, text: &str) -> Option<i32> {
    let hay: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let needle: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Some(0);
    }
    // Greedy from each possible start, keep the best: texts are short (names, a few lines).
    let mut best: Option<i32> = None;
    for start in 0..hay.len() {
        if hay[start] != needle[0] {
            continue;
        }
        let mut score = 0;
        let mut j = 0;
        let mut prev: Option<usize> = None;
        for (i, &c) in hay.iter().enumerate().skip(start) {
            if j < needle.len() && c == needle[j] {
                score += 1;
                if prev.is_some_and(|p| p + 1 == i) {
                    score += 4; // contiguous run
                }
                if i == 0 || !hay[i - 1].is_alphanumeric() {
                    score += 6; // start of a word
                }
                prev = Some(i);
                j += 1;
            }
        }
        // Too spread out to be what was meant ("test" is not in "the user's point").
        if j == needle.len() && prev.is_some_and(|p| p - start < 3 * needle.len() + 3) {
            // Earlier matches rank a little higher; a match inside a long body counts less.
            score -= (start as i32 / 8).min(10);
            best = Some(best.map_or(score, |b: i32| b.max(score)));
        }
    }
    best
}

/// Score a whole query against a prompt: every word must match its name, description or body.
pub fn score(query: &str, p: &Prompt) -> Option<i32> {
    let mut total = 0;
    for word in query.split_whitespace() {
        let fields = [(p.name.as_str(), 3), (p.description.as_str(), 2), (p.body.as_str(), 1)];
        let best = fields.iter().filter_map(|(text, weight)| score_word(word, text).map(|s| s * weight)).max()?;
        total += best;
    }
    Some(total)
}

/// Rank prompts for a query: the indexes of the matches, best first. `project_first` lists how
/// many leading entries are project prompts (they win ties). An empty query keeps every prompt,
/// project ones first, each group by name.
pub fn rank(query: &str, prompts: &[Prompt], project_count: usize) -> Vec<usize> {
    let mut hits: Vec<(i32, usize)> = prompts.iter().enumerate().filter_map(|(i, p)| score(query, p).map(|s| (s, i))).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then((a.1 >= project_count).cmp(&(b.1 >= project_count))).then(prompts[a.1].name.to_lowercase().cmp(&prompts[b.1].name.to_lowercase())).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str, name: &str, description: &str, body: &str) -> Prompt {
        Prompt { id: id.into(), name: name.into(), description: description.into(), body: body.into() }
    }

    #[test]
    fn a_word_matches_as_an_ordered_subsequence_ignoring_case() {
        assert!(score_word("rvw", "Review the diff").is_some());
        assert!(score_word("REV", "review").is_some());
        assert!(score_word("wvr", "Review").is_none(), "order matters");
        assert!(score_word("xyz", "Review").is_none());
        assert!(score_word("rtt", "review the tests").is_some(), "initials across words");
        assert!(score_word("test", "from the user's point of view").is_none(), "too spread out");
        assert_eq!(score_word("", "anything"), Some(0));
    }

    #[test]
    fn contiguous_and_word_start_matches_score_higher() {
        let run = score_word("test", "Write tests").unwrap();
        let scattered = score_word("test", "the estate").unwrap();
        assert!(run > scattered, "{run} vs {scattered}");
        let start = score_word("t", "the tests").unwrap();
        let middle = score_word("e", "the tests").unwrap();
        assert!(start > middle);
    }

    #[test]
    fn every_query_word_must_match_some_field() {
        let review = p("pr-001", "Review the tests", "Ask for a test review", "Read the tests and list gaps.");
        assert!(score("rev tst", &review).is_some());
        assert!(score("review gaps", &review).is_some(), "a word may match the body");
        assert!(score("review deploy", &review).is_none(), "every word has to match");
        assert_eq!(score("", &review), Some(0));
    }

    #[test]
    fn ranking_prefers_name_matches_then_project_prompts_then_name_order() {
        let list = vec![
            p("pr-001", "Changelog entry", "", "Write a changelog entry for the change."),
            p("pr-002", "Explain a failure", "", "Explain why this test fails."),
            p("g-001", "Write tests", "", "Add tests for the change."),
            p("g-002", "Summarize", "One paragraph", "Summarize the thread so far."),
        ];
        // "test": a name match (Write tests) beats a body match (Explain a failure).
        let r = rank("test", &list, 2);
        assert_eq!(r[0], 2, "{r:?}");
        assert!(r.contains(&1) && !r.contains(&3));
        // An empty query lists everything: project prompts first, each group by name.
        assert_eq!(rank("", &list, 2), vec![0, 1, 3, 2]);
        // Nothing matches: nothing listed.
        assert!(rank("kubernetes", &list, 2).is_empty());
    }

    #[test]
    fn a_prompt_is_cleaned_before_saving() {
        let c = p(" pr-001 ", "  Review\nthe   tests ", " one\nline ", "  body  ").cleaned().unwrap();
        assert_eq!((c.id.as_str(), c.name.as_str(), c.description.as_str(), c.body.as_str()), ("pr-001", "Review the tests", "one line", "body"));
        assert!(p("", "", "", "body").cleaned().is_none(), "a name is required");
        assert!(p("", "Name", "", "  ").cleaned().is_none(), "a body is required");
        assert_eq!(p("", &"x".repeat(200), "", "b").cleaned().unwrap().name.chars().count(), NAME_LIMIT);
    }

    #[test]
    fn ids_name_their_scope_and_never_repeat() {
        assert_eq!(next_id(&[], true), "g-001");
        assert_eq!(next_id(&[], false), "pr-001");
        let list = vec![p("pr-001", "a", "", "b"), p("pr-007", "a", "", "b"), p("g-009", "a", "", "b")];
        assert_eq!(next_id(&list, false), "pr-008");
    }
}
