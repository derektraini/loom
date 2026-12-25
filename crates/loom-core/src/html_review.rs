//! Ephemeral pure-stdlib dual-origin (`127.0.0.1:0` bar + `127.0.0.1:0` content) HTML review server.
//!
//! Untrusted prototype HTML runs exclusively on `content_port` under a strict CSP (`connect-src 'none'`,
//! `form-action 'none'`, `frame-ancestors http://127.0.0.1:{bar_port}`) with zero access to the
//! review bar's origin, `send_token`, `sessionStorage`, or `/send` endpoint. Loom's trusted review
//! shell and Shadow-DOM bar run on `bar_port`, communicate with the prototype iframe(s) solely via
//! origin-checked `postMessage`, sanitize feedback authoritatively in Rust (`sanitize_bidi_and_zw`),
//! and dispatch `Command::Send` (`SendMode::Queue`) directly to the owning thread.

use crate::hub::{Command, SendMode, Target};
use crate::model::{LibItem, ThreadMeta, Workspace};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BAR_JS: &str = include_str!("html_review_bar.js");
const BRIDGE_JS: &str = include_str!("html_review_bridge.js");
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_SESSIONS: usize = 64;
const MAX_CONCURRENT_CONNS: usize = 32;
const IO_TIMEOUT: Duration = Duration::from_millis(250);

/// Callback that dispatches a Hub [`Command`] from the loopback HTTP thread.
pub type CommandSink = Arc<dyn Fn(Command) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct ServedVersion {
    pub version: u32,
    pub turn: u32,
    /// Directory root from which relative assets for this version may be served.
    pub root: PathBuf,
    /// Relative path of the primary HTML document inside `root`.
    pub entry_rel: String,
    pub added: i64,
    pub sha_short: String,
    /// When `Some`, only these normalized relative paths may be served (confines work-folder opens
    /// strictly to the clicked HTML file so sibling source/secrets can never be read).
    pub allowed_rels: Option<HashSet<String>>,
}

#[derive(Clone, Debug)]
pub struct ReviewSession {
    pub slug: String,
    pub tid: String,
    pub thread_title: String,
    pub artifact_name: String,
    /// Ordered oldest-first (`v1..vN`).
    pub versions: Vec<ServedVersion>,
    /// Client-generated `batch_id`s already queued (idempotency guard).
    pub seen_batches: HashSet<String>,
}

#[derive(Clone)]
struct RegisteredSession {
    view_token: String,
    content_token: String,
    send_token: String,
    session: ReviewSession,
}

struct SessionStore {
    by_view: HashMap<String, RegisteredSession>,
    by_content: HashMap<String, String>,
    by_send: HashMap<String, String>,
    order: VecDeque<String>,
}

impl SessionStore {
    fn new() -> Self {
        Self { by_view: HashMap::new(), by_content: HashMap::new(), by_send: HashMap::new(), order: VecDeque::new() }
    }

    fn insert(&mut self, reg: RegisteredSession) {
        let vt = reg.view_token.clone();
        self.by_content.insert(reg.content_token.clone(), vt.clone());
        self.by_send.insert(reg.send_token.clone(), vt.clone());
        self.by_view.insert(vt.clone(), reg);
        self.order.push_back(vt);
        while self.by_view.len() > MAX_SESSIONS {
            let Some(old_vt) = self.order.pop_front() else { break };
            if let Some(old) = self.by_view.remove(&old_vt) {
                self.by_content.remove(&old.content_token);
                self.by_send.remove(&old.send_token);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ServerPorts {
    bar: u16,
    content: u16,
}

pub struct HtmlReviewServer {
    ports: ServerPorts,
    sessions: Arc<Mutex<SessionStore>>,
    stop: Arc<AtomicBool>,
    bar_join: Option<std::thread::JoinHandle<()>>,
    content_join: Option<std::thread::JoinHandle<()>>,
}

impl HtmlReviewServer {
    /// Bind two ephemeral loopback listeners (`bar_port` + `content_port`) and spawn both loops.
    pub fn spawn(sink: CommandSink) -> std::io::Result<Self> {
        let bar_listener = TcpListener::bind(("127.0.0.1", 0))?;
        let content_listener = TcpListener::bind(("127.0.0.1", 0))?;
        let ports = ServerPorts { bar: bar_listener.local_addr()?.port(), content: content_listener.local_addr()?.port() };
        let sessions = Arc::new(Mutex::new(SessionStore::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let ctx = ServerCtx { ports, sessions: Arc::clone(&sessions), sink, stop: Arc::clone(&stop), active: Arc::new(AtomicUsize::new(0)) };
        let bar_join = spawn_loop("loom-html-bar", bar_listener, OriginRole::Bar, ctx.clone())?;
        let content_join = spawn_loop("loom-html-content", content_listener, OriginRole::Content, ctx)?;
        Ok(Self { ports, sessions, stop, bar_join: Some(bar_join), content_join: Some(content_join) })
    }

    pub fn bar_port(&self) -> u16 {
        self.ports.bar
    }

    pub fn content_port(&self) -> u16 {
        self.ports.content
    }

    /// Register a review session and return `(view_token, content_token, send_token, latest_bar_url)`.
    pub fn register(&self, session: ReviewSession) -> (String, String, String, String) {
        let (view_token, content_token, send_token) = (random_token_128(), random_token_128(), random_token_128());
        let latest_ver = session.versions.last().map_or(1, |v| v.version);
        let url = format!("http://127.0.0.1:{}/r/{view_token}/view/{latest_ver}", self.ports.bar);
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(RegisteredSession {
            view_token: view_token.clone(),
            content_token: content_token.clone(),
            send_token: send_token.clone(),
            session,
        });
        (view_token, content_token, send_token, url)
    }

    /// Signal both accept loops to stop and join their threads cleanly.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.ports.bar));
        let _ = TcpStream::connect(("127.0.0.1", self.ports.content));
        if let Some(j) = self.bar_join.take() { let _ = j.join(); }
        if let Some(j) = self.content_join.take() { let _ = j.join(); }
    }
}

impl Drop for HtmlReviewServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Authoritative Unicode bidi, zero-width, control, and Unicode Tag sanitizer.
pub fn sanitize_bidi_and_zw(input: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut stripped = 0usize;
    for ch in input.chars() {
        if is_invisible_or_bidi(ch) { stripped += 1; } else { out.push(ch); }
    }
    (out, stripped)
}

fn is_invisible_or_bidi(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0000..=0x0008 | 0x000B..=0x000C | 0x000E..=0x001F | 0x007F..=0x009F | 0x00AD | 0x034F
            | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x2069
            | 0xFEFF | 0xE0000..=0xE007F
    )
}

/// True when `path` ends with `.html` or `.htm` (case-insensitive).
pub fn is_html_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

/// Plain-data snapshot of the current project needed to resolve a thread-owned HTML artifact.
pub struct ResolveContext<'a> {
    pub home: &'a Path,
    pub slug: &'a str,
    pub open_thread: Option<&'a str>,
    pub threads: &'a [ThreadMeta],
    pub library: &'a [LibItem],
    pub repo_paths: &'a [String],
}

/// Resolve whether `abs` is a thread-owned HTML artifact or a private thread workspace HTML file.
pub fn resolve_thread_html(ctx: &ResolveContext<'_>, abs: &Path, tid_hint: Option<&str>) -> Option<ReviewSession> {
    if !abs.is_file() { return None; }
    let lib_dir = ctx.home.join("projects").join(ctx.slug).join("library");
    let abs_real = fs::canonicalize(abs).unwrap_or_else(|_| abs.to_path_buf());
    if let Some(sess) = resolve_from_library(ctx, &lib_dir, abs, &abs_real) {
        return Some(sess);
    }
    if let Some(sess) = resolve_from_outbox(ctx, &lib_dir, abs, &abs_real, tid_hint) {
        return Some(sess);
    }
    resolve_from_thread_cwd(ctx, abs, &abs_real, tid_hint)
}

fn thread_title_for(threads: &[ThreadMeta], tid: &str) -> String {
    threads.iter().find(|t| t.id == tid).map(|t| t.title.clone()).unwrap_or_else(|| tid.to_owned())
}

fn build_library_session(ctx: &ResolveContext<'_>, lib_dir: &Path, it: &LibItem, tid: &str) -> Option<ReviewSession> {
    let prefix = format!("artifacts/{tid}/");
    let entry_rel = it.path.strip_prefix(&prefix)?.to_owned();
    let artifact_name = Path::new(&entry_rel).file_name().and_then(|n| n.to_str()).unwrap_or(&entry_rel).to_owned();
    // Union versions across this thread's library items so asset-only turns (e.g. CSS/JS changes
    // carried over into versions/vN/) stay reachable when opening the latest HTML.
    let mut by_ver: std::collections::BTreeMap<u32, (u32, i64, String)> = std::collections::BTreeMap::new();
    for v in &it.versions {
        by_ver.insert(v.version, (v.turn, v.added, v.sha256.chars().take(8).collect()));
    }
    for sib in ctx.library.iter().filter(|i| i.thread.as_deref() == Some(tid)) {
        for v in &sib.versions {
            by_ver.entry(v.version).or_insert_with(|| (v.turn, v.added, it.sha256.chars().take(8).collect()));
        }
    }
    let mut versions: Vec<ServedVersion> = by_ver
        .into_iter()
        .filter_map(|(version, (turn, added, sha_short))| {
            let v_root = lib_dir.join("artifacts").join(tid).join("versions").join(format!("v{version}"));
            v_root.join(&entry_rel).is_file().then(|| ServedVersion {
                version,
                turn,
                root: v_root,
                entry_rel: entry_rel.clone(),
                added,
                sha_short,
                allowed_rels: None,
            })
        })
        .collect();
    if versions.is_empty() {
        let root = lib_dir.join("artifacts").join(tid);
        if !root.join(&entry_rel).is_file() { return None; }
        versions.push(ServedVersion { version: 1, turn: 1, root, entry_rel, added: it.added, sha_short: it.sha256.chars().take(8).collect(), allowed_rels: None });
    }
    Some(ReviewSession { slug: ctx.slug.to_owned(), tid: tid.to_owned(), thread_title: thread_title_for(ctx.threads, tid), artifact_name, versions, seen_batches: HashSet::new() })
}

fn resolve_from_library(ctx: &ResolveContext<'_>, lib_dir: &Path, abs: &Path, abs_real: &Path) -> Option<ReviewSession> {
    for it in ctx.library {
        let Some(tid) = it.thread.as_deref() else { continue };
        let item_abs = lib_dir.join(&it.path);
        let hit_latest = item_abs == abs || fs::canonicalize(&item_abs).is_ok_and(|p| p == abs_real);
        let hit_ver = !hit_latest && it.versions.iter().any(|v| {
            let v_abs = lib_dir.join(&v.path);
            v_abs == abs || fs::canonicalize(&v_abs).is_ok_and(|p| p == abs_real)
        });
        if hit_latest || hit_ver {
            return build_library_session(ctx, lib_dir, it, tid);
        }
    }
    None
}

fn resolve_from_outbox(ctx: &ResolveContext<'_>, lib_dir: &Path, abs: &Path, abs_real: &Path, tid_hint: Option<&str>) -> Option<ReviewSession> {
    let store = crate::store::Store::new(ctx.home.to_path_buf());
    let mut tids: Vec<&str> = Vec::new();
    for h in [tid_hint, ctx.open_thread].into_iter().flatten() {
        if !tids.contains(&h) { tids.push(h); }
    }
    for t in ctx.threads {
        if !tids.contains(&t.id.as_str()) { tids.push(&t.id); }
    }
    for tid in tids {
        let outbox = store.outbox_dir(ctx.slug, tid);
        let outbox_real = fs::canonicalize(&outbox).unwrap_or(outbox);
        let Ok(rel) = abs_real.strip_prefix(&outbox_real) else { continue };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if safe_rel_path(&rel_str).is_none() { continue; }
        let expected_lib = format!("artifacts/{tid}/{rel_str}");
        if let Some(it) = ctx.library.iter().find(|i| i.path == expected_lib && i.thread.as_deref() == Some(tid))
            && let Some(sess) = build_library_session(ctx, lib_dir, it, tid)
        {
            return Some(sess);
        }
        let turn = ctx.threads.iter().find(|t| t.id == tid).map_or(1, |t| t.turns.max(1));
        let artifact_name = abs.file_name().and_then(|n| n.to_str()).unwrap_or(&rel_str).to_owned();
        return Some(ReviewSession {
            slug: ctx.slug.to_owned(),
            tid: tid.to_owned(),
            thread_title: thread_title_for(ctx.threads, tid),
            artifact_name,
            versions: vec![ServedVersion { version: 1, turn, root: outbox_real, entry_rel: rel_str, added: file_mtime(abs), sha_short: String::new(), allowed_rels: None }],
            seen_batches: HashSet::new(),
        });
    }
    None
}

/// Only intercept a work-folder/worktree HTML file when we have an explicit `tid_hint`, that
/// thread owns a private workspace (Worktree or Research, not shared InRepo/repo root), and confine
/// serving strictly to the single clicked HTML file (`allowed_rels`) so unrelated files stay unreadable.
fn resolve_from_thread_cwd(ctx: &ResolveContext<'_>, abs: &Path, abs_real: &Path, tid_hint: Option<&str>) -> Option<ReviewSession> {
    let tid = tid_hint?;
    let t: &ThreadMeta = ctx.threads.iter().find(|t| t.id == tid)?;
    if t.cwd.is_empty() || !matches!(t.workspace, Workspace::Worktree { .. } | Workspace::Research) {
        return None;
    }
    let cwd_real = fs::canonicalize(Path::new(&t.cwd)).unwrap_or_else(|_| PathBuf::from(&t.cwd));
    // Never intercept shared project repo roots or folders shared by multiple threads.
    let is_repo_root = ctx.repo_paths.iter().any(|r| fs::canonicalize(Path::new(r)).unwrap_or_else(|_| PathBuf::from(r)) == cwd_real);
    let shared_cwd = ctx.threads.iter().filter(|o| o.id != t.id && !o.cwd.is_empty()).any(|o| {
        fs::canonicalize(Path::new(&o.cwd)).unwrap_or_else(|_| PathBuf::from(&o.cwd)) == cwd_real
    });
    if is_repo_root || shared_cwd || !abs_real.starts_with(&cwd_real) {
        return None;
    }
    let parent_real = abs_real.parent()?.to_path_buf();
    let file_name = abs.file_name()?.to_str()?.to_owned();
    safe_rel_path(&file_name)?;
    let mut allowed = HashSet::new();
    allowed.insert(file_name.clone());
    if let Ok(html) = fs::read_to_string(abs_real) {
        for rel in referenced_static_web_assets(&html) {
            if let Ok(real) = fs::canonicalize(parent_real.join(&rel)) && real.starts_with(&parent_real) && real.is_file() {
                allowed.insert(rel);
            }
        }
    }
    Some(ReviewSession {
        slug: ctx.slug.to_owned(),
        tid: t.id.clone(),
        thread_title: t.title.clone(),
        artifact_name: file_name.clone(),
        versions: vec![ServedVersion { version: 1, turn: t.turns.max(1), root: parent_real, entry_rel: file_name, added: file_mtime(abs), sha_short: String::new(), allowed_rels: Some(allowed) }],
        seen_batches: HashSet::new(),
    })
}

/// Extract safe relative static web-asset paths referenced via `href="..."`/`src="..."` in `html`,
/// allowing only static asset extensions so multi-file work-folder prototypes render while
/// unrelated source/secrets/JSON files remain strictly blocked (`403`).
fn referenced_static_web_assets(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for attr in ["href=", "src="] {
        let mut pos = 0;
        while let Some(found) = lower[pos..].find(attr) {
            let start = pos + found + attr.len();
            pos = start;
            let Some(&q) = bytes.get(start) else { break };
            if q != b'"' && q != b'\'' { continue; }
            let val_start = start + 1;
            let Some(end) = html[val_start..].find(q as char) else { break };
            let raw = html[val_start..val_start + end].trim();
            pos = val_start + end + 1;
            if raw.is_empty() || raw.contains("://") || raw.starts_with("//") || raw.starts_with('#') || raw.starts_with("data:") {
                continue;
            }
            let clean = raw.split(['?', '#']).next().unwrap_or("");
            if let Some(rel) = safe_rel_path(clean) && is_static_web_asset(&rel) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

fn is_static_web_asset(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(e.to_ascii_lowercase().as_str(), "css" | "js" | "mjs" | "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "woff" | "woff2" | "ico")
    })
}

fn file_mtime(path: &Path) -> i64 {
    fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Clone, Copy)]
enum OriginRole {
    Bar,
    Content,
}

#[derive(Clone)]
struct ServerCtx {
    ports: ServerPorts,
    sessions: Arc<Mutex<SessionStore>>,
    sink: CommandSink,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
}

fn spawn_loop(name: &str, listener: TcpListener, role: OriginRole, ctx: ServerCtx) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(move || {
        for conn in listener.incoming() {
            if ctx.stop.load(Ordering::SeqCst) { break; }
            let Ok(stream) = conn else { continue };
            if ctx.active.load(Ordering::Relaxed) >= MAX_CONCURRENT_CONNS {
                let mut s = stream;
                let _ = write_response(&mut s, Response::text(503, "Service Unavailable", "busy"), None);
                continue;
            }
            ctx.active.fetch_add(1, Ordering::Relaxed);
            let c = ctx.clone();
            if std::thread::Builder::new()
                .name("loom-html-req".into())
                .spawn(move || {
                    handle_connection(stream, c.ports, role, &c.sessions, &c.sink);
                    c.active.fetch_sub(1, Ordering::Relaxed);
                })
                .is_err()
            {
                ctx.active.fetch_sub(1, Ordering::Relaxed);
            }
        }
    })
}

struct Request {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn text(status: u16, reason: &'static str, msg: &str) -> Self {
        Self { status, reason, content_type: "text/plain; charset=utf-8", body: msg.as_bytes().to_vec() }
    }
    fn json(status: u16, reason: &'static str, value: &serde_json::Value) -> Self {
        Self { status, reason, content_type: "application/json; charset=utf-8", body: serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()) }
    }
    fn bytes(content_type: &'static str, body: Vec<u8>) -> Self {
        Self { status: 200, reason: "OK", content_type, body }
    }
}

fn handle_connection(mut stream: TcpStream, ports: ServerPorts, role: OriginRole, sessions: &Arc<Mutex<SessionStore>>, sink: &CommandSink) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let csp = match role {
        OriginRole::Bar => format!(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-src http://127.0.0.1:{}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ports.content
        ),
        OriginRole::Content => format!(
            "default-src 'self' 'unsafe-inline' data: blob:; connect-src 'none'; form-action 'none'; base-uri 'self'; frame-ancestors http://127.0.0.1:{}",
            ports.bar
        ),
    };
    let resp = match read_request(&mut stream) {
        Ok(req) => match role {
            OriginRole::Bar => route_bar(&req, ports, sessions, sink),
            OriginRole::Content => route_content(&req, ports, sessions),
        },
        Err(resp) => resp,
    };
    let xfo = match role { OriginRole::Bar => Some("DENY"), OriginRole::Content => None };
    let _ = write_response(&mut stream, resp, Some((&csp, xfo)));
}

fn read_request(stream: &mut TcpStream) -> Result<Request, Response> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos; }
        if buf.len() >= MAX_HEADER_BYTES { return Err(Response::text(431, "Request Header Fields Too Large", "headers too large")); }
        let n = read_chunk(stream, &mut tmp)?;
        if n == 0 { return Err(Response::text(400, "Bad Request", "incomplete request")); }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = std::str::from_utf8(&buf[..header_end]).map_err(|_| Response::text(400, "Bad Request", "invalid utf-8 headers"))?;
    let mut lines = head.split("\r\n");
    let req_line = lines.next().ok_or_else(|| Response::text(400, "Bad Request", "missing request line"))?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or_else(|| Response::text(400, "Bad Request", "missing method"))?.to_owned();
    let target = parts.next().ok_or_else(|| Response::text(400, "Bad Request", "missing target"))?.to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let body = read_body(stream, &headers, &buf[header_end + 4..])?;
    Ok(Request { method, target, headers, body })
}

fn read_body(stream: &mut TcpStream, headers: &HashMap<String, String>, initial: &[u8]) -> Result<Vec<u8>, Response> {
    let Some(cl) = headers.get("content-length") else { return Ok(Vec::new()) };
    let len: usize = cl.parse().map_err(|_| Response::text(400, "Bad Request", "invalid content-length"))?;
    if len > MAX_BODY_BYTES { return Err(Response::text(413, "Payload Too Large", "body exceeds 64 KiB")); }
    let mut body = Vec::with_capacity(len);
    body.extend_from_slice(&initial[..initial.len().min(len)]);
    let mut tmp = [0u8; 4096];
    while body.len() < len {
        let want = (len - body.len()).min(tmp.len());
        let n = read_chunk(stream, &mut tmp[..want])?;
        if n == 0 { return Err(Response::text(400, "Bad Request", "truncated body")); }
        body.extend_from_slice(&tmp[..n]);
    }
    Ok(body)
}

fn read_chunk(stream: &mut TcpStream, dst: &mut [u8]) -> Result<usize, Response> {
    for _ in 0..8 {
        match stream.read(dst) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(_) => return Err(Response::text(400, "Bad Request", "read error")),
        }
    }
    Err(Response::text(408, "Request Timeout", "request timed out"))
}

fn write_response(stream: &mut TcpStream, resp: Response, sec: Option<(&str, Option<&str>)>) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        resp.status, resp.reason, resp.content_type, resp.body.len()
    );
    if let Some((csp, xfo)) = sec {
        head.push_str(&format!("Content-Security-Policy: {csp}\r\n"));
        if let Some(x) = xfo { head.push_str(&format!("X-Frame-Options: {x}\r\n")); }
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)?;
    stream.flush()
}

fn route_bar(req: &Request, ports: ServerPorts, sessions: &Arc<Mutex<SessionStore>>, sink: &CommandSink) -> Response {
    if req.headers.get("host").map(String::as_str) != Some(format!("127.0.0.1:{}", ports.bar).as_str()) {
        return Response::text(403, "Forbidden", "invalid host");
    }
    let (path, query) = req.target.split_once('?').unwrap_or((req.target.as_str(), ""));
    let Some(rest) = path.strip_prefix("/r/") else { return Response::text(404, "Not Found", "not found") };
    let Some((token, tail)) = rest.split_once('/') else { return Response::text(404, "Not Found", "not found") };
    if token.len() != 32 { return Response::text(403, "Forbidden", "invalid token"); }
    match (req.method.as_str(), tail) {
        ("POST", "send") => handle_send(req, ports.bar, token, sessions, sink),
        ("GET", "compare") => handle_bar_compare(token, query, ports, sessions),
        ("GET", t) if t.starts_with("view/") => handle_bar_view(token, &t[5..], ports, sessions),
        ("GET" | "POST", _) => Response::text(404, "Not Found", "not found"),
        _ => Response::text(405, "Method Not Allowed", "method not allowed"),
    }
}

fn route_content(req: &Request, ports: ServerPorts, sessions: &Arc<Mutex<SessionStore>>) -> Response {
    if req.headers.get("host").map(String::as_str) != Some(format!("127.0.0.1:{}", ports.content).as_str()) {
        return Response::text(403, "Forbidden", "invalid host");
    }
    if req.method != "GET" { return Response::text(405, "Method Not Allowed", "method not allowed"); }
    let (path, _) = req.target.split_once('?').unwrap_or((req.target.as_str(), ""));
    let Some(rest) = path.strip_prefix("/c/") else { return Response::text(404, "Not Found", "not found") };
    let Some((token, tail)) = rest.split_once('/') else { return Response::text(404, "Not Found", "not found") };
    if token.len() != 32 { return Response::text(403, "Forbidden", "invalid token"); }
    let Some(ver_and_rel) = tail.strip_prefix("v/") else { return Response::text(404, "Not Found", "not found") };
    handle_content_asset(token, ver_and_rel, ports, sessions)
}

fn handle_bar_view(view_token: &str, ver_str: &str, ports: ServerPorts, sessions: &Arc<Mutex<SessionStore>>) -> Response {
    let Ok(ver_num) = ver_str.parse::<u32>() else { return Response::text(400, "Bad Request", "invalid version") };
    let reg = {
        let store = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = lookup_by_view(&store, view_token) else { return Response::text(403, "Forbidden", "unknown session") };
        r.clone()
    };
    let Some(ver) = reg.session.versions.iter().find(|v| v.version == ver_num) else { return Response::text(404, "Not Found", "version not found") };
    let manifest = build_manifest_json(&reg, ports, ver_num, None);
    let shell = render_view_shell(&reg, ports.content, ver);
    Response::bytes("text/html; charset=utf-8", inject_bar_shell(&shell, &manifest).into_bytes())
}

fn handle_bar_compare(view_token: &str, query: &str, ports: ServerPorts, sessions: &Arc<Mutex<SessionStore>>) -> Response {
    let reg = {
        let store = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = lookup_by_view(&store, view_token) else { return Response::text(403, "Forbidden", "unknown session") };
        r.clone()
    };
    if reg.session.versions.is_empty() { return Response::text(404, "Not Found", "no versions"); }
    let default_right = reg.session.versions.last().map_or(1, |v| v.version);
    let default_left = if reg.session.versions.len() >= 2 { reg.session.versions[reg.session.versions.len() - 2].version } else { default_right };
    let left_num = query_param(query, "left").and_then(|v| v.parse().ok()).unwrap_or(default_left);
    let right_num = query_param(query, "right").and_then(|v| v.parse().ok()).unwrap_or(default_right);
    let (Some(left), Some(right)) = (
        reg.session.versions.iter().find(|v| v.version == left_num),
        reg.session.versions.iter().find(|v| v.version == right_num),
    ) else {
        return Response::text(404, "Not Found", "requested version not found");
    };
    let manifest = build_manifest_json(&reg, ports, right_num, Some((left_num, right_num)));
    let shell = render_compare_shell(&reg, ports.content, left, right);
    Response::bytes("text/html; charset=utf-8", inject_bar_shell(&shell, &manifest).into_bytes())
}

fn handle_content_asset(content_token: &str, ver_and_rel: &str, ports: ServerPorts, sessions: &Arc<Mutex<SessionStore>>) -> Response {
    let Some((ver_str, raw_rel)) = ver_and_rel.split_once('/') else { return Response::text(404, "Not Found", "missing asset path") };
    let Ok(ver_num) = ver_str.parse::<u32>() else { return Response::text(400, "Bad Request", "invalid version") };
    let Some(decoded_rel) = percent_decode(raw_rel) else { return Response::text(400, "Bad Request", "invalid path encoding") };
    let Some(rel_path) = safe_rel_path(&decoded_rel) else { return Response::text(403, "Forbidden", "unsafe path") };
    let reg = {
        let store = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = lookup_by_content(&store, content_token) else { return Response::text(403, "Forbidden", "unknown session") };
        r.clone()
    };
    let Some(ver) = reg.session.versions.iter().find(|v| v.version == ver_num) else { return Response::text(404, "Not Found", "version not found") };
    let norm_rel = rel_path.to_string_lossy().replace('\\', "/");
    if let Some(allowed) = &ver.allowed_rels && !allowed.contains(&norm_rel) {
        return Response::text(403, "Forbidden", "file not allowed");
    }
    let Ok(root_real) = fs::canonicalize(&ver.root) else { return Response::text(404, "Not Found", "version root missing") };
    let Ok(file_real) = fs::canonicalize(root_real.join(&rel_path)) else { return Response::text(404, "Not Found", "file not found") };
    if !file_real.starts_with(&root_real) || !file_real.is_file() { return Response::text(403, "Forbidden", "path escapes version root"); }
    let Ok(bytes) = fs::read(&file_real) else { return Response::text(500, "Internal Server Error", "could not read file") };
    if is_html_path(&file_real) {
        let html = String::from_utf8_lossy(&bytes);
        return Response::bytes("text/html; charset=utf-8", inject_content_bridge(&html, ports.bar, ver_num).into_bytes());
    }
    Response::bytes(mime_for(&file_real), bytes)
}

#[derive(Deserialize)]
struct SendBatchRequest {
    batch_id: String,
    comments: Vec<ReviewComment>,
}

#[derive(Deserialize)]
struct ReviewComment {
    selector: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    quote: String,
    note: String,
    #[serde(default)]
    theme: String,
    #[serde(default)]
    version: u32,
    #[serde(default)]
    viewport: String,
}

fn handle_send(req: &Request, bar_port: u16, send_token: &str, sessions: &Arc<Mutex<SessionStore>>, sink: &CommandSink) -> Response {
    let expected_origin = format!("http://127.0.0.1:{bar_port}");
    if req.headers.get("origin").map(String::as_str) != Some(expected_origin.as_str()) {
        return Response::json(403, "Forbidden", &serde_json::json!({"ok": false, "error": "invalid origin"}));
    }
    let Some(hdr_token) = req.headers.get("x-loom-token") else {
        return Response::json(403, "Forbidden", &serde_json::json!({"ok": false, "error": "missing token header"}));
    };
    if !ct_eq(hdr_token.as_bytes(), send_token.as_bytes()) {
        return Response::json(403, "Forbidden", &serde_json::json!({"ok": false, "error": "token mismatch"}));
    }
    let payload: SendBatchRequest = match serde_json::from_slice(&req.body) {
        Ok(p) => p,
        Err(_) => return Response::json(400, "Bad Request", &serde_json::json!({"ok": false, "error": "invalid json"})),
    };
    let (batch_id, _) = sanitize_bidi_and_zw(payload.batch_id.trim());
    if batch_id.is_empty() || batch_id.len() > 128 {
        return Response::json(400, "Bad Request", &serde_json::json!({"ok": false, "error": "invalid batch_id"}));
    }
    let (slug, tid, artifact_name) = {
        let store = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(reg) = lookup_by_send(&store, send_token) else {
            return Response::json(403, "Forbidden", &serde_json::json!({"ok": false, "error": "unknown session"}));
        };
        if reg.session.seen_batches.contains(&batch_id) {
            return Response::json(200, "OK", &serde_json::json!({"ok": true, "duplicate": true, "queued": 0, "sanitized": 0}));
        }
        (reg.session.slug.clone(), reg.session.tid.clone(), reg.session.artifact_name.clone())
    };
    let Some((text, queued, sanitized)) = format_review_batch(&artifact_name, &payload.comments) else {
        return Response::json(400, "Bad Request", &serde_json::json!({"ok": false, "error": "no non-empty comments"}));
    };
    {
        let mut store = sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(reg) = lookup_by_send_mut(&mut store, send_token) else {
            return Response::json(403, "Forbidden", &serde_json::json!({"ok": false, "error": "unknown session"}));
        };
        if !reg.session.seen_batches.insert(batch_id) {
            return Response::json(200, "OK", &serde_json::json!({"ok": true, "duplicate": true, "queued": 0, "sanitized": 0}));
        }
    }
    sink(Command::Send { slug, target: Target::Thread(tid), text, mode: SendMode::Queue });
    Response::json(200, "OK", &serde_json::json!({"ok": true, "duplicate": false, "queued": queued, "sanitized": sanitized}))
}

fn format_review_batch(artifact_name: &str, comments: &[ReviewComment]) -> Option<(String, usize, usize)> {
    let (clean_name, mut stripped) = sanitize_bidi_and_zw(artifact_name);
    let safe_name = clean_name.replace('`', "'");
    let mut entries: Vec<String> = Vec::new();
    for c in comments {
        let (note_raw, s1) = sanitize_bidi_and_zw(&c.note);
        let note = note_raw.trim();
        if note.is_empty() { continue; }
        let (quote_raw, s2) = sanitize_bidi_and_zw(&c.quote);
        let (sel_raw, s3) = sanitize_bidi_and_zw(&c.selector);
        let (_, s4) = sanitize_bidi_and_zw(&c.label);
        let (theme_raw, s5) = sanitize_bidi_and_zw(&c.theme);
        let (vp_raw, s6) = sanitize_bidi_and_zw(&c.viewport);
        stripped += s1 + s2 + s3 + s4 + s5 + s6;
        let ver = if c.version == 0 { 1 } else { c.version };
        let theme = if theme_raw.trim().is_empty() { "dark" } else { theme_raw.trim() };
        let selector = sel_raw.trim().replace('`', "'");
        let vp = vp_raw.trim();
        let idx = entries.len() + 1;
        let mut block = if vp.is_empty() { format!("{idx}. **[v{ver} · {theme} · `{selector}`]**") } else { format!("{idx}. **[v{ver} · {theme} · `{selector}`]** ({vp})") };
        for line in quote_raw.trim().lines().filter(|l| !l.trim().is_empty()) {
            block.push_str("\n   > ");
            block.push_str(line.trim());
        }
        for line in note.lines() {
            block.push_str("\n   ");
            block.push_str(line.trim_end());
        }
        entries.push(block);
    }
    if entries.is_empty() { return None; }
    let noun = if entries.len() == 1 { "comment" } else { "comments" };
    Some((format!("HTML prototype review feedback ({} {noun}) on `{safe_name}`:\n\n{}", entries.len(), entries.join("\n\n")), entries.len(), stripped))
}

#[derive(Serialize)]
struct ManifestVersion {
    version: u32,
    turn: u32,
    url: String,
    added_label: String,
    sha_short: String,
}

#[derive(Serialize)]
struct BarManifest {
    view_token: String,
    send_token: String,
    content_origin: String,
    thread_title: String,
    artifact_name: String,
    storage_key: String,
    active_version: u32,
    compare_mode: bool,
    compare_left: u32,
    compare_right: u32,
    versions: Vec<ManifestVersion>,
}

fn build_manifest_json(reg: &RegisteredSession, ports: ServerPorts, active_version: u32, compare: Option<(u32, u32)>) -> String {
    let (title, _) = sanitize_bidi_and_zw(&reg.session.thread_title);
    let (artifact, _) = sanitize_bidi_and_zw(&reg.session.artifact_name);
    let versions = reg
        .session
        .versions
        .iter()
        .map(|v| ManifestVersion {
            version: v.version,
            turn: v.turn,
            url: format!("/r/{}/view/{}", reg.view_token, v.version),
            added_label: if v.added > 0 { crate::clock::format_clock(v.added) } else { String::new() },
            sha_short: v.sha_short.clone(),
        })
        .collect();
    let manifest = BarManifest {
        view_token: reg.view_token.clone(),
        send_token: reg.send_token.clone(),
        content_origin: format!("http://127.0.0.1:{}", ports.content),
        thread_title: title,
        artifact_name: artifact.clone(),
        storage_key: format!("{}:{artifact}", reg.session.tid),
        active_version,
        compare_mode: compare.is_some(),
        compare_left: compare.map_or(active_version, |(l, _)| l),
        compare_right: compare.map_or(active_version, |(_, r)| r),
        versions,
    };
    escape_script_json(&serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned()))
}

fn escape_script_json(raw: &str) -> String {
    raw.replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// Inject the zero-token cross-origin bridge script into served prototype HTML on `content_port`.
pub fn inject_content_bridge(html: &str, bar_port: u16, version: u32) -> String {
    let cfg = escape_script_json(&serde_json::json!({ "bar_origin": format!("http://127.0.0.1:{bar_port}"), "version": version }).to_string());
    let snippet = format!("\n<script data-loom-review-bridge>window.__LOOM_BRIDGE_CFG__={cfg};{BRIDGE_JS}</script>\n");
    inject_before_body_end(html, &snippet)
}

fn inject_bar_shell(html: &str, manifest_json: &str) -> String {
    let snippet = format!("\n<loom-review-host id=\"loom-review-host\"></loom-review-host>\n<script data-loom-review-bar>window.__LOOM_REVIEW_MANIFEST__={manifest_json};{BAR_JS}</script>\n");
    inject_before_body_end(html, &snippet)
}

fn inject_before_body_end(html: &str, snippet: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if let Some(pos) = lower.rfind("</body>") {
        let mut out = String::with_capacity(html.len() + snippet.len());
        out.push_str(&html[..pos]);
        out.push_str(snippet);
        out.push_str(&html[pos..]);
        return out;
    }
    let mut out = String::with_capacity(html.len() + snippet.len());
    out.push_str(html);
    out.push_str(snippet);
    out
}

fn render_view_shell(reg: &RegisteredSession, content_port: u16, ver: &ServedVersion) -> String {
    let (title, _) = sanitize_bidi_and_zw(&reg.session.artifact_name);
    let safe_title = html_escape(&title);
    let src = format!("http://127.0.0.1:{content_port}/c/{}/v/{}/{}", reg.content_token, ver.version, encode_rel_url(&ver.entry_rel));
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/>\
<title>{safe_title} \u{00b7} v{}</title>\
<style>html,body{{margin:0;height:100%;overflow:hidden;background:#1a191d}}iframe{{width:100vw;height:100vh;border:0;display:block}}</style>\
</head><body><iframe data-artifact-version=\"{}\" src=\"{src}\"></iframe></body></html>",
        ver.version, ver.version
    )
}

fn render_compare_shell(reg: &RegisteredSession, content_port: u16, left: &ServedVersion, right: &ServedVersion) -> String {
    let (title, _) = sanitize_bidi_and_zw(&reg.session.artifact_name);
    let safe_title = html_escape(&title);
    let left_url = format!("http://127.0.0.1:{content_port}/c/{}/v/{}/{}", reg.content_token, left.version, encode_rel_url(&left.entry_rel));
    let right_url = format!("http://127.0.0.1:{content_port}/c/{}/v/{}/{}", reg.content_token, right.version, encode_rel_url(&right.entry_rel));
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\"/><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"/>\
<title>Compare v{} \u{2194} v{} \u{00b7} {safe_title}</title>\
<style>:root{{--bg:#1a191d;--bar:#131216;--ink:#eceae6;--muted:#a8a5a0;--bd:rgba(236,234,230,.12)}}@media(prefers-color-scheme:light){{:root{{--bg:#f7f5f0;--bar:#ece9e2;--ink:#232220;--muted:#5c5953;--bd:rgba(35,34,32,.12)}}}}*{{box-sizing:border-box}}html,body{{margin:0;height:100%;background:var(--bg);color:var(--ink);font-family:-apple-system,BlinkMacSystemFont,sans-serif}}.grid{{display:grid;grid-template-columns:1fr 1fr;height:100vh;width:100vw}}.pane{{display:flex;flex-direction:column;min-width:0;border-right:1px solid var(--bd)}}.pane:last-child{{border-right:none}}.head{{height:34px;padding:0 12px;background:var(--bar);border-bottom:1px solid var(--bd);display:flex;align-items:center;justify-content:space-between;font-size:12px;color:var(--muted);font-family:ui-monospace,SF Mono,Menlo,monospace}}iframe{{flex:1;width:100%;border:0;background:var(--bg)}}</style>\
</head><body><div class=\"grid\">\
<div class=\"pane\"><div class=\"head\"><span>v{} \u{00b7} Turn {}</span><span>prior snapshot</span></div><iframe data-artifact-version=\"{}\" src=\"{left_url}\"></iframe></div>\
<div class=\"pane\"><div class=\"head\"><span>v{} \u{00b7} Turn {}</span><span>compared snapshot</span></div><iframe data-artifact-version=\"{}\" src=\"{right_url}\"></iframe></div>\
</div></body></html>",
        left.version, right.version, left.version, left.turn, left.version, right.version, right.turn, right.version
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn lookup_by_view<'a>(store: &'a SessionStore, token: &str) -> Option<&'a RegisteredSession> {
    let key = store.by_view.keys().find(|k| ct_eq(k.as_bytes(), token.as_bytes()))?.clone();
    store.by_view.get(&key)
}

fn lookup_by_content<'a>(store: &'a SessionStore, token: &str) -> Option<&'a RegisteredSession> {
    let ct_key = store.by_content.keys().find(|k| ct_eq(k.as_bytes(), token.as_bytes()))?.clone();
    let vt = store.by_content.get(&ct_key)?;
    store.by_view.get(vt)
}

fn lookup_by_send<'a>(store: &'a SessionStore, token: &str) -> Option<&'a RegisteredSession> {
    let st_key = store.by_send.keys().find(|k| ct_eq(k.as_bytes(), token.as_bytes()))?.clone();
    let vt = store.by_send.get(&st_key)?;
    store.by_view.get(vt)
}

fn lookup_by_send_mut<'a>(store: &'a mut SessionStore, token: &str) -> Option<&'a mut RegisteredSession> {
    let st_key = store.by_send.keys().find(|k| ct_eq(k.as_bytes(), token.as_bytes()))?.clone();
    let vt = store.by_send.get(&st_key)?.clone();
    store.by_view.get_mut(&vt)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() { return false; }
    a.iter().zip(b.iter()).fold(0u8, |d, (&x, &y)| d | (x ^ y)) == 0
}

fn random_token_128() -> String {
    let mut bytes = [0u8; 16];
    if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let mix = (t as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mix2 = ((t >> 64) as u64) ^ (u64::from(std::process::id()) << 32) ^ mix.rotate_left(27);
        bytes[..8].copy_from_slice(&mix.to_le_bytes());
        bytes[8..].copy_from_slice(&mix2.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn safe_rel_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') || raw.contains('\\') { return None; }
    let mut out = PathBuf::new();
    for c in Path::new(raw).components() {
        match c {
            Component::Normal(p) => {
                let s = p.to_str()?;
                if s.starts_with('.') { return None; }
                out.push(s);
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() { return None; }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encode_rel_url(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len());
    for b in rel.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') { out.push(b as char); } else { out.push_str(&format!("%{b:02X}")); }
    }
    out
}

fn query_param(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') && k == name { return percent_decode(v); }
    }
    None
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Read an HTML prototype's `<title>`, byte size, and first lines for in-app viewer inspection.
pub fn read_html_summary(path: &Path) -> (Option<String>, u64, String) {
    let Ok(file) = fs::File::open(path) else { return (None, 0, "Cannot read HTML prototype file.".to_owned()); };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::with_capacity((size as usize).min(8 * 1024));
    if std::io::Read::read_to_end(&mut std::io::Read::take(file, 8 * 1024), &mut bytes).is_err() {
        return (None, size, "Cannot read HTML prototype file.".to_owned());
    }
    let raw = String::from_utf8_lossy(&bytes);
    let title = extract_html_title(&raw);
    let excerpt: String = raw.lines().take(28).collect::<Vec<_>>().join("\n");
    (title, size, if excerpt.trim().is_empty() { "(empty HTML file)".to_owned() } else { excerpt })
}

/// Extract the trimmed `<title>` text from an HTML snippet, if present.
pub fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end = lower[after_open..].find("</title>")? + after_open;
    let title = html[after_open..end].split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then_some(title)
}

/// Format a byte count for compact UI metadata (`254 B`, `14.2 KB`, `1.4 MB`).
pub fn format_bytes(n: u64) -> String {
    if n < 1024 { format!("{n} B") } else if n < 1024 * 1024 { format!("{:.1} KB", n as f64 / 1024.0) } else { format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::model::ThreadOrigin;
    use serde_json::json;

    fn test_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-html-rev-{tag}-{}-{}", std::process::id(), random_token_128()));
        fs::create_dir_all(&d).expect("mkdir test dir");
        d
    }

    fn http_exchange(port: u16, raw: &str) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
        s.set_read_timeout(Some(Duration::from_secs(3))).expect("timeout");
        s.write_all(raw.as_bytes()).expect("write request");
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        (status, head.to_owned(), body.to_owned())
    }

    fn make_two_version_session(root: &Path) -> ReviewSession {
        let (v1, v2) = (root.join("v1"), root.join("v2"));
        fs::create_dir_all(&v1).expect("mkdir v1");
        fs::create_dir_all(&v2).expect("mkdir v2");
        fs::write(v1.join("card.html"), "<!doctype html><html><body><h1>v1</h1></body></html>").expect("write v1");
        fs::write(v2.join("card.html"), "<!doctype html><html><body><h1>v2</h1></body></html>").expect("write v2");
        fs::write(v2.join("style.css"), "body { margin: 0; }").expect("write css");
        fs::write(root.join("secret.txt"), "TOP SECRET").expect("write secret");
        ReviewSession {
            slug: "loom".into(),
            tid: "t-0414".into(),
            thread_title: "Design native HTML prototype review bar".into(),
            artifact_name: "card.html".into(),
            versions: vec![
                ServedVersion { version: 1, turn: 1, root: v1, entry_rel: "card.html".into(), added: 1_700_000_000, sha_short: "a91c4e02".into(), allowed_rels: None },
                ServedVersion { version: 2, turn: 2, root: v2, entry_rel: "card.html".into(), added: 1_700_000_600, sha_short: "e4b7d190".into(), allowed_rels: None },
            ],
            seen_batches: HashSet::new(),
        }
    }

    #[test]
    fn sanitize_bidi_and_zw_strips_trojan_source_zw_and_unicode_tags() {
        let payload = concat!(
            "Check ", "\u{202E}", "contrast", "\u{202C}", " on ", "\u{200B}", "Ready", "\u{FEFF}",
            " card", "\u{E0041}", "\u{E0001}", "\u{E007F}",
            " \u{2066}iso\u{2069}\u{061C}\u{200E}\u{200F}\u{00AD}\u{034F}\u{180E}\u{2060}",
            "\x00\x07\x7F\u{0085}", "\n\tKeep emoji \u{2713} and CJK \u{6D4B}\u{8BD5}!"
        );
        let (clean, stripped) = sanitize_bidi_and_zw(payload);
        assert_eq!(clean, "Check contrast on Ready card iso\n\tKeep emoji \u{2713} and CJK \u{6D4B}\u{8BD5}!");
        assert_eq!(stripped, 20);
        for cp in (0x202Au32..=0x202E).chain(0x2066..=0x2069).chain(0xE0000..=0xE007F) {
            let (out, n) = sanitize_bidi_and_zw(&char::from_u32(cp).expect("valid scalar").to_string());
            assert!(out.is_empty() && n == 1, "expected U+{cp:04X} stripped");
        }
    }

    #[test]
    fn dual_origin_isolates_send_token_and_blocks_cross_origin_send() {
        let home = test_dir("iso1");
        let sent = Arc::new(Mutex::new(Vec::<Command>::new()));
        let sent_ref = Arc::clone(&sent);
        let mut srv = HtmlReviewServer::spawn(Arc::new(move |c| sent_ref.lock().expect("lock").push(c))).expect("spawn");
        let (view_tok, content_tok, send_tok, _) = srv.register(make_two_version_session(&home));
        let (bp, cp) = (srv.bar_port(), srv.content_port());
        assert_ne!(bp, cp, "bar and content MUST run on distinct origins (ports)");

        // Content origin serves HTML with bridge script + strict CSP and NEVER exposes send_token or view_token.
        let (st_c, head_c, body_c) = http_exchange(cp, &format!("GET /c/{content_tok}/v/2/card.html HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        assert_eq!(st_c, 200);
        assert!(head_c.contains("connect-src 'none'") && head_c.contains(&format!("frame-ancestors http://127.0.0.1:{bp}")));
        assert!(body_c.contains("data-loom-review-bridge") && !body_c.contains(&send_tok) && !body_c.contains(&view_tok) && !body_c.contains("<loom-review-host"));

        // Bar origin serves trusted shell framing content_port with Shadow-DOM bar + strict CSP.
        let (st_b, head_b, body_b) = http_exchange(bp, &format!("GET /r/{view_tok}/view/2 HTTP/1.1\r\nHost: 127.0.0.1:{bp}\r\n\r\n"));
        assert_eq!(st_b, 200);
        assert!(head_b.contains(&format!("frame-src http://127.0.0.1:{cp}")) && head_b.contains("X-Frame-Options: DENY"));
        assert!(body_b.contains(&format!("http://127.0.0.1:{cp}/c/{content_tok}/v/2/card.html")) && body_b.contains("<loom-review-host"));

        // Compare shell frames both versions from content_port.
        let (st_cmp, _, body_cmp) = http_exchange(bp, &format!("GET /r/{view_tok}/compare?left=1&right=2 HTTP/1.1\r\nHost: 127.0.0.1:{bp}\r\n\r\n"));
        assert_eq!(st_cmp, 200);
        assert!(body_cmp.contains(&format!("/c/{content_tok}/v/1/card.html")) && body_cmp.contains(&format!("/c/{content_tok}/v/2/card.html")));

        // Page script on content_port CANNOT POST /send to content_port OR cross-origin to bar_port.
        let body = r#"{"batch_id":"evil-1","comments":[{"selector":"h1","note":"injected"}]}"#;
        let (st_p1, _, _) = http_exchange(cp, &format!("POST /r/{send_tok}/send HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\nOrigin: http://127.0.0.1:{cp}\r\nX-Loom-Token: {send_tok}\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        assert_eq!(st_p1, 405, "content_port must reject POST");
        let (st_p2, _, _) = http_exchange(bp, &format!("POST /r/{send_tok}/send HTTP/1.1\r\nHost: 127.0.0.1:{bp}\r\nOrigin: http://127.0.0.1:{cp}\r\nX-Loom-Token: {send_tok}\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        assert_eq!(st_p2, 403, "bar_port must reject content_port Origin");
        assert!(sent.lock().expect("lock").is_empty());
        srv.shutdown();
    }

    #[test]
    fn server_send_sanitizes_trojan_source_is_idempotent_and_queues_command_send() {
        let home = test_dir("send1");
        let sent = Arc::new(Mutex::new(Vec::<Command>::new()));
        let sent_ref = Arc::clone(&sent);
        let mut srv = HtmlReviewServer::spawn(Arc::new(move |c| sent_ref.lock().expect("lock").push(c))).expect("spawn");
        let (_, _, send_tok, _) = srv.register(make_two_version_session(&home));
        let bp = srv.bar_port();

        let payload = json!({
            "batch_id": "batch-idem-1",
            "comments": [
                {"selector": "div#card-ready-v2", "quote": "Advisor \u{202E}receipt\u{202C}", "note": "Check \u{200B}contrast\u{FEFF} in light\u{E0041} mode.", "theme": "light", "version": 2, "viewport": "1440x900"},
                {"selector": "button.mock-btn.primary", "note": "Increase gap to 10 pt.", "theme": "dark", "version": 2, "viewport": "1440x900"}
            ]
        }).to_string();
        let req = format!("POST /r/{send_tok}/send HTTP/1.1\r\nHost: 127.0.0.1:{bp}\r\nOrigin: http://127.0.0.1:{bp}\r\nX-Loom-Token: {send_tok}\r\nContent-Length: {}\r\n\r\n{payload}", payload.len());
        let (st1, _, b1) = http_exchange(bp, &req);
        let j1: serde_json::Value = serde_json::from_str(&b1).expect("json");
        assert_eq!((st1, &j1["ok"], &j1["duplicate"], &j1["queued"], &j1["sanitized"]), (200, &json!(true), &json!(false), &json!(2), &json!(5)));
        let (st2, _, b2) = http_exchange(bp, &req);
        let j2: serde_json::Value = serde_json::from_str(&b2).expect("json");
        assert_eq!((st2, &j2["ok"], &j2["duplicate"], &j2["queued"]), (200, &json!(true), &json!(true), &json!(0)));
        let cmds = sent.lock().expect("lock");
        assert_eq!(cmds.len(), 1);
        let Command::Send { slug, target, text, mode } = &cmds[0] else { panic!("expected Command::Send") };
        assert_eq!((slug.as_str(), target, mode), ("loom", &Target::Thread("t-0414".into()), &SendMode::Queue));
        assert!(text.contains("   > Advisor receipt") && text.contains("   Check contrast in light mode.") && sanitize_bidi_and_zw(text).1 == 0);
        srv.shutdown();
    }

    #[test]
    fn real_ingest_outbox_html_only_turn_serves_css_for_both_v1_and_v2() {
        let home = test_dir("ingest1");
        let slug = "demo";
        let lib = Library::new(home.join("projects").join(slug).join("library"));
        let outbox = home.join("outbox");
        fs::create_dir_all(&outbox).expect("mkdir");
        fs::write(outbox.join("p.html"), "<html><body><h1>v1</h1></body></html>").expect("w1");
        fs::write(outbox.join("style.css"), "h1 { color: red; }").expect("w2");
        lib.ingest_outbox(&outbox, "t-0415", &["p.html".into(), "style.css".into()], 1, 100).expect("turn 1");
        // Turn 2: HTML-only change; Turn 3: CSS-only change!
        fs::write(outbox.join("p.html"), "<html><body><h1>v2</h1></body></html>").expect("w3");
        lib.ingest_outbox(&outbox, "t-0415", &["p.html".into()], 2, 200).expect("turn 2");
        fs::write(outbox.join("style.css"), "h1 { color: blue; }").expect("w4");
        lib.ingest_outbox(&outbox, "t-0415", &["style.css".into()], 3, 300).expect("turn 3");

        let library = lib.items();
        let ctx = ResolveContext { home: &home, slug, open_thread: None, threads: &[], library: &library, repo_paths: &[] };
        let latest_html = home.join("projects").join(slug).join("library/artifacts/t-0415/p.html");
        let sess = resolve_thread_html(&ctx, &latest_html, Some("t-0415")).expect("resolves");
        assert_eq!(sess.versions.len(), 3, "CSS-only Turn 3 must be reachable as latest version");

        let mut srv = HtmlReviewServer::spawn(Arc::new(|_| {})).expect("spawn");
        let (_, ct, _, latest_url) = srv.register(sess);
        assert!(latest_url.ends_with("/view/3"), "latest URL must open v3: {latest_url}");
        let cp = srv.content_port();
        for (ver, want_h, want_c) in [(1u32, "<h1>v1</h1>", "h1 { color: red; }"), (2, "<h1>v2</h1>", "h1 { color: red; }"), (3, "<h1>v2</h1>", "h1 { color: blue; }")] {
            let (st_h, _, bh) = http_exchange(cp, &format!("GET /c/{ct}/v/{ver}/p.html HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
            let (st_c, _, bc) = http_exchange(cp, &format!("GET /c/{ct}/v/{ver}/style.css HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
            assert_eq!(st_h, 200);
            assert!(bh.contains(want_h));
            assert_eq!(st_c, 200, "v{ver} must resolve sibling style.css");
            assert_eq!(bc, want_c);
        }
        srv.shutdown();
    }

    #[test]
    fn work_folder_html_blocks_unrelated_files_and_skips_shared_repo_threads() {
        let home = test_dir("wf1");
        let wt = home.join("wt-1");
        let shared = home.join("shared-repo");
        fs::create_dir_all(&wt).expect("mkdir");
        fs::create_dir_all(&shared).expect("mkdir");
        fs::write(wt.join("proto.html"), "<html><head><link rel=\"stylesheet\" href=\"style.css\"></head><body>ok</body></html>").expect("w");
        fs::write(wt.join("style.css"), "body { color: #fff; }").expect("w");
        fs::write(wt.join("unrelated.js"), "console.log('nope');").expect("w");
        fs::write(wt.join("secrets.json"), "{\"api_key\":\"secret\"}").expect("w");
        fs::write(shared.join("user.html"), "<html><body>user</body></html>").expect("w");

        let t_wt = ThreadMeta {
            cwd: wt.to_string_lossy().into(),
            workspace: Workspace::Worktree { repo: "r".into(), branch: "b".into(), base: "main".into(), base_oid: None },
            ..ThreadMeta::new("t-0001", "Worktree thread", ThreadOrigin::User, 0)
        };
        let t_shared = ThreadMeta {
            cwd: shared.to_string_lossy().into(),
            workspace: Workspace::InRepo { repo: "r".into(), base: "main".into() },
            ..ThreadMeta::new("t-0002", "InRepo thread", ThreadOrigin::User, 0)
        };
        let threads = vec![t_wt, t_shared];
        let repo_paths: Vec<String> = vec![shared.to_string_lossy().into()];
        let ctx = ResolveContext { home: &home, slug: "demo", open_thread: None, threads: &threads, library: &[], repo_paths: &repo_paths };

        // Shared repo HTML must NOT be intercepted even with tid_hint; unhinted worktree HTML also not guessed.
        assert!(resolve_thread_html(&ctx, &shared.join("user.html"), Some("t-0002")).is_none());
        assert!(resolve_thread_html(&ctx, &wt.join("proto.html"), None).is_none());

        // Dedicated worktree HTML with tid_hint resolves its referenced style.css, while unrelated.js & secrets.json stay 403!
        let sess = resolve_thread_html(&ctx, &wt.join("proto.html"), Some("t-0001")).expect("resolves");
        let mut srv = HtmlReviewServer::spawn(Arc::new(|_| {})).expect("spawn");
        let (_, ct, _, _) = srv.register(sess);
        let cp = srv.content_port();
        let (st_ok, _, _) = http_exchange(cp, &format!("GET /c/{ct}/v/1/proto.html HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        let (st_css, _, _) = http_exchange(cp, &format!("GET /c/{ct}/v/1/style.css HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        let (st_unrel, _, _) = http_exchange(cp, &format!("GET /c/{ct}/v/1/unrelated.js HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        let (st_sec, _, _) = http_exchange(cp, &format!("GET /c/{ct}/v/1/secrets.json HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        let (st_trav, _, _) = http_exchange(cp, &format!("GET /c/{ct}/v/1/../shared-repo/user.html HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\n\r\n"));
        assert_eq!((st_ok, st_css, st_unrel, st_sec, st_trav), (200, 200, 403, 403, 403));
        srv.shutdown();
    }

    #[test]
    fn bar_and_bridge_js_enforce_single_layer_esc_and_shadow_dom_editable_guards() {
        // S1 / S6 / S10: Interact default, popInput Escape calls stopPropagation, document checks defaultPrevented,
        // and both bar + bridge walk composedPath() and shadowRoot.activeElement.
        assert!(BAR_JS.contains("let mode = \"interact\";"));
        assert!(BAR_JS.contains("ev.stopPropagation();") && BAR_JS.contains("if (ev.defaultPrevented) return;"));
        assert!(BAR_JS.contains("ev.composedPath()") && BAR_JS.contains("el.shadowRoot ? el.shadowRoot.activeElement : null"));
        assert!(BRIDGE_JS.contains("ev.composedPath()") && BRIDGE_JS.contains("el.shadowRoot ? el.shadowRoot.activeElement : null"));
        assert!(BRIDGE_JS.contains("if (ev.defaultPrevented) return;"));
        assert!(BRIDGE_JS.contains(":nth-of-type("));
        assert!(!BRIDGE_JS.contains("send_token") && !BRIDGE_JS.contains("X-Loom-Token"));
        // S2: Shadow-DOM isolation + 42px height + tabular-nums + reduced motion.
        assert!(BAR_JS.contains("attachShadow({ mode: \"open\" })") && BAR_JS.contains("all: initial;") && BAR_JS.contains("height: 42px;") && BAR_JS.contains("font-variant-numeric: tabular-nums;") && BAR_JS.contains("prefers-reduced-motion: reduce"));
        // S3 / S18: sessionStorage (pins + open popover draft) + batch_id + X-Loom-Token + Unicode Tags regex.
        assert!(BAR_JS.contains("sessionStorage.getItem(STORAGE_KEY)") && BAR_JS.contains("sessionStorage.getItem(DRAFT_KEY)") && BAR_JS.contains("batch_id: batchId") && BAR_JS.contains("\"X-Loom-Token\": SEND_TOKEN") && BAR_JS.contains("\\uDB40[\\uDC00-\\uDC7F]"));
    }
}
