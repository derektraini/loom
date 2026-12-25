//! The one truncation component. Every text the app cuts short is cut here, in one of exactly
//! three modes (`scripts/check_truncation.py` keeps it that way):
//!
//! - [`middle`]: values that differ at the end (branch names, session ids, paths, file names).
//!   "…" replaces the middle, so both the head and the distinguishing tail stay readable.
//! - [`end`]: previews (thread subtitles, prompt descriptions, queued messages, checkpoint
//!   summaries). One line by default, [`end_lines`] for a short clamp of a few lines.
//! - [`wrap`]: identity text in its own detail surface (the thread title in its header). It
//!   wraps to two lines and only past those ends with "…".
//!
//! Whatever is cut carries its whole value as a tooltip, shown only while the text is actually
//! cut (`help_when_truncated`), so a value that fits never grows a redundant tooltip. Nothing
//! here clips by character count: the component cuts to the room the layout gives it.
//!
//! One exception: a thread's title ([`thread_title`]) always has a tooltip ("Fix the flaky test ·
//! t-0025"), because the app draws a thread by its title and never by its id. Long prompt previews
//! use [`cut_plain`] to omit the hover tooltip so hovering never spawns a giant prompt window.
//!
//! [`display_path`] is the one way a path is shown: relative to the project root that holds it,
//! with the home folder as `~` outside every root.

use rune::El;

/// The three ways a text may be cut short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One line, "…" in the middle.
    Middle,
    /// At most this many lines (1 for a single line), "…" at the end.
    End(usize),
    /// Two wrapped lines, "…" ending the second.
    Wrap,
}

/// The lines identity text wraps to before it is cut.
pub const WRAP_LINES: usize = 2;

/// Cut `el` (a text element) in `mode` without attaching a hover tooltip.
pub fn cut_plain(el: El, mode: Mode) -> El {
    match mode {
        Mode::Middle => el.truncate_middle(),
        Mode::End(0 | 1) => el.truncate(),
        Mode::End(n) => el.max_lines(n),
        Mode::Wrap => el.max_lines(WRAP_LINES),
    }
}

/// Cut `el` (a text element) in `mode`, with `full` as its tooltip while it is cut.
pub fn cut(el: El, mode: Mode, full: impl Into<String>) -> El { cut_plain(el, mode).help_when_truncated(full) }

/// [`Mode::Middle`]: one line with "…" in the middle; the full value as tooltip.
pub fn middle(el: El, full: impl Into<String>) -> El { cut(el, Mode::Middle, full) }

/// [`Mode::End`] on one line: "…" at the end; the full value as tooltip.
pub fn end(el: El, full: impl Into<String>) -> El { cut(el, Mode::End(1), full) }

/// [`Mode::End`] clamped to `lines` lines.
pub fn end_lines(el: El, full: impl Into<String>, lines: usize) -> El { cut(el, Mode::End(lines), full) }

/// [`Mode::Wrap`]: two lines, then "…"; the full value as tooltip.
pub fn wrap(el: El, full: impl Into<String>) -> El { cut(el, Mode::Wrap, full) }

/// A thread's title where the app names the thread with it: cut in `mode` like any text, with a
/// tooltip that is always there and holds the whole title and the id ([`thread_help`]).
pub fn thread_title(el: El, mode: Mode, title: &str, id: &str) -> El { cut_with_help(el, mode, thread_help(title, id)) }

/// Cut `el` in `mode` with `help` as a tooltip that is always there, for text whose tooltip says
/// more than its own words (a heading that names a thread, with the thread's id).
pub fn cut_with_help(el: El, mode: Mode, help: impl Into<String>) -> El { cut_plain(el, mode).help(help) }

/// The tooltip of a thread's title: "<title> · <id>".
pub fn thread_help(title: &str, id: &str) -> String {
    format!("{title} · {id}")
}

/// Collapse whitespace and bound a long plain-text preview/tooltip to `max_chars` at a word
/// boundary with `…` so AX trees and hover tooltips never dump multi-KB raw prompts (F19).
pub fn cap_words(raw: &str, max_chars: usize) -> String {
    let flat = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((cut_at, _)) = (max_chars > 0).then(|| flat.char_indices().nth(max_chars)).flatten() else {
        return if max_chars == 0 { String::new() } else { flat };
    };
    let end = flat[..cut_at].rfind(' ').filter(|&sp| sp >= cut_at / 2).unwrap_or(cut_at);
    format!("{}…", flat[..end].trim_end())
}

/// A folder paths are shown relative to: a repository of the project (with its name, which
/// prefixes what is under it when the project has more than one) or a thread's worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub path: String,
    pub name: Option<String>,
}

impl Root {
    pub fn new(path: impl Into<String>, name: Option<String>) -> Root {
        Root { path: path.into().trim_end_matches('/').to_owned(), name }
    }

    /// What the root itself is called on screen: its name, or its folder's.
    fn called(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.path.rsplit('/').next().unwrap_or(&self.path).to_owned())
    }
}

/// The roots of a project: its repositories. Their names prefix the paths under them only when
/// there is more than one (one repository is what the project already establishes).
pub fn project_roots(p: &loom_core::model::Project) -> Vec<Root> {
    let named = p.repos.len() > 1;
    p.repos.iter().filter(|r| !r.path.is_empty()).map(|r| Root::new(r.path.clone(), named.then(|| r.name.clone()))).collect()
}

/// The roots a thread's paths are shown against: its worktree first (unnamed: the thread is
/// its own context), then the project's repositories.
pub fn thread_roots(p: Option<&loom_core::model::Project>, cwd: &str) -> Vec<Root> {
    let mut roots = vec![];
    if cwd.starts_with('/') {
        roots.push(Root::new(cwd, None));
    }
    for r in p.map(project_roots).unwrap_or_default() {
        if !roots.iter().any(|x| x.path == r.path) {
            roots.push(r);
        }
    }
    roots
}

/// The user's home folder as paths are abbreviated against it. Fixture scenes use the
/// fixtures' own home so their renders do not depend on the machine.
pub fn home(fixture: bool) -> String {
    if fixture { "/Users/you".to_owned() } else { std::env::var("HOME").unwrap_or_default().trim_end_matches('/').to_owned() }
}

fn boundary_before(text: &str, at: usize) -> bool {
    at == 0 || text[..at].chars().next_back().is_some_and(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '=' | '(' | '[' | ':' | ','))
}

/// What follows a root's path in the text: the root itself ends there, or a path under it
/// continues with '/'. Anything else (`/a/store` inside `/a/storefront`) is not this root.
enum After {
    End,
    Under,
}

fn after(text: &str, end: usize) -> Option<After> {
    match text[end..].chars().next() {
        None => Some(After::End),
        Some('/') => Some(After::Under),
        Some(c) if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') => None,
        Some(_) => Some(After::End),
    }
}

/// A path, or a tool-detail string that contains paths, as the app shows it: each path under a
/// root becomes relative to that root (the deepest root that holds it wins; a named root
/// prefixes its name; the root itself reads as its name or folder name), and a path outside
/// every root has the home folder abbreviated to `~`. Other text is left as it is.
pub fn display_path(text: &str, roots: &[Root], home: &str) -> String {
    let mut roots: Vec<&Root> = roots.iter().filter(|r| r.path.len() > 1).collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.path.len()));
    let home = home.trim_end_matches('/');
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'scan: while i < text.len() {
        if text.as_bytes()[i] == b'/' && boundary_before(text, i) {
            for r in &roots {
                if text[i..].starts_with(r.path.as_str()) {
                    let end = i + r.path.len();
                    match after(text, end) {
                        Some(After::Under) if end + 1 < text.len() && !text[end + 1..].starts_with(char::is_whitespace) => {
                            if let Some(n) = &r.name {
                                out.push_str(n);
                                out.push('/');
                            }
                            i = end + 1;
                            continue 'scan;
                        }
                        Some(_) => {
                            out.push_str(&r.called());
                            i = if text[end..].starts_with('/') { end + 1 } else { end };
                            continue 'scan;
                        }
                        None => {}
                    }
                }
            }
            if home.len() > 1 && text[i..].starts_with(home) && after(text, i + home.len()).is_some() {
                out.push('~');
                i += home.len();
                continue;
            }
        }
        let Some(c) = text[i..].chars().next() else { break };
        out.push(c);
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/you";

    fn wt() -> Vec<Root> {
        vec![Root::new("/Users/you/.loom/worktrees/checkout/t-0001-fix", None), Root::new("/Users/you/Developer/storefront", None)]
    }

    #[test]
    fn paths_under_a_root_are_relative_to_it() {
        let r = wt();
        assert_eq!(display_path("/Users/you/.loom/worktrees/checkout/t-0001-fix/src/cart/total.ts", &r, HOME), "src/cart/total.ts");
        assert_eq!(display_path("/Users/you/Developer/storefront/docs/notes.md", &r, HOME), "docs/notes.md");
        // The deepest root wins when one holds the other.
        let nested = vec![Root::new("/w", None), Root::new("/w/sub", Some("sub".into()))];
        assert_eq!(display_path("/w/sub/a.rs", &nested, HOME), "sub/a.rs");
        assert_eq!(display_path("/w/b.rs", &nested, HOME), "b.rs");
    }

    #[test]
    fn a_named_root_prefixes_its_name_and_the_root_itself_reads_as_its_name() {
        let r = vec![Root::new("/Users/you/Developer/storefront", Some("storefront".into())), Root::new("/Users/you/Developer/api/", Some("api".into()))];
        assert_eq!(display_path("/Users/you/Developer/api/src/main.rs", &r, HOME), "api/src/main.rs");
        assert_eq!(display_path("/Users/you/Developer/storefront", &r, HOME), "storefront");
        assert_eq!(display_path("/Users/you/Developer/storefront/", &r, HOME), "storefront");
        // An unnamed root reads as its folder name.
        assert_eq!(display_path("/Users/you/Developer/storefront", &wt(), HOME), "storefront");
    }

    #[test]
    fn outside_every_root_the_home_folder_is_a_tilde() {
        let r = wt();
        assert_eq!(display_path("/Users/you/Library/Application Support/x.json", &r, HOME), "~/Library/Application Support/x.json");
        assert_eq!(display_path("/Users/you", &r, HOME), "~");
        assert_eq!(display_path("/etc/hosts", &r, HOME), "/etc/hosts");
        // A different user's folder that merely starts the same is not home.
        assert_eq!(display_path("/Users/younger/x", &r, HOME), "/Users/younger/x");
    }

    #[test]
    fn paths_inside_a_tool_detail_are_rewritten_and_the_rest_is_kept() {
        let r = wt();
        assert_eq!(display_path("cat /Users/you/Developer/storefront/a.txt | wc -l", &r, HOME), "cat a.txt | wc -l");
        assert_eq!(display_path("rg -n total --glob=/Users/you/Developer/storefront/src", &r, HOME), "rg -n total --glob=src");
        assert_eq!(display_path("cd \"/Users/you/Developer/storefront\" && ls", &r, HOME), "cd \"storefront\" && ls");
        assert_eq!(display_path("pnpm vitest run cart", &r, HOME), "pnpm vitest run cart");
        // A root that is only a prefix of a longer folder name is not that root.
        assert_eq!(display_path("/Users/you/Developer/storefront-old/a", &r, HOME), "~/Developer/storefront-old/a");
        // Not at a word boundary: left alone.
        assert_eq!(display_path("x/Users/you/Developer/storefront/a", &r, HOME), "x/Users/you/Developer/storefront/a");
    }

    #[test]
    fn exactly_three_modes() {
        // The enum is the contract: a fourth mode is a design change, not a call site's choice.
        let all = [Mode::Middle, Mode::End(1), Mode::Wrap];
        assert_eq!(all.len(), 3);
        let _ = |m: Mode| match m {
            Mode::Middle | Mode::End(_) | Mode::Wrap => (),
        };
    }
}
