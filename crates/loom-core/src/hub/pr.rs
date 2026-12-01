//! Open PR: the opt-in push-and-open path beside the local merge (see `crate::pr`).

use super::{Hub, HubMsg};
use crate::pr::{OpenSpec, PrState, PullRequest};

impl Hub {
    /// Why Open PR cannot run for this thread right now, if it cannot.
    fn pr_refusal(&self, slug: &str, tid: &str) -> Option<String> {
        let p = self.projects.get(slug)?;
        if !p.meta.pull_requests {
            return Some("Pull requests are off for this project. Turn them on in Settings.".into());
        }
        let t = p.threads.get(tid)?;
        if t.archived {
            return Some("An archived attempt has no worktree to push.".into());
        }
        if t.branch.is_none() || t.base.is_none() {
            return Some("This thread has no branch to open a pull request for.".into());
        }
        if p.live.get(tid).is_some_and(|l| l.in_turn) {
            return Some("The thread is still working. Stop it or wait before opening a pull request.".into());
        }
        let facts = self.git_facts(slug, t);
        if facts.dirty {
            return Some("The thread has uncommitted changes; ask it to commit first.".into());
        }
        if facts.ahead == 0 {
            return Some("The thread has no commits to push.".into());
        }
        None
    }

    /// The user pressed Open PR (or Push to PR). Runs off the hub thread.
    pub(crate) fn open_pr(&mut self, slug: &str, tid: &str) {
        if let Some(why) = self.pr_refusal(slug, tid) {
            self.toast(why);
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let (Some(branch), Some(base)) = (t.branch.clone(), t.base.clone()) else { return };
        let now = self.now();
        let body = pr_body(&t.last_report);
        let (tx, s, th) = (self.tx.clone(), slug.to_owned(), tid.to_owned());
        self.emit_pr_note(slug, tid, if t.pr.as_ref().is_some_and(PullRequest::is_live) { "Pushing to the pull request…" } else { "Opening a pull request…" });
        std::thread::spawn(move || {
            let spec = OpenSpec { worktree: std::path::Path::new(&t.cwd), branch: &branch, base: &base, title: &t.title, body: &body, now };
            let result = crate::pr::push_and_open(&spec).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: true, result });
        });
    }

    /// Re-read the thread's PR state. Quiet when there is no PR or pull requests are off.
    pub(crate) fn refresh_pr(&mut self, slug: &str, tid: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        if !p.meta.pull_requests {
            return;
        }
        let Some(t) = p.threads.get(tid) else { return };
        let Some(pr) = t.pr.clone() else { return };
        let (cwd, now) = (t.cwd.clone(), self.now());
        let (tx, s, th) = (self.tx.clone(), slug.to_owned(), tid.to_owned());
        std::thread::spawn(move || {
            let result = crate::pr::status(std::path::Path::new(&cwd), &pr.url, now).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: false, result });
        });
    }

    pub(crate) fn on_pr_done(&mut self, slug: &str, tid: &str, opened: bool, result: Result<PullRequest, String>) {
        let pr = match result {
            Ok(pr) => pr,
            Err(e) => {
                // A refresh failing (offline, signed out) keeps the last known state quietly.
                if opened {
                    self.toast(format!("Pull request not opened: {e}"));
                    self.tr_push(slug, tid, "system", format!("Open PR failed: {e}"), |_| {});
                }
                return;
            }
        };
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let before = t.pr.replace(pr.clone());
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        let same_pr = before.as_ref().is_some_and(|b| b.number == pr.number);
        let line = if opened && same_pr && before.as_ref().is_some_and(PullRequest::is_live) {
            Some(format!("Pushed to pull request #{}: {}", pr.number, pr.url))
        } else if opened {
            Some(format!("Pushed the branch and opened pull request #{}: {}", pr.number, pr.url))
        } else if same_pr && before.as_ref().map(|b| b.state) != Some(pr.state) {
            match pr.state {
                PrState::Merged => Some(format!("Pull request #{} was merged on GitHub. Your local {} has not been updated; Loom never pulls.", pr.number, self.thread_base(slug, tid))),
                PrState::Closed => Some(format!("Pull request #{} was closed without merging.", pr.number)),
                _ => None,
            }
        } else {
            None
        };
        if let Some(line) = line {
            self.tr_push(slug, tid, "system", line, |_| {});
        }
    }

    fn thread_base(&self, slug: &str, tid: &str) -> String {
        self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.base.clone()).unwrap_or_else(|| "base branch".into())
    }

    fn emit_pr_note(&self, slug: &str, tid: &str, text: &str) {
        self.emit(super::UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: text.to_owned() });
    }
}

/// The PR description: the thread's last report, and where it came from.
fn pr_body(report: &str) -> String {
    let report = report.trim();
    if report.is_empty() { "Opened from Loom.".to_owned() } else { format!("{report}\n\n---\nOpened from Loom.") }
}
