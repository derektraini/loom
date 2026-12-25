//! Rune UI adapter over the shared [`loom_core::html_review`] dual-origin HTML review server.

use crate::state::UiState;
use loom_core::html_review::{CommandSink, ResolveContext};
use rune::Tx;
use std::path::Path;
use std::sync::Arc;

pub use loom_core::html_review::{
    HtmlReviewServer, ReviewSession, ServedVersion, extract_html_title, format_bytes,
    inject_content_bridge, is_html_path, read_html_summary, resolve_thread_html,
    sanitize_bidi_and_zw,
};

/// Open `abs` through the ephemeral HTML review server when it is a thread-owned `.html`/`.htm`
/// file in a live session; otherwise open it natively via `tx.open_path`.
pub fn open_artifact_or_path(s: &mut UiState, tx: &mut Tx, abs: &Path, tid_hint: Option<&str>) {
    open_artifact_version(s, tx, abs, tid_hint, None);
}

/// Open `abs` in the HTML review server targeting a specific version `version` when present.
pub fn open_artifact_version(s: &mut UiState, tx: &mut Tx, abs: &Path, tid_hint: Option<&str>, version: Option<u32>) {
    if is_html_path(abs) && !s.harness.fixture {
        let session = resolve_from_ui_state(s, abs, tid_hint);
        if let Some(session) = session
            && let Some(url) = register_on_state(s, session, version)
        {
            if tx.open_url(&url).is_err() {
                tx.copy(url.clone());
                s.toast(format!("Could not open the browser. Copied {url}."));
            }
            return;
        }
    }
    if tx.open_path(abs).is_err() {
        s.toast("Could not open the file.");
    }
}

/// Rewrite a registered Review Bar URL (`/r/<token>/view/<latest>`) to target `version`.
pub fn bar_url_for_version(url: &str, version: Option<u32>) -> String {
    let Some(ver) = version else { return url.to_owned() };
    match url.rsplit_once("/view/") {
        Some((prefix, _)) => format!("{prefix}/view/{ver}"),
        None => url.to_owned(),
    }
}

/// Find the session version whose entry file matches `path`, if any.
pub fn version_matching_path(sess: &ReviewSession, path: &Path) -> Option<u32> {
    let want = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    sess.versions.iter().find_map(|sv| {
        let p = sv.root.join(&sv.entry_rel);
        let real = std::fs::canonicalize(&p).unwrap_or(p);
        (real == want).then_some(sv.version)
    })
}

/// Resolve an HTML path to its thread-owned [`ReviewSession`] without spawning the server.
pub fn resolve_session(s: &UiState, abs: &Path, tid_hint: Option<&str>) -> Option<ReviewSession> {
    is_html_path(abs).then(|| resolve_from_ui_state(s, abs, tid_hint)).flatten()
}

fn resolve_from_ui_state(s: &UiState, abs: &Path, tid_hint: Option<&str>) -> Option<ReviewSession> {
    let slug = s.current.as_deref()?;
    let view = s.views.get(slug)?;
    let repo_paths: Vec<String> = s
        .projects
        .iter()
        .filter(|p| p.slug == slug)
        .flat_map(|p| p.repos.iter().map(|r| r.path.clone()))
        .collect();
    let ctx = ResolveContext {
        home: &s.home,
        slug,
        open_thread: s.open_thread.as_deref(),
        threads: &view.threads,
        library: &view.library,
        repo_paths: &repo_paths,
    };
    resolve_thread_html(&ctx, abs, tid_hint)
}

fn register_on_state(s: &mut UiState, session: ReviewSession, version: Option<u32>) -> Option<String> {
    if s.html_review.is_none() {
        let hub = s.hub.clone()?;
        let sink: CommandSink = Arc::new(move |cmd| hub.send(cmd));
        s.html_review = HtmlReviewServer::spawn(sink).ok();
    }
    let valid_ver = version.filter(|ver| session.versions.iter().any(|sv| sv.version == *ver));
    let (_, _, _, url) = s.html_review.as_ref()?.register(session);
    Some(bar_url_for_version(&url, valid_ver))
}
