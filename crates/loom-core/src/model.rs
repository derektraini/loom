//! On-disk and in-memory shapes. Everything here is plain serde data: the store writes it as JSON
//! or JSONL, the hub owns it, and the UI receives clones.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What a failed repository setup command says first: `ThreadMeta::setup_failed` looks for it.
pub const SETUP_FAILED: &str = "setup command failed";
/// The hard ceiling on concurrently running worker threads, per app (all projects together). A
/// project's own setting can ask for up to this many; nothing ever runs more.
pub const HARD_MAX_PARALLEL: usize = 8;
/// What a new project starts with, and what a project file without the field gets.
pub const DEFAULT_MAX_PARALLEL: usize = 2;
/// Project instructions limit, matching the Projects beta.
pub const INSTRUCTIONS_LIMIT: usize = 16_000;
/// Local safety fuse: thread starts per calendar day per project.
pub const DAILY_THREAD_FUSE: u32 = 100;
/// A coordinator envelope may carry at most this many actions (amendment A1).
pub const MAX_ACTIONS_PER_TURN: usize = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentChoice {
    pub provider: String,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    #[default]
    Active,
    Paused,
    Archived,
}

/// When the async pre-land Advisor runs automatically after a code thread finishes with commits.
/// Pressing "Second opinion" on Review always runs on demand regardless of this setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvisorReview {
    /// On-demand only ("Second opinion" on Review).
    Off,
    /// Automatically when the Advisor uses a different model than the thread (default).
    #[default]
    CrossModel,
    /// Automatically even when the Advisor and thread use the same model (unanchored fresh eyes).
    Always,
}

impl AdvisorReview {
    pub const ALL: [AdvisorReview; 3] = [AdvisorReview::CrossModel, AdvisorReview::Always, AdvisorReview::Off];
    pub fn label(self) -> &'static str {
        match self {
            AdvisorReview::CrossModel => "Different model",
            AdvisorReview::Always => "Always",
            AdvisorReview::Off => "On demand",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            AdvisorReview::CrossModel => "cross_model",
            AdvisorReview::Always => "always",
            AdvisorReview::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    #[default]
    Default,
    EveryTurn,
    Off,
}

impl NotifyMode {
    /// Whether a notification of this kind goes out: by default the coordinator posted, a thread
    /// failed, needs the user or parked on a limit; `EveryTurn` adds each finished turn; `Off`
    /// sends nothing.
    pub fn wants(self, kind: NotifyKind) -> bool {
        match self {
            NotifyMode::Off => false,
            NotifyMode::EveryTurn => true,
            NotifyMode::Default => kind != NotifyKind::Turn,
        }
    }
}

/// How Loom looks: follow macOS, or always light or dark (Loom Settings > General).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];
    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
    /// Whether to draw dark, given what macOS uses now.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// Reading density for Coordinator and Thread conversations (Loom Settings > General).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub const ALL: [Density; 2] = [Density::Comfortable, Density::Compact];
    pub fn label(self) -> &'static str {
        match self {
            Density::Comfortable => "Comfortable",
            Density::Compact => "Compact",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub name: String,
    pub path: String,
    /// Base branch new thread branches fork from. Empty = detect the repo's current branch.
    #[serde(default)]
    pub base: String,
    #[serde(default = "yes")]
    pub use_worktree: bool,
    #[serde(default)]
    pub setup_cmd: String,
    /// Optional shell command run in a thread's worktree before worktree removal.
    /// Failure warns without blocking cleanup.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub teardown_cmd: String,
}

/// Port-offset stride per thread slot: `LOOM_PORT_OFFSET = slot * PORT_OFFSET_STRIDE`.
pub const PORT_OFFSET_STRIDE: u32 = 10;

fn yes() -> bool {
    true
}

/// How a project lands pull requests when `pull_requests` is enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrLandingMode {
    /// Default single-step flow: Sign & merge signs commits, pushes, and merges into base.
    #[default]
    SignAndMerge,
    /// Two-step flow: Sign & push PR signs commits and opens/updates a Ready-for-review PR;
    /// Merge PR runs separately once checks and reviews pass.
    SignAndPushPr,
}

impl PrLandingMode {
    pub const ALL: [PrLandingMode; 2] = [PrLandingMode::SignAndMerge, PrLandingMode::SignAndPushPr];

    pub fn as_str(self) -> &'static str {
        match self {
            PrLandingMode::SignAndMerge => "sign_and_merge",
            PrLandingMode::SignAndPushPr => "sign_and_push_pr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PrLandingMode::SignAndMerge => "Sign & merge",
            PrLandingMode::SignAndPushPr => "Sign & push PR",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sign_and_merge" => Some(PrLandingMode::SignAndMerge),
            "sign_and_push_pr" => Some(PrLandingMode::SignAndPushPr),
            _ => None,
        }
    }
}

/// Per-project cross-project Coordinator messaging policy (`project.json`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossProjectPolicy {
    /// Default: other projects can ask read-only questions; first message per pair previews before sending.
    #[default]
    Allowed,
    /// Read-only questions allowed, and Loom asks for approval before every message (no pair trust).
    AskEveryTime,
    /// Disabled: project is hidden from sibling `<other_projects>` directories and Hub rejects all queries.
    Off,
}

impl CrossProjectPolicy {
    pub const ALL: [CrossProjectPolicy; 3] = [
        CrossProjectPolicy::Allowed,
        CrossProjectPolicy::AskEveryTime,
        CrossProjectPolicy::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::AskEveryTime => "Ask every time",
            Self::Off => "Off",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::AskEveryTime => "ask_every_time",
            Self::Off => "off",
        }
    }

    pub fn description(self, project_name: &str) -> String {
        match self {
            Self::Allowed => "Other projects can ask read-only questions. Loom shows the first message for each project pair before sending.".to_owned(),
            Self::AskEveryTime => "Other projects can ask read-only questions, and Loom asks for approval before every message.".to_owned(),
            Self::Off => format!("Disabled. {project_name} is hidden from other projects' Coordinators and rejects all incoming or outgoing cross-project queries."),
        }
    }
}

/// A directional trusted cross-project pair (`from` may query `to` without first-message confirmation).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedQueryPair {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub created_at: i64,
}

/// Direction of a persisted [`ProjectQueryRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectQueryDirection {
    Outgoing,
    Incoming,
}

/// Lifecycle state of a persisted [`ProjectQueryRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectQueryStatus {
    Pending,
    Running,
    Done,
    Cancelled,
    Blocked,
    Failed,
}

/// Optional gated cross-project action proposed alongside Card B (`None` = read-only query).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ProjectQueryAction {
    SpawnThread {
        title: String, prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] repo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] spawned_tid: Option<String>,
    },
    OpenThreadInProject { tid: String, title: String },
}

/// A resolved reference to a specific thread in a remote project (never rendered as raw `t-NNNN`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteThreadRef {
    pub project_slug: String,
    pub thread_id: String,
    pub title: String,
}

/// Persisted record of a cross-project Coordinator query (`project_queries.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct ProjectQueryRecord {
    pub id: String,
    pub direction: ProjectQueryDirection,
    pub status: ProjectQueryStatus,
    pub from_slug: String,
    pub from_name: String,
    #[serde(default)]
    pub from_icon: String,
    pub to_slug: String,
    pub to_name: String,
    #[serde(default)]
    pub to_icon: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_threads: Vec<RemoteThreadRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesized_entry: Option<u64>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_every_time: bool,
    /// True once the read-only target oneshot has been dispatched (so mid-lookup stops never claim nothing was sent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    /// Present for gated cross-project action cards (`spawn_thread` / `open_thread_in_project`); `None` for Card B queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ProjectQueryAction>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub icon: String,
    pub goal: String,
    pub status: ProjectStatus,
    pub created: i64,
    // The fields from `coordinator` to `pull_requests` are overrides of the app defaults in
    // `Config` (see [`Settings`]). `None` (absent in `project.json`) inherits the Loom
    // default; `Some` overrides it. Project files written before overrides existed hold a value
    // for every field, so they load as overrides and keep their behaviour. Read them through
    // [`Project::effective`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<AgentChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<AgentChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advisor: Option<AgentChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advisor_review: Option<AdvisorReview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_parallel_threads: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_go_ahead: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_continue_on_limit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<NotifyMode>,
    /// Offer "Open PR" on Review: push the thread's branch and open a pull request with `gh`.
    /// The local merge stays the default either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<bool>,
    /// How pull requests are landed when `pull_requests` is enabled (`sign_and_merge` default vs.
    /// two-step `sign_and_push_pr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_landing_mode: Option<PrLandingMode>,
    /// Nudge a thread once per commit when it reports done with Open or Stale safeguards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safeguard_nudge: Option<bool>,
    /// Opt-in YOLO / Auto-pilot thread shepherding (stops hard before Sign & Land).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autopilot: Option<bool>,
    /// Which Advisor findings Auto-pilot acts on automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autopilot_advisor_threshold: Option<crate::autopilot::AutopilotAdvisorThreshold>,
    /// Max consecutive autonomous fix/rebase/re-verify loops per thread (clamped to 1..=5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autopilot_max_loops: Option<u8>,
    /// Opt-in: bundle unresolved Verification failures into one Auto-pilot fix turn before Advisor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autopilot_fix_verification: Option<bool>,
    /// When Auto-pilot rebases a thread whose base branch moved (`at_land` default vs `on_conflict`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autopilot_rebase_policy: Option<crate::autopilot::RebasePolicy>,
    pub repos: Vec<Repo>,
    pub env: BTreeMap<String, String>,
    pub next_thread: u32,
    /// Thread starts on `fuse_day` (days since epoch), for the daily fuse.
    pub fuse_day: i64,
    pub fuse_count: u32,
    /// Tools the user allowed for every thread of this project, for calls that stay inside the
    /// thread's worktree ("Always allow in this project"). Outside calls still ask.
    pub always_allow_tools: Vec<String>,
    /// Narrow grants for calls outside the worktree: one tool, one folder or command family.
    pub outside_grants: Vec<crate::scope::OutsideGrant>,
    #[serde(default, skip_serializing_if = "crate::perm_review::PermissionPolicy::is_default")]
    pub permission_policy: crate::perm_review::PermissionPolicy,
    /// An opt-in policy script (absolute path) that each pi thread runs before every gated tool
    /// call, ahead of Loom's own gate. A non-zero exit blocks the call. Only this setting, stored
    /// under `LOOM_HOME`, names the script: Loom never finds one in a repository. The worker
    /// gets it as `LOOM_PRE_TOOL` (see `loom-worker.mjs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_tool: Option<String>,
    /// Where this project's thread worktrees go. `None` uses the Loom folder
    /// (`Config.worktree_root`, or its default); see `Store::project_worktree_root`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_root: Option<String>,
    /// Release-freeze toggle: when true, new threads cannot be started for this project
    /// (coordinator `start_thread` downgrades to a suggestion; starting a suggestion or thread
    /// refuses with a toast).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub freeze_new_threads: bool,
    /// Opt-in request-boundary prompt snapshots (`coordinator/snapshots/`, `threads/<tid>/snapshots/`).
    /// Off by default; never written into `conversation.jsonl` or `transcript.jsonl`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt_snapshots: bool,
    /// Opt-in "Land in order" sequencing hint: when true, Auto-pilot (`RebasePolicy::AtLand`)
    /// waits to rebase a conflicting PR until its preceding overlapping PR in the Land Queue merges.
    /// Every merge remains explicitly user-gated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub land_in_order: bool,
    /// Disposable local feature-discovery tour sandbox (0 tokens, zero git/pi side effects).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_tour: bool,
    /// Cross-project Coordinator messaging policy (`None` defaults to `Allowed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_project_policy: Option<CrossProjectPolicy>,
    /// Directional trusted cross-project query pairs (`from -> to`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_query_pairs: Vec<TrustedQueryPair>,
}

impl Project {
    pub fn effective_cross_project_policy(&self) -> CrossProjectPolicy {
        self.cross_project_policy.unwrap_or(CrossProjectPolicy::Allowed)
    }
}

impl Default for Project {
    fn default() -> Self {
        Project {
            id: String::new(),
            slug: String::new(),
            name: String::new(),
            icon: String::new(),
            goal: String::new(),
            status: ProjectStatus::default(),
            created: 0,
            coordinator: None,
            threads: None,
            advisor: None,
            advisor_review: None,
            permission_mode: None,
            max_parallel_threads: None,
            require_go_ahead: None,
            auto_continue_on_limit: None,
            memory_enabled: None,
            notifications: None,
            pull_requests: None,
            pr_landing_mode: None,
            safeguard_nudge: None,
            autopilot: None,
            autopilot_advisor_threshold: None,
            autopilot_max_loops: None,
            autopilot_fix_verification: None,
            autopilot_rebase_policy: None,
            repos: Vec::new(),
            env: BTreeMap::new(),
            next_thread: 1,
            fuse_day: 0,
            fuse_count: 0,
            always_allow_tools: Vec::new(),
            outside_grants: Vec::new(),
            permission_policy: crate::perm_review::PermissionPolicy::default(),
            pre_tool: None,
            worktree_root: None,
            freeze_new_threads: false,
            prompt_snapshots: false,
            land_in_order: false,
            is_tour: false,
            cross_project_policy: None,
            trusted_query_pairs: Vec::new(),
        }
    }
}

/// The environment a project's processes get from Loom: the app-wide variables with the
/// project's own on top (a project key wins over the same app key).
pub fn merged_env(app: &BTreeMap<String, String>, project: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut all = app.clone();
    all.extend(project.iter().map(|(k, v)| (k.clone(), v.clone())));
    all.into_iter().collect()
}

/// The standing instructions a project's coordinator reads: the app-wide ones first, then the
/// project's own, leaving out whichever is empty. With app-wide ones, each layer is labelled, so
/// a proposed replacement of the project instructions does not copy the app layer into them.
pub fn combined_instructions(app: &str, project: &str) -> String {
    match (app.trim(), project.trim()) {
        ("", own) => own.to_owned(),
        (app, "") => format!("{APP_INSTRUCTIONS_LABEL}\n{app}"),
        (app, own) => format!("{APP_INSTRUCTIONS_LABEL}\n{app}\n\nProject instructions:\n{own}"),
    }
}

/// How the coordinator's packet introduces the app-wide instructions.
pub const APP_INSTRUCTIONS_LABEL: &str = "Instructions for every project (set in Loom Settings, not part of the project instructions):";

/// The environment variable that gives a thread's worker extension its policy script.
pub const PRE_TOOL_ENV: &str = "LOOM_PRE_TOOL";

/// `Ok` if `path` can be a `pre_tool` policy script: an absolute path to an executable file.
pub fn check_pre_tool(path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err(format!("The policy script path must be absolute: {path}"));
    }
    let meta = std::fs::metadata(p).map_err(|_| format!("The policy script does not exist: {path}"))?;
    if !meta.is_file() {
        return Err(format!("The policy script is not a file: {path}"));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(format!("The policy script is not executable: {path}"));
    }
    Ok(())
}

/// How a thread asks before it acts. The default is `acceptEdits`: file edits go ahead, commands
/// ask in the thread. `auto` stays an explicit opt-in: in spike S6 its classifier ran an `rm -rf`
/// outside the worktree without asking, and Loom cannot make it ask. Bypass is never offered.
/// The files hold the camel-case word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    Auto,
    #[default]
    AcceptEdits,
    Manual,
    Plan,
    DontAsk,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 5] = [PermissionMode::Auto, PermissionMode::AcceptEdits, PermissionMode::Manual, PermissionMode::Plan, PermissionMode::DontAsk];

    /// The word stored in the files and shown in element keys.
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Auto => "auto",
            PermissionMode::AcceptEdits => "acceptEdits",
            PermissionMode::Manual => "manual",
            PermissionMode::Plan => "plan",
            PermissionMode::DontAsk => "dontAsk",
        }
    }

    /// The mode a word names; `None` for a word that is not one of [`PermissionMode::ALL`].
    pub fn parse(word: &str) -> Option<PermissionMode> {
        PermissionMode::ALL.into_iter().find(|m| m.as_str() == word)
    }
}

/// A word this build does not know (a newer Loom's mode, or `bypassPermissions`) reads as `manual`:
/// the mode that asks the most.
impl<'de> Deserialize<'de> for PermissionMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(PermissionMode::parse(&String::deserialize(d)?).unwrap_or(PermissionMode::Manual))
    }
}

/// `v` if it is a runnable provider (`pi`); anything unknown falls back to `pi`.
pub fn valid_provider(v: &str) -> String {
    if loom_engine::PROVIDERS.contains(&v) { v.to_owned() } else { "pi".to_owned() }
}

/// A project's settings with every inherited value resolved: what Loom acts on. Loom's own
/// defaults (from `Config`) are the same shape: [`Config::project_defaults`].
#[derive(Clone, Debug, PartialEq, Serialize)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct Settings {
    pub coordinator: AgentChoice,
    pub threads: AgentChoice,
    pub advisor: AgentChoice,
    pub advisor_review: AdvisorReview,
    pub permission_mode: PermissionMode,
    /// The setting as asked for. Use [`Settings::parallel_cap`] for the enforced cap.
    pub max_parallel_threads: usize,
    pub require_go_ahead: bool,
    pub auto_continue_on_limit: bool,
    pub pull_requests: bool,
    pub pr_landing_mode: PrLandingMode,
    pub safeguard_nudge: bool,
    pub autopilot: bool,
    pub autopilot_advisor_threshold: crate::autopilot::AutopilotAdvisorThreshold,
    pub autopilot_max_loops: u8,
    pub autopilot_fix_verification: bool,
    pub autopilot_rebase_policy: crate::autopilot::RebasePolicy,
    pub notifications: NotifyMode,
    pub memory_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Config::default().project_defaults()
    }
}

impl Settings {
    /// The enforced cap: the setting clamped to the app's hard ceiling.
    pub fn parallel_cap(&self) -> usize {
        self.max_parallel_threads.clamp(1, HARD_MAX_PARALLEL)
    }
}

/// One overridable project setting, for the "Uses Loom default" / "Reset to default" UI and the
/// hub's reset command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
pub enum Overridable {
    Coordinator,
    Threads,
    Advisor,
    AdvisorReview,
    PermissionMode,
    MaxParallel,
    RequireGoAhead,
    AutoContinueOnLimit,
    PullRequests,
    PrLandingMode,
    SafeguardNudge,
    Autopilot,
    AutopilotAdvisorThreshold,
    AutopilotMaxLoops,
    AutopilotFixVerification,
    AutopilotRebasePolicy,
    Notifications,
    MemoryEnabled,
}

impl Overridable {
    pub const ALL: [Overridable; 18] = [
        Overridable::Coordinator,
        Overridable::Threads,
        Overridable::Advisor,
        Overridable::AdvisorReview,
        Overridable::PermissionMode,
        Overridable::MaxParallel,
        Overridable::RequireGoAhead,
        Overridable::AutoContinueOnLimit,
        Overridable::PullRequests,
        Overridable::PrLandingMode,
        Overridable::SafeguardNudge,
        Overridable::Autopilot,
        Overridable::AutopilotAdvisorThreshold,
        Overridable::AutopilotMaxLoops,
        Overridable::AutopilotFixVerification,
        Overridable::AutopilotRebasePolicy,
        Overridable::Notifications,
        Overridable::MemoryEnabled,
    ];
}

impl Project {
    pub fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|r| r.name == name)
    }
    /// The repository a suggester meant: its name exactly, then ignoring case, then a path to the
    /// checkout, inside it, or ending in the repository's name.
    pub fn find_repo(&self, named: &str) -> Option<&Repo> {
        let named = named.trim();
        if named.is_empty() {
            return None;
        }
        if let Some(r) = self.repo(named).or_else(|| self.repos.iter().find(|r| r.name.eq_ignore_ascii_case(named))) {
            return Some(r);
        }
        if !named.contains('/') {
            return None;
        }
        let path = std::path::Path::new(named.trim_end_matches('/'));
        self.repos.iter().find(|r| path.starts_with(r.path.trim_end_matches('/'))).or_else(|| {
            let last = path.file_name()?.to_str()?;
            self.repos.iter().find(|r| r.name.eq_ignore_ascii_case(last))
        })
    }
    /// Where a suggested thread runs. `"kind":"research"` always runs without a repository. A
    /// named repository is matched by [`Project::find_repo`]. With none matched, a single-repo
    /// project uses its repository when the suggestion asked for code, or when a thread's report
    /// left the kind out (threads suggest follow-up code work; they mark research explicitly).
    /// Anything else runs as research. Idempotent: a placed suggestion places the same again.
    pub fn place_suggestion(&self, s: &Suggestion, from_thread: bool) -> Suggestion {
        let kind = s.kind.as_deref().and_then(ThreadKind::parse);
        if kind == Some(ThreadKind::Research) {
            return Suggestion { repo: None, kind: Some("research".into()), ..s.clone() };
        }
        let wants_code = kind == Some(ThreadKind::Code) || (from_thread && s.kind.as_deref().is_none_or(|k| k.trim().is_empty()));
        let found = s.repo.as_deref().and_then(|r| self.find_repo(r)).or(match self.repos.as_slice() {
            [only] if wants_code => Some(only),
            _ => None,
        });
        match found {
            Some(r) => Suggestion { repo: Some(r.name.clone()), kind: Some("code".into()), ..s.clone() },
            None => Suggestion { repo: None, kind: Some("research".into()), ..s.clone() },
        }
    }
    /// Every setting resolved: the project's override where it has one, the Loom default where not.
    pub fn effective(&self, d: &Settings) -> Settings {
        Settings {
            coordinator: self.coordinator.clone().unwrap_or_else(|| d.coordinator.clone()),
            threads: self.threads.clone().unwrap_or_else(|| d.threads.clone()),
            advisor: self.advisor.clone().unwrap_or_else(|| d.advisor.clone()),
            advisor_review: self.advisor_review.unwrap_or(d.advisor_review),
            permission_mode: self.permission_mode.unwrap_or(d.permission_mode),
            max_parallel_threads: self.max_parallel_threads.unwrap_or(d.max_parallel_threads),
            require_go_ahead: self.require_go_ahead.unwrap_or(d.require_go_ahead),
            auto_continue_on_limit: self.auto_continue_on_limit.unwrap_or(d.auto_continue_on_limit),
            pull_requests: self.pull_requests.unwrap_or(d.pull_requests),
            pr_landing_mode: self.pr_landing_mode.unwrap_or(d.pr_landing_mode),
            safeguard_nudge: self.safeguard_nudge.unwrap_or(d.safeguard_nudge),
            autopilot: self.autopilot.unwrap_or(d.autopilot),
            autopilot_advisor_threshold: self.autopilot_advisor_threshold.unwrap_or(d.autopilot_advisor_threshold),
            autopilot_max_loops: crate::autopilot::clamp_max_loops(self.autopilot_max_loops.unwrap_or(d.autopilot_max_loops)),
            autopilot_fix_verification: self.autopilot_fix_verification.unwrap_or(d.autopilot_fix_verification),
            autopilot_rebase_policy: self.autopilot_rebase_policy.unwrap_or(d.autopilot_rebase_policy),
            notifications: self.notifications.unwrap_or(d.notifications),
            memory_enabled: self.memory_enabled.unwrap_or(d.memory_enabled),
        }
    }
    /// Whether the project overrides this setting (otherwise it uses the Loom default).
    pub fn overrides(&self, f: Overridable) -> bool {
        match f {
            Overridable::Coordinator => self.coordinator.is_some(),
            Overridable::Threads => self.threads.is_some(),
            Overridable::Advisor => self.advisor.is_some(),
            Overridable::AdvisorReview => self.advisor_review.is_some(),
            Overridable::PermissionMode => self.permission_mode.is_some(),
            Overridable::MaxParallel => self.max_parallel_threads.is_some(),
            Overridable::RequireGoAhead => self.require_go_ahead.is_some(),
            Overridable::AutoContinueOnLimit => self.auto_continue_on_limit.is_some(),
            Overridable::PullRequests => self.pull_requests.is_some(),
            Overridable::PrLandingMode => self.pr_landing_mode.is_some(),
            Overridable::SafeguardNudge => self.safeguard_nudge.is_some(),
            Overridable::Autopilot => self.autopilot.is_some(),
            Overridable::AutopilotAdvisorThreshold => self.autopilot_advisor_threshold.is_some(),
            Overridable::AutopilotMaxLoops => self.autopilot_max_loops.is_some(),
            Overridable::AutopilotFixVerification => self.autopilot_fix_verification.is_some(),
            Overridable::AutopilotRebasePolicy => self.autopilot_rebase_policy.is_some(),
            Overridable::Notifications => self.notifications.is_some(),
            Overridable::MemoryEnabled => self.memory_enabled.is_some(),
        }
    }
    /// Drop the override, so the setting uses the Loom default again.
    pub fn clear_override(&mut self, f: Overridable) {
        match f {
            Overridable::Coordinator => self.coordinator = None,
            Overridable::Threads => self.threads = None,
            Overridable::Advisor => self.advisor = None,
            Overridable::AdvisorReview => self.advisor_review = None,
            Overridable::PermissionMode => self.permission_mode = None,
            Overridable::MaxParallel => self.max_parallel_threads = None,
            Overridable::RequireGoAhead => self.require_go_ahead = None,
            Overridable::AutoContinueOnLimit => self.auto_continue_on_limit = None,
            Overridable::PullRequests => self.pull_requests = None,
            Overridable::PrLandingMode => self.pr_landing_mode = None,
            Overridable::SafeguardNudge => self.safeguard_nudge = None,
            Overridable::Autopilot => self.autopilot = None,
            Overridable::AutopilotAdvisorThreshold => self.autopilot_advisor_threshold = None,
            Overridable::AutopilotMaxLoops => self.autopilot_max_loops = None,
            Overridable::AutopilotFixVerification => self.autopilot_fix_verification = None,
            Overridable::AutopilotRebasePolicy => self.autopilot_rebase_policy = None,
            Overridable::Notifications => self.notifications = None,
            Overridable::MemoryEnabled => self.memory_enabled = None,
        }
    }
    #[cfg(test)]
    pub fn has_overrides(&self) -> bool {
        Overridable::ALL.iter().any(|&f| self.overrides(f))
    }
}

/// The engine's thread states, each with the facts it needs. What the user sees is
/// [`DisplayState`]; [`ThreadState::kind`] is the bare state.
///
/// On disk (`thread.json`, checkpoint rows) a state is an object tagged by `kind`; a waiting state
/// adds what it waits on, tagged by `on`. Files from before this shape held a word with a flat
/// `reason` and park and retry fields beside it: [`upgrade_state`] reads those.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThreadState {
    /// Not started yet, or behind the parallel cap (`why` says so).
    Queued { why: String },
    Working,
    WaitingOnYou(Wait),
    ReadyForReview { why: String },
    /// The branch is being merged.
    Landing,
    Idle { why: String },
    /// The turn ended in an error or the worker died mid-turn. Resumable: a message, or Resume,
    /// continues the same session. `retry`: a transient service error, which Loom retries once by
    /// itself.
    Failed { why: String, retry: Option<Retry> },
    /// The turn was stopped on purpose (Stop, quit, pause). Resumable like `Failed`.
    Stopped { why: String },
    /// Closed at `at` (unix seconds). `None`: an older Loom closed it without saying when, so it
    /// is never old enough for its checkpoints, raw logs or builds to be cleaned up.
    Resolved { at: Option<i64>, why: String },
}

impl Default for ThreadState {
    fn default() -> Self {
        ThreadState::Queued { why: String::new() }
    }
}

/// What a thread in [`ThreadState::WaitingOnYou`] waits on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Wait {
    /// A tool asks for permission. `tool` is its label (`Bash`, `BuildProject (xcode)`); `ask` is
    /// the one-line ask for the sidebar (`allow Bash to run make test`), empty when not known.
    Permission { tool: String, ask: String },
    /// The thread (a question, a report that needs input or is blocked) or the coordinator asks
    /// the user something.
    Asked { text: String },
    /// A usage limit parked the thread.
    Limit(LimitPark),
    /// The last local merge hit conflicts in these paths.
    MergeConflict { paths: String },
}

/// The single automatic retry after a transient service error (529, 429, a timeout, a 5xx).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// Unix seconds the retry fires.
    pub at: i64,
    /// Plain-language cause, for the retry's notice and prompt.
    pub cause: String,
    /// Unix seconds the error stopped the thread.
    pub stopped_at: i64,
}

/// [`ThreadState`] without its facts: what the coordinator's `set_thread_state` names, and what
/// counts and comparisons use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StateKind {
    Queued,
    Working,
    WaitingOnYou,
    ReadyForReview,
    Landing,
    Idle,
    Failed,
    Stopped,
    Resolved,
}

impl StateKind {
    /// The state an engine word names (what is stored, and what the coordinator's
    /// `set_thread_state` action takes).
    pub fn parse(s: &str) -> Option<StateKind> {
        Some(match s {
            "queued" => StateKind::Queued,
            "working" => StateKind::Working,
            "waiting_on_you" => StateKind::WaitingOnYou,
            "ready_for_review" => StateKind::ReadyForReview,
            "landing" => StateKind::Landing,
            "idle" => StateKind::Idle,
            "failed" => StateKind::Failed,
            "stopped" => StateKind::Stopped,
            "resolved" => StateKind::Resolved,
            _ => return None,
        })
    }
}

impl From<StateKind> for ThreadState {
    /// The state with no facts (see [`ThreadState::from_old`]).
    fn from(k: StateKind) -> Self {
        ThreadState::from_old(k, "")
    }
}

impl ThreadState {
    pub fn kind(&self) -> StateKind {
        match self {
            ThreadState::Queued { .. } => StateKind::Queued,
            ThreadState::Working => StateKind::Working,
            ThreadState::WaitingOnYou(_) => StateKind::WaitingOnYou,
            ThreadState::ReadyForReview { .. } => StateKind::ReadyForReview,
            ThreadState::Landing => StateKind::Landing,
            ThreadState::Idle { .. } => StateKind::Idle,
            ThreadState::Failed { .. } => StateKind::Failed,
            ThreadState::Stopped { .. } => StateKind::Stopped,
            ThreadState::Resolved { .. } => StateKind::Resolved,
        }
    }
    pub fn is(&self, k: StateKind) -> bool {
        self.kind() == k
    }
    /// How an older Loom's state word and flat reason read: the reason says what a waiting
    /// thread waits on. No retry, a park that resumes only by hand, no close time. For old
    /// files ([`upgrade_state`]) and hand-written fixtures; code that knows the facts builds the
    /// variant itself.
    pub fn from_old(kind: StateKind, reason: &str) -> ThreadState {
        let why = reason.to_owned();
        match kind {
            StateKind::Queued => ThreadState::Queued { why },
            StateKind::Working => ThreadState::Working,
            StateKind::Landing => ThreadState::Landing,
            StateKind::ReadyForReview => ThreadState::ReadyForReview { why },
            StateKind::Idle => ThreadState::Idle { why },
            StateKind::Stopped => ThreadState::Stopped { why },
            StateKind::Failed => ThreadState::Failed { why, retry: None },
            StateKind::Resolved => ThreadState::Resolved { at: None, why },
            StateKind::WaitingOnYou => ThreadState::WaitingOnYou(match (reason.strip_prefix("Needs permission: "), reason.strip_prefix("Merge conflict: ")) {
                (Some(tool), _) => Wait::Permission { tool: tool.to_owned(), ask: String::new() },
                (_, Some(paths)) => Wait::MergeConflict { paths: paths.to_owned() },
                _ if reason == "Usage limit reached" => Wait::Limit(LimitPark { since: 0, resets_at: None, auto: false }),
                _ => Wait::Asked { text: why },
            }),
        }
    }
    pub fn asked(text: impl Into<String>) -> Self {
        ThreadState::WaitingOnYou(Wait::Asked { text: text.into() })
    }
    /// The line shown under the thread's title: why it is in this state, empty when that goes
    /// without saying.
    pub fn reason(&self) -> std::borrow::Cow<'_, str> {
        use std::borrow::Cow;
        match self {
            ThreadState::Working | ThreadState::Landing => Cow::Borrowed(""),
            ThreadState::Queued { why } | ThreadState::ReadyForReview { why } | ThreadState::Idle { why } | ThreadState::Failed { why, .. } | ThreadState::Stopped { why } | ThreadState::Resolved { why, .. } => Cow::Borrowed(why),
            ThreadState::WaitingOnYou(w) => match w {
                Wait::Permission { tool, .. } => Cow::Owned(format!("Needs permission: {tool}")),
                Wait::Asked { text } => Cow::Borrowed(text),
                Wait::Limit(_) => Cow::Borrowed("Usage limit reached"),
                Wait::MergeConflict { paths } => Cow::Owned(format!("Merge conflict: {paths}")),
            },
        }
    }
    pub fn wait(&self) -> Option<&Wait> {
        if let ThreadState::WaitingOnYou(w) = self { Some(w) } else { None }
    }
    /// The usage-limit park, while the thread is parked on one.
    pub fn park(&self) -> Option<&LimitPark> {
        if let ThreadState::WaitingOnYou(Wait::Limit(p)) = self { Some(p) } else { None }
    }
    /// The automatic retry a transient service error scheduled, while it is pending.
    pub fn retry(&self) -> Option<&Retry> {
        if let ThreadState::Failed { retry, .. } = self { retry.as_ref() } else { None }
    }
    /// Unix seconds the thread was closed, while it is.
    pub fn resolved_at(&self) -> Option<i64> {
        if let ThreadState::Resolved { at, .. } = self { *at } else { None }
    }
}

/// The state a user sees: nine of them, the one mapping from the engine's [`ThreadState`]
/// (plus the limit park) to words, Overview groups and the coordinator's prompt. The engine,
/// its state machine and everything on disk keep [`ThreadState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayState {
    WaitingOnYou,
    ReadyForReview,
    /// `WaitingOnYou` because a usage limit parked the thread. `manual`: Loom will not resume it
    /// by itself (no reset reported, auto-continue off, or it already auto-resumed once).
    ParkedOnLimit { manual: bool },
    Working,
    Queued,
    /// The engine's `Landing`: the branch is being merged.
    Merging,
    /// The turn errored or the worker died. Resume picks the session up again.
    Failed,
    /// Stopped by the user, a quit or a pause. Resume picks the session up again.
    Stopped,
    /// The engine's `Idle` and `Resolved`: nothing is running and nothing is asked of the user.
    /// A resolved thread still offers Reopen and an idle one still takes a message.
    Done,
}

impl DisplayState {
    /// Every display state in Overview order (the parked one once, as auto).
    pub const ALL: [DisplayState; 9] = [
        DisplayState::WaitingOnYou,
        DisplayState::Failed,
        DisplayState::ReadyForReview,
        DisplayState::ParkedOnLimit { manual: false },
        DisplayState::Working,
        DisplayState::Queued,
        DisplayState::Merging,
        DisplayState::Stopped,
        DisplayState::Done,
    ];

    pub fn of(state: &ThreadState) -> DisplayState {
        match state {
            ThreadState::WaitingOnYou(Wait::Limit(p)) => DisplayState::ParkedOnLimit { manual: !p.auto },
            ThreadState::WaitingOnYou(_) => DisplayState::WaitingOnYou,
            ThreadState::ReadyForReview { .. } => DisplayState::ReadyForReview,
            ThreadState::Working => DisplayState::Working,
            // A thread waiting on an automatic retry presents as neutral Queued everywhere, so it
            // never trips Failed banners, Dock badges or sidebar attention marks.
            ThreadState::Queued { .. } | ThreadState::Failed { retry: Some(_), .. } => DisplayState::Queued,
            ThreadState::Landing => DisplayState::Merging,
            ThreadState::Failed { .. } => DisplayState::Failed,
            ThreadState::Stopped { .. } => DisplayState::Stopped,
            ThreadState::Idle { .. } | ThreadState::Resolved { .. } => DisplayState::Done,
        }
    }

    /// The Overview group key (`group:<key>`) and a stable identifier for scenes and tests.
    pub fn key(self) -> &'static str {
        match self {
            DisplayState::WaitingOnYou => "waiting_on_you",
            DisplayState::ReadyForReview => "ready_for_review",
            DisplayState::ParkedOnLimit { .. } => "parked_on_limit",
            DisplayState::Working => "working",
            DisplayState::Queued => "queued",
            DisplayState::Merging => "merging",
            DisplayState::Failed => "failed",
            DisplayState::Stopped => "stopped",
            DisplayState::Done => "done",
        }
    }

    /// The words for this state, everywhere it is named (pills, group headers, accessible
    /// labels, the coordinator's thread table).
    pub fn label(self) -> &'static str {
        match self {
            DisplayState::WaitingOnYou => "Waiting on you",
            DisplayState::ReadyForReview => "Ready for review",
            DisplayState::ParkedOnLimit { .. } => "Parked on limit",
            DisplayState::Working => "Working",
            DisplayState::Queued => "Queued",
            DisplayState::Merging => "Merging",
            DisplayState::Failed => "Failed",
            DisplayState::Stopped => "Stopped",
            DisplayState::Done => "Done",
        }
    }

    /// Overview order: the order of [`DisplayState::ALL`].
    pub fn rank(self) -> usize {
        DisplayState::ALL.iter().position(|d| d.key() == self.key()).unwrap_or(usize::MAX)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitFacts {
    pub ahead: u32,
    pub dirty: bool,
    /// The thread's branch is reachable from the base branch (landed outside the app or by merge).
    pub landed: bool,
    /// The branch's HEAD commit oid when facts were read; `None` for a thread without a branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// A model/effort switch requested while a Pi thread is mid-turn, applied automatically when the
/// turn completes (or at the next spawn if the turn ended Failed or Stopped).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingModel {
    pub model: String,
    pub effort: String,
}

/// Config and base-commit snapshot bound to a thread's `native_session_id` so `ensure_session`
/// detects unexpected drift before passing `--resume`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResumeKey {
    pub model: String,
    pub effort: String,
    pub advisor_review: AdvisorReview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
}

impl ResumeKey {
    pub fn for_thread(t: &ThreadMeta, advisor_review: AdvisorReview) -> ResumeKey {
        ResumeKey {
            model: t.model.clone(),
            effort: t.effort.clone(),
            advisor_review,
            base_oid: t.base_oid().map(str::to_owned),
        }
    }

    pub fn drifted_fields(&self, other: &ResumeKey) -> Vec<&'static str> {
        let mut drifted = Vec::new();
        if self.model != other.model {
            drifted.push("model");
        }
        if self.effort != other.effort {
            drifted.push("effort");
        }
        if self.advisor_review != other.advisor_review {
            drifted.push("advisor mode");
        }
        if self.base_oid != other.base_oid {
            drifted.push("base commit");
        }
        drifted
    }
}

/// Snapshot of a thread's initial routing at creation time, kept immutable across user model or
/// effort switches so pre-turn-1 overrides still preserve Coordinator provenance.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InitialRoute {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub routed_by: RoutedBy,
}

/// A thread's `thread.json`. Read through [`upgrade_thread`], so the flat state and repository
/// fields an older Loom wrote load into [`ThreadState`] and [`Workspace`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct ThreadMeta {
    pub id: String,
    pub title: String,
    pub state: ThreadState,
    pub provider: String,
    pub native_session_id: String,
    pub model: String,
    pub effort: String,
    /// Where the thread works: a worktree of a repository, the repository itself, or a private
    /// work folder.
    pub workspace: Workspace,
    /// Working directory: the worktree for code threads, `threads/<tid>/work` otherwise. Kept,
    /// not derived: an imported thread runs in its session's own folder.
    pub cwd: String,
    /// Who started the thread.
    pub origin: ThreadOrigin,
    pub created: i64,
    pub updated: i64,
    /// Completed turns.
    pub turns: u32,
    /// The provider session exists (first spawn succeeded): later spawns use `--resume`.
    pub started: bool,
    /// Hash of the memory index this thread last saw, for `<memory_update>` injection.
    pub memory_rev: String,
    /// Hash of the full context snapshot in `brief.md` ("what did this thread know?").
    pub context_hash: String,
    pub git: GitFacts,
    /// Skip or expected-failure markers the thread added to tests that existed at its base, as
    /// `file: line` (`git::silenced_tests`). Kept so each turn reports only new ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub silenced_tests: Vec<String>,
    /// Last report summary, bounded, for the coordinator's thread table and the Overview row.
    pub last_report: String,
    /// Last cumulative cost the provider reported for `native_session_id` (amendment A2).
    pub cost_checkpoint_usd: f64,
    /// Monotonic spawn counter used to fence events from stale processes (amendment A1).
    pub run_seq: u64,
    /// The first prompt has not been delivered yet (thread is queued or being prepared).
    pub pending_prompt: bool,
    /// Tools the user allowed "for this thread". Provider session rules die with the process,
    /// so the hub remembers the choice and answers matching prompts itself after a respawn.
    pub allowed_tools: Vec<String>,
    /// The workspace is ready (worktree created, setup command run). Tracked explicitly: a
    /// worktree folder existing does not mean its setup finished.
    pub prepared: bool,
    /// Auto-continue after a usage limit already fired once; it is not re-armed until a turn
    /// completes normally, so a limit that keeps rejecting cannot loop unattended.
    pub limit_continued: bool,
    /// An automatic transient retry already fired once; re-armed only after a turn completes.
    pub retried: bool,
    /// The chat was reverted onto a fresh provider session: the next message must carry the
    /// conversation so far, because the agent has no memory of it.
    pub reseed: bool,
    /// The git tree the worktree is expected to hold: what the last checkpoint recorded, or what
    /// the last revert restored. A different tree means something changed outside the thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_tree: Option<String>,
    /// The agent's own task list for its work (`crate::steps`); none for pi, or before one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<crate::steps::TaskList>,
    /// The providers this thread has run on, oldest first. The provider is a property of a
    /// segment, not of the thread: `provider` / `native_session_id` above are the current
    /// segment's. Empty for a thread that has only ever had one (see [`ThreadMeta::provider_trail`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    /// A handoff packet (a file name under the thread's `handoffs/`) that the next message
    /// delivered to the provider must carry, because the session it goes to is new.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_packet: Option<String>,
    /// The pull request opened for this thread's branch (opt-in, see [`Project::pull_requests`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<crate::pr::PullRequest>,
    /// Persisted head-pinned PR attention dedup keys and one-time merged/closed notice state.
    #[serde(default, skip_serializing_if = "crate::pr::PrNoticeState::is_empty")]
    pub pr_notices: crate::pr::PrNoticeState,
    /// Seconds this thread has spent in turns (summed over ended turns).
    pub work_secs: i64,
    /// Set for a thread imported from a CLI's own session store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported: Option<Imported>,
    /// Deterministic per-thread port-offset slot (1-based: `LOOM_PORT_OFFSET = slot * 10`).
    /// Allocated as the lowest free slot >= 1 among active (non-resolved) code threads across all
    /// loaded projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_slot: Option<u32>,
    /// True while the thread is working on a Coordinator-assigned turn (cleared on `Completed`).
    pub coord_pending: bool,
    /// True when the current turn was driven directly by the user in the thread pane (so its
    /// completion does not wake the Coordinator).
    pub user_driven: bool,
    /// Per-thread "Quiet reports" toggle: non-failure updates attach as quiet notes to the
    /// Coordinator's next turn instead of waking it on their own. Failures still wake it.
    #[serde(skip_serializing_if = "is_false")]
    pub quiet: bool,
    /// Models this thread has run on, oldest first, deduplicated across consecutive turns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub model_trail: Vec<String>,
    /// Live per-model thinking levels reported by Pi for this thread's active model.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub thinking_levels: Vec<String>,
    /// A model/effort switch queued while this Pi thread was mid-turn. Kept across Failed/Stopped
    /// so it applies on the next start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_model: Option<PendingModel>,
    /// One-line notice when Pi adjusted a requested thinking level (e.g. "Effort set to low:
    /// Gemini 4 Argon has no minimal."). Cleared on next turn or next manual change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_notice: Option<String>,
    /// Threads that must land before this one (`crate::readiness`). A link goes when its
    /// prerequisite lands; until then the thread is held off Ready to land.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<AfterLink>,
    /// Threads this one asked something with `"wait": true` and waits to hear from
    /// (`crate::readiness::Hold::Waiting`). Replaced at each of this thread's turn ends; a reply,
    /// the peer's turn ending without one, its deletion or Stop waiting clears an entry.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<PeerWait>,
    /// Titles of peers whose turn ended without answering this thread's wait: a "no reply from"
    /// fact until this thread's next turn ends.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub no_reply: Vec<String>,
    /// Branch head (or `"none"` for a thread without a branch) at which the done-with-unsettled
    /// safeguard nudge last fired, so the same `(thread, head)` is never nudged twice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safeguard_nudged_head: Option<String>,
    /// Per-thread Auto-pilot opt-in/opt-out override (`None` inherits the project setting).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autopilot: Option<bool>,
    /// Persisted Auto-pilot shepherding state (stage, loop count, finding signature, user pause).
    #[serde(default, skip_serializing_if = "crate::autopilot::ThreadAutopilot::is_default")]
    pub autopilot_state: crate::autopilot::ThreadAutopilot,
    /// Who chose this thread's current model/effort (`default`, `coordinator`, `user`, `escalated`).
    #[serde(default, skip_serializing_if = "RoutedBy::is_default")]
    pub routed_by: RoutedBy,
    /// Immutable snapshot of the thread's original route at creation time (preserves Coordinator
    /// provenance even if the user overrides model/effort before Turn 1 finishes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_route: Option<InitialRoute>,
    /// Config and base-commit snapshot bound to `native_session_id` (detects unexpected drift on
    /// `--resume` without breaking legacy `thread.json` files or explicit user model switches).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_key: Option<ResumeKey>,
    /// Initial commit OID to create a forked worktree at while keeping `Workspace::Worktree::base_oid`
    /// pinned to the source thread's base. Cleared once `on_prepared` completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_oid: Option<String>,
    /// Source thread id when this thread was forked into a new worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
    /// Parent decision-gated thread id when this follow-up thread was spawned from a decision card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_from: Option<String>,
    /// Constellation Idea lineage when this thread was launched from a proactive Idea strand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idea_lineage: Option<crate::ideas::IdeaLineage>,
    /// Recurring schedule job id when this thread was launched by a project schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_job_id: Option<String>,
    /// Cumulative USD spend accumulated across turns of this run (enforces per-run cap).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub run_spend_usd: f64,
}

/// "This thread waits for `on` to answer": recorded only for a delivered message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerWait {
    /// The peer's id.
    pub on: String,
    /// Its title when the message went, for when it is deleted.
    pub title: String,
    /// Unix seconds the message went.
    pub since: i64,
    /// The peer's completed turns when the message went: a turn that ends after it had the
    /// chance to answer.
    pub on_turns: u32,
}

/// "This thread lands after `on`": one link of a land-order chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AfterLink {
    /// The prerequisite's id.
    pub on: String,
    /// Its title when the link was made, for when it is deleted.
    pub title: String,
    /// Its branch when the link was made, to tell a stacked branch after it is deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub source: LinkSource,
    pub added: i64,
}

/// Who made an [`AfterLink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkSource {
    Coordinator,
    Thread,
    User,
    /// The thread's base is the prerequisite's branch (a stacked branch).
    Base,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// One stretch of a thread on one provider session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub provider: String,
    pub native_session_id: String,
    /// Unix seconds the segment began, and the thread's completed turns at that point.
    pub since: i64,
    #[serde(default)]
    pub since_turn: u32,
    /// The transcript item that opens the segment (the handoff event), 0 for the first segment.
    #[serde(default)]
    pub since_n: u64,
}

/// Where an imported thread came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Imported {
    pub provider: String,
    /// The CLI's own session id and the record it was read from.
    pub session_id: String,
    pub source: String,
    pub at: i64,
    /// Transcript items copied from the CLI's record (everything after them was run by Loom).
    #[serde(default)]
    pub items: u64,
    /// The CLI session cannot be resumed (the reason is in `note`): the transcript is shown
    /// read-only and "Continue as new thread" seeds a fresh thread from it.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The session's record file, when the CLI resumes by file rather than by id (pi).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
}

/// What a thread works on. The files hold `code` or `research`; a thread file with any other word
/// reads as `research`, which is how every reader already treated it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    /// Has a repository: a worktree of it, or the repository itself.
    Code,
    /// A private work folder, no repository.
    #[default]
    Research,
}

impl ThreadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ThreadKind::Code => "code",
            ThreadKind::Research => "research",
        }
    }

    /// The kind a word names, ignoring case and space; `None` for any other word.
    pub fn parse(word: &str) -> Option<ThreadKind> {
        match word.trim().to_ascii_lowercase().as_str() {
            "code" => Some(ThreadKind::Code),
            "research" => Some(ThreadKind::Research),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for ThreadKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(ThreadKind::parse(&String::deserialize(d)?).unwrap_or_default())
    }
}

/// Who started a thread. The files hold the lower-case word; a word this build does not know
/// (an older Loom wrote `fanout`) is kept as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThreadOrigin {
    #[default]
    User,
    Coordinator,
    /// The user started it from a suggestion card.
    Suggestion,
    /// A handoff or an imported session started it.
    Import,
    /// Forked from an existing worktree thread's committed HEAD.
    Fork,
    /// Checked out from a GitHub pull request ref (`refs/pull/<N>/head`).
    PullRequest,
    /// Started by a per-project recurring schedule.
    Scheduled,
    Other(String),
}

impl ThreadOrigin {
    pub fn as_str(&self) -> &str {
        match self {
            ThreadOrigin::User => "user",
            ThreadOrigin::Coordinator => "coordinator",
            ThreadOrigin::Suggestion => "suggestion",
            ThreadOrigin::Import => "import",
            ThreadOrigin::Fork => "fork",
            ThreadOrigin::PullRequest => "pull_request",
            ThreadOrigin::Scheduled => "scheduled",
            ThreadOrigin::Other(word) => word,
        }
    }
}

impl Serialize for ThreadOrigin {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThreadOrigin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(d)?.as_str() {
            "user" => ThreadOrigin::User,
            "coordinator" => ThreadOrigin::Coordinator,
            "suggestion" => ThreadOrigin::Suggestion,
            "import" => ThreadOrigin::Import,
            "fork" => ThreadOrigin::Fork,
            "pull_request" => ThreadOrigin::PullRequest,
            "scheduled" => ThreadOrigin::Scheduled,
            other => ThreadOrigin::Other(other.to_owned()),
        })
    }
}

/// Where a message goes: the project's coordinator, or one of its threads.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Target {
    Coordinator,
    Thread(String),
}

impl Target {
    /// The thread's id, or `None` for the coordinator.
    pub fn thread(&self) -> Option<&str> {
        match self {
            Target::Coordinator => None,
            Target::Thread(tid) => Some(tid),
        }
    }
}

/// What a desktop notification is about. `NotifyMode::wants` decides which ones go out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum NotifyKind {
    /// The coordinator posted.
    Coordinator,
    /// A thread failed.
    ThreadError,
    /// A thread waits on the user.
    NeedsInput,
    /// A thread parked on a usage limit.
    Parked,
    /// A thread finished a turn.
    Turn,
}

impl NotifyKind {
    /// The word in a notification's id.
    pub fn as_str(self) -> &'static str {
        match self {
            NotifyKind::Coordinator => "coordinator",
            NotifyKind::ThreadError => "thread_error",
            NotifyKind::NeedsInput => "thread_needs_input",
            NotifyKind::Parked => "thread_parked",
            NotifyKind::Turn => "thread_turn",
        }
    }
}

/// Allocate the lowest free 1-based port slot not held by any non-resolved thread.
pub fn allocate_port_slot<'a>(threads: impl IntoIterator<Item = &'a ThreadMeta>) -> u32 {
    let used: std::collections::HashSet<u32> = threads
        .into_iter()
        .filter(|t| t.state.kind() != StateKind::Resolved)
        .filter_map(|t| t.port_slot)
        .collect();
    (1u32..).find(|s| !used.contains(s)).unwrap_or(1)
}

impl ThreadMeta {
    /// A new thread: queued, with its first prompt waiting. The caller sets where it runs
    /// (`provider`, `model`, `effort`, `kind`, `cwd` and the repository fields) with struct update.
    pub fn new(id: impl Into<String>, title: impl Into<String>, origin: ThreadOrigin, now: i64) -> ThreadMeta {
        let scheduled = origin == ThreadOrigin::Scheduled;
        ThreadMeta {
            id: id.into(),
            title: title.into(),
            // Only a user's own thread (or a quiet scheduled run) starts without the coordinator waiting on it.
            coord_pending: !matches!(origin, ThreadOrigin::User | ThreadOrigin::Scheduled),
            quiet: scheduled,
            origin,
            created: now,
            updated: now,
            pending_prompt: true,
            ..ThreadMeta::default()
        }
    }
    /// True when this thread was launched by a recurring per-project schedule.
    pub fn is_scheduled(&self) -> bool {
        self.origin == ThreadOrigin::Scheduled || self.schedule_job_id.is_some()
    }
    /// Preserve the thread's pre-switch route in `initial_route` if it was not captured yet.
    pub fn ensure_initial_route(&mut self) {
        if self.initial_route.is_none() && (!self.model.is_empty() || !self.effort.is_empty()) {
            self.initial_route = Some(InitialRoute {
                provider: self.provider.clone(),
                model: self.model.clone(),
                effort: self.effort.clone(),
                routed_by: self.routed_by,
            });
        }
    }
    /// Port offset derived from [`Self::port_slot`]: `slot * PORT_OFFSET_STRIDE`.
    pub fn port_offset(&self) -> Option<u32> {
        self.port_slot.filter(|&s| s >= 1).and_then(|s| s.checked_mul(PORT_OFFSET_STRIDE))
    }
    /// The thread cannot be sent messages: a read-only import, or a thread that ran on an engine
    /// Loom no longer runs (it loads like a read-only import).
    pub fn read_only(&self) -> bool {
        self.retired_engine() || self.imported.as_ref().is_some_and(|i| i.read_only)
    }
    /// The thread names an engine Loom cannot run.
    pub fn retired_engine(&self) -> bool {
        !self.provider.is_empty() && !loom_engine::PROVIDERS.contains(&self.provider.as_str())
    }
    /// The state the user sees (see [`DisplayState`]).
    pub fn display_state(&self) -> DisplayState {
        DisplayState::of(&self.state)
    }
    /// [`ThreadState::reason`] of the thread's state.
    pub fn reason(&self) -> std::borrow::Cow<'_, str> {
        self.state.reason()
    }
    /// [`reason`](Self::reason) as the user reads it: a permission wait is the request itself
    /// ("Allow Bash?"), not the stored "Needs permission: Bash" tag.
    pub fn reason_words(&self) -> std::borrow::Cow<'_, str> {
        if let ThreadState::WaitingOnYou(Wait::Permission { tool, .. }) = &self.state {
            std::borrow::Cow::Owned(format!("Allow {tool}?"))
        } else {
            self.reason()
        }
    }
    /// The thread's workspace never became ready because the repository's setup command failed:
    /// pressing Resume prepares it again (re-runs setup).
    pub fn setup_failed(&self) -> bool {
        !self.prepared && matches!(self.state, ThreadState::Failed { .. }) && self.reason().contains(SETUP_FAILED)
    }
    /// Code (with a repository) or research.
    pub fn kind(&self) -> ThreadKind {
        match self.workspace {
            Workspace::Research => ThreadKind::Research,
            Workspace::Worktree { .. } | Workspace::InRepo { .. } => ThreadKind::Code,
        }
    }
    /// The repository's name. `None` for a research thread, and for a code thread an older Loom
    /// wrote without one (a fan-out thread kept only its branch), which reads as it always did.
    pub fn repo(&self) -> Option<&str> {
        match &self.workspace {
            Workspace::Worktree { repo, .. } | Workspace::InRepo { repo, .. } => Some(repo.as_str()).filter(|r| !r.is_empty()),
            Workspace::Research => None,
        }
    }
    /// The base branch, for a thread with a repository (`None` when an older Loom wrote none).
    pub fn base(&self) -> Option<&str> {
        match &self.workspace {
            Workspace::Worktree { base, .. } | Workspace::InRepo { base, .. } => Some(base.as_str()).filter(|b| !b.is_empty()),
            Workspace::Research => None,
        }
    }
    /// The thread's own branch, for a thread with a worktree.
    pub fn branch(&self) -> Option<&str> {
        if let Workspace::Worktree { branch, .. } = &self.workspace { Some(branch) } else { None }
    }
    /// The commit a worktree's branch forked from, once the worktree is prepared.
    pub fn base_oid(&self) -> Option<&str> {
        if let Workspace::Worktree { base_oid, .. } = &self.workspace { base_oid.as_deref() } else { None }
    }
    /// Every provider this thread has run on, in order, without repeats in a row.
    pub fn provider_trail(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in self.segments.iter().map(|s| s.provider.clone()).chain([self.provider.clone()]) {
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
        out
    }
    /// Every model this thread has run on, in order, without repeats in a row.
    pub fn model_trail(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in self.model_trail.iter().cloned().chain(std::iter::once(self.model.clone())) {
            if !m.is_empty() && out.last() != Some(&m) {
                out.push(m);
            }
        }
        out
    }
}

/// Where a thread works. Its folder is [`ThreadMeta::cwd`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Workspace {
    /// A worktree of `repo` on its own branch. `base_oid`: the commit the branch forked from,
    /// pinned when the worktree is prepared (no fetch, never re-resolved).
    Worktree { repo: String, branch: String, base: String, base_oid: Option<String> },
    /// The repository's own checkout (its worktree setting is off).
    InRepo { repo: String, base: String },
    /// A private work folder, no repository.
    #[default]
    Research,
}

impl<'de> Deserialize<'de> for ThreadMeta {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut v = serde_json::Value::deserialize(d)?;
        if let serde_json::Value::Object(m) = &mut v {
            upgrade_thread(m);
        }
        ThreadMeta::deserialize(v).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ThreadMeta {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        ThreadMeta::serialize(self, s)
    }
}

/// A `thread.json` an older Loom wrote, read into today's shape: the state word with its flat
/// `reason`, park, retry and `resolved_at` fields becomes a [`ThreadState`], and the flat `kind`,
/// `repo`, `branch`, `base` and `base_oid` become a [`Workspace`]. A thread with a repository,
/// a branch or the `code` kind is a code thread (a fan-out thread kept its branch without a
/// repository name). A `base_oid` on a thread without a branch was never read and is dropped.
fn upgrade_thread(m: &mut serde_json::Map<String, serde_json::Value>) {
    use serde_json::Value;
    let text = |m: &mut serde_json::Map<String, Value>, k: &str| match m.remove(k) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    };
    if !m.contains_key("workspace") {
        let (repo, branch, base, base_oid) = (text(m, "repo"), text(m, "branch"), text(m, "base"), text(m, "base_oid"));
        let code = text(m, "kind").is_some_and(|k| ThreadKind::parse(&k) == Some(ThreadKind::Code)) || repo.is_some() || branch.is_some();
        let (repo, base) = (repo.unwrap_or_default(), base.unwrap_or_default());
        let ws = match branch {
            _ if !code => Workspace::Research,
            Some(branch) => Workspace::Worktree { repo, branch, base, base_oid },
            None => Workspace::InRepo { repo, base },
        };
        m.insert("workspace".into(), serde_json::to_value(ws).unwrap_or_default());
    }
    upgrade_state(m, "updated");
}

/// A state an older Loom wrote as a word (`"state": "failed"`) with its facts in flat fields
/// beside it, read into a [`ThreadState`]. `at_key` names the row's own time, for facts the old
/// row did not record (when a park began, when a retried error stopped it). A row with no state at all is
/// queued, as it always read. A word this build does not know is left as it is, so the row
/// fails to load as it did before.
pub(crate) fn upgrade_state(m: &mut serde_json::Map<String, serde_json::Value>, at_key: &str) {
    use serde_json::Value;
    let word = match m.get("state") {
        None => "queued".to_owned(),
        Some(Value::String(w)) => w.clone(),
        Some(_) => return,
    };
    let Some(kind) = StateKind::parse(&word) else { return };
    let at = m.get(at_key).and_then(Value::as_i64).unwrap_or(0);
    let int = |m: &mut serde_json::Map<String, Value>, k: &str| m.remove(k).and_then(|v| v.as_i64());
    let why = match m.remove("reason") {
        Some(Value::String(s)) => s,
        _ => String::new(),
    };
    let text = |m: &mut serde_json::Map<String, Value>, k: &str| match m.remove(k) {
        Some(Value::String(s)) => s,
        _ => String::new(),
    };
    let (ask, cause) = (text(m, "ask"), text(m, "retry_cause"));
    let park = m.remove("limit_park").and_then(|v| serde_json::from_value::<LimitPark>(v).ok());
    let armed = int(m, "limit_resets_at");
    let (retry_at, retry_stopped_at, resolved_at) = (int(m, "retry_at"), int(m, "retry_stopped_at"), int(m, "resolved_at"));
    let mut state = ThreadState::from_old(kind, &why);
    match &mut state {
        ThreadState::Resolved { at: closed, .. } => *closed = resolved_at,
        ThreadState::Failed { retry, .. } => *retry = retry_at.map(|r| Retry { at: r, cause, stopped_at: retry_stopped_at.unwrap_or(at) }),
        ThreadState::WaitingOnYou(w) => match (park, armed) {
            (Some(p), _) => *w = Wait::Limit(p),
            (None, Some(r)) => *w = Wait::Limit(LimitPark { since: at, resets_at: Some(r), auto: true }),
            (None, None) => match w {
                Wait::Limit(p) => p.since = at,
                Wait::Permission { ask: a, .. } => *a = ask,
                Wait::Asked { .. } | Wait::MergeConflict { .. } => {}
            },
        },
        ThreadState::Queued { .. }
        | ThreadState::ReadyForReview { .. }
        | ThreadState::Idle { .. }
        | ThreadState::Stopped { .. }
        | ThreadState::Working
        | ThreadState::Landing => {}
    }
    m.insert("state".into(), serde_json::to_value(state).unwrap_or_default());
}

/// A thread parked on its plan's usage limit. The turn that hit the limit is kept in the
/// provider's session; resuming continues that session and never re-sends the user's message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitPark {
    /// Unix seconds the limit stopped the thread.
    pub since: i64,
    /// Unix seconds the provider said the limit resets, when it said so.
    pub resets_at: Option<i64>,
    /// Loom will resume the thread by itself shortly after `resets_at`. False means manual
    /// resume only: no reset time was reported, the project turned auto-continue off, or this
    /// limit already auto-resumed once.
    #[serde(default)]
    pub auto: bool,
}

impl LimitPark {
    /// When Loom resumes the thread by itself: the reported reset, if auto-resume is armed.
    pub fn armed(&self) -> Option<i64> {
        self.resets_at.filter(|_| self.auto)
    }
}

/// `text` with the plain-text `fallback` of each stored GenUI card after it, one block each.
/// Cards of other shapes or versions read as nothing. The row itself is never changed.
pub fn with_card_text<'a>(text: &'a str, ui: &[serde_json::Value]) -> std::borrow::Cow<'a, str> {
    let mut out = std::borrow::Cow::Borrowed(text);
    for fallback in ui.iter().filter_map(|c| c.get("fallback")?.as_str()).filter(|f| !f.is_empty()) {
        let s = out.to_mut();
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str(fallback);
    }
    out
}

/// One row of `conversation.jsonl`: its number, its time, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct ConvEntry {
    pub n: u64,
    pub ts: i64,
    pub body: ConvBody,
}

/// What a conversation row is. On disk, `kind` names the variant and the variant's fields sit
/// beside `n` and `ts`.
/// Older builds left a text or list field out of the row when it was empty, so each such
/// field reads as empty when it is missing (`serde(default)`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConvBody {
    /// A message the user sent. `attachments` are the files it named, as `attach::lines` wrote
    /// them, kept apart from `text` so the coordinator's notes about them never show in the chat.
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<String>,
    },
    /// The coordinator's reply to its `turn`. `event` is the event that turn answered
    /// (`Event::type_name`), so the timeline can mark replies nobody typed a message for. `ui`
    /// holds stored GenUI cards of builds that had them; [`with_card_text`] reads their text.
    Coordinator {
        text: String,
        #[serde(default)]
        turn: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        event: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ui: Vec<serde_json::Value>,
    },
    /// A note from Loom. `interrupted` is the user's message a quit cut off, when there was one.
    /// `memory_diff` carries the structured added/removed lines for a project memory update.
    System {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interrupted: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory_diff: Option<MemoryDiff>,
    },
    /// A thread was started: `text` is its title, `asked` its first request, so the card reads
    /// the same after a restart.
    ThreadCard {
        text: String,
        thread: String,
        #[serde(default)]
        asked: String,
    },
    /// Threads the coordinator (or a thread's report, `thread`) suggests. `text` says why.
    Suggestions(SuggestionCard),
    /// Safeguards added to `thread` (each item's `started` is the safeguard's id); `text` lists
    /// them.
    SafeguardsReceipt(SuggestionCard),
    /// Checks suggested by builds before safeguards. Shown, never written.
    CheckSuggestions(SuggestionCard),
    /// New project instructions the coordinator proposed; the user applies or dismisses them.
    Proposal { text: String, status: CardStatus },
    /// A calm routing-rule proposal surfaced by the local calibration loop; applies to `routing/rules.md`
    /// or dismisses with a 30-day cooldown.
    RoutingProposal {
        #[serde(default)]
        rule_key: String,
        #[serde(default)]
        category: String,
        #[serde(default)]
        evidence: String,
        text: String,
        #[serde(default)]
        rule_line: String,
        status: CardStatus,
    },
    /// A message the coordinator could not take; the user picks where it goes (`route`, unset
    /// while the chooser is open).
    RouteChoice {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<String>,
        #[serde(rename = "status", with = "route_status")]
        route: Option<Route>,
    },
    /// A thread's question the user answered: `text` is the pick, `asked` the question.
    DecisionReceipt {
        text: String,
        thread: String,
        #[serde(default)]
        asked: String,
    },
    Outcome(Outcome),
    /// A gated remote operation proposed by the coordinator; links to `remote_ops.json` by `op_id`.
    RemoteOp {
        op_id: String,
        #[serde(default)]
        text: String,
    },
    /// A cross-project Coordinator query (approval card, in-flight row, or 24 pt receipt);
    /// links to `project_queries.json` by `query_id`.
    ProjectQuery {
        query_id: String,
        #[serde(default)]
        text: String,
    },
    /// A message the app drew itself while the hub has not written it yet. Never on disk.
    #[serde(skip)]
    Local { text: String },
    /// A row this build cannot read, written back exactly as it was read. Shows nothing.
    #[serde(skip)]
    Unknown(Raw),
}

/// Inline diff captured when a project memory entry is saved, updated, or forgotten.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MemoryDiff {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
}

impl MemoryDiff {
    /// Compute quiet line-level added/removed diff between `prev` and `next` memory section bodies.
    /// Lists only lines actually added or removed; identical or reordered re-saves yield empty lists.
    pub fn from_change(file: &str, title: &str, prev: Option<&str>, next: Option<&str>) -> Self {
        let lines_of = |s: Option<&str>| -> Vec<String> {
            s.map(|raw| raw.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default()
        };
        let old_lines = lines_of(prev);
        let new_lines = lines_of(next);
        let removed: Vec<String> = old_lines.iter().filter(|l| !new_lines.contains(l)).cloned().collect();
        let added: Vec<String> = new_lines.iter().filter(|l| !old_lines.contains(l)).cloned().collect();
        Self { file: file.to_owned(), title: title.trim().to_owned(), added, removed }
    }
}

/// A card that lists suggested threads, or safeguards a thread got.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SuggestionCard {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default)]
    pub items: Vec<Suggestion>,
    pub status: CardStatus,
}

/// Loom's one line for a thread's ended turn: `text` is the facts after the title, `title` the
/// thread's title then (shown if the thread is gone), `told` what the turn told other threads.
/// Never sent to the coordinator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub text: String,
    pub thread: String,
    #[serde(default)]
    pub title: String,
    pub status: OutcomeStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<crate::report::ThreadMessage>,
}

/// Where a card with a lifecycle stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    Open,
    /// A legacy check suggestion the user took.
    Accepted,
    Applied,
    Dismissed,
    /// Newer suggestions came after it.
    Replaced,
    /// Every suggested thread started.
    Started,
    /// The safeguards were taken back.
    Undone,
}

/// Where the user sent a message whose automatic routing failed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum Route {
    /// The coordinator answers it in words only.
    AnswerHere,
    NewThread,
    /// Sent to this thread.
    Existing(String),
}

/// A [`ConvBody::RouteChoice`]'s pick on disk: `open` while there is none, else `answer_here`,
/// `new_thread` or `sent:<tid>`.
mod route_status {
    use super::Route;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(route: &Option<Route>, s: S) -> Result<S::Ok, S::Error> {
        match route {
            None => s.serialize_str("open"),
            Some(Route::AnswerHere) => s.serialize_str("answer_here"),
            Some(Route::NewThread) => s.serialize_str("new_thread"),
            Some(Route::Existing(tid)) => s.serialize_str(&format!("sent:{tid}")),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Route>, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "open" => Ok(None),
            "answer_here" => Ok(Some(Route::AnswerHere)),
            "new_thread" => Ok(Some(Route::NewThread)),
            _ => s.strip_prefix("sent:").map(|tid| Some(Route::Existing(tid.to_owned()))).ok_or_else(|| serde::de::Error::custom(format!("unknown route `{s}`"))),
        }
    }
}

/// How a thread's turn ended, for its [`ConvBody::Outcome`] line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeStatus {
    Ready,
    Parked,
    Waiting,
    Failed,
    Stopped,
    Done,
}

/// The word a status is stored as (its serde name), for prompts, keys and logs.
pub fn word<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

impl ConvBody {
    /// The row's words. Every kind has them; an unknown row has none.
    pub fn text(&self) -> &str {
        match self {
            ConvBody::User { text, .. }
            | ConvBody::Coordinator { text, .. }
            | ConvBody::System { text, .. }
            | ConvBody::ThreadCard { text, .. }
            | ConvBody::Suggestions(SuggestionCard { text, .. })
            | ConvBody::SafeguardsReceipt(SuggestionCard { text, .. })
            | ConvBody::CheckSuggestions(SuggestionCard { text, .. })
            | ConvBody::Proposal { text, .. }
            | ConvBody::RoutingProposal { text, .. }
            | ConvBody::RouteChoice { text, .. }
            | ConvBody::DecisionReceipt { text, .. }
            | ConvBody::Outcome(Outcome { text, .. })
            | ConvBody::RemoteOp { text, .. }
            | ConvBody::ProjectQuery { text, .. }
            | ConvBody::Local { text } => text,
            ConvBody::Unknown(_) => "",
        }
    }

    /// The row's words, to change them. An unknown row has none.
    pub fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            ConvBody::User { text, .. }
            | ConvBody::Coordinator { text, .. }
            | ConvBody::System { text, .. }
            | ConvBody::ThreadCard { text, .. }
            | ConvBody::Suggestions(SuggestionCard { text, .. })
            | ConvBody::SafeguardsReceipt(SuggestionCard { text, .. })
            | ConvBody::CheckSuggestions(SuggestionCard { text, .. })
            | ConvBody::Proposal { text, .. }
            | ConvBody::RoutingProposal { text, .. }
            | ConvBody::RouteChoice { text, .. }
            | ConvBody::DecisionReceipt { text, .. }
            | ConvBody::Outcome(Outcome { text, .. })
            | ConvBody::RemoteOp { text, .. }
            | ConvBody::ProjectQuery { text, .. }
            | ConvBody::Local { text } => Some(text),
            ConvBody::Unknown(_) => None,
        }
    }

    /// The thread the row is about, for the kinds that name one.
    pub fn thread(&self) -> Option<&str> {
        match self {
            ConvBody::ThreadCard { thread, .. } | ConvBody::DecisionReceipt { thread, .. } | ConvBody::Outcome(Outcome { thread, .. }) => Some(thread),
            ConvBody::Suggestions(c) | ConvBody::SafeguardsReceipt(c) | ConvBody::CheckSuggestions(c) => c.thread.as_deref(),
            ConvBody::User { .. }
            | ConvBody::Coordinator { .. }
            | ConvBody::System { .. }
            | ConvBody::Proposal { .. }
            | ConvBody::RoutingProposal { .. }
            | ConvBody::RouteChoice { .. }
            | ConvBody::RemoteOp { .. }
            | ConvBody::ProjectQuery { .. }
            | ConvBody::Local { .. }
            | ConvBody::Unknown(_) => None,
        }
    }

    /// The status of a card with a lifecycle.
    pub fn card_status(&self) -> Option<CardStatus> {
        match self {
            ConvBody::Suggestions(SuggestionCard { status, .. })
            | ConvBody::SafeguardsReceipt(SuggestionCard { status, .. })
            | ConvBody::CheckSuggestions(SuggestionCard { status, .. })
            | ConvBody::Proposal { status, .. }
            | ConvBody::RoutingProposal { status, .. } => Some(*status),
            ConvBody::User { .. }
            | ConvBody::Coordinator { .. }
            | ConvBody::System { .. }
            | ConvBody::ThreadCard { .. }
            | ConvBody::RouteChoice { .. }
            | ConvBody::DecisionReceipt { .. }
            | ConvBody::Outcome(_)
            | ConvBody::RemoteOp { .. }
            | ConvBody::ProjectQuery { .. }
            | ConvBody::Local { .. }
            | ConvBody::Unknown(_) => None,
        }
    }

    /// A message the coordinator could not route: it waits on the user's choice.
    pub fn is_unrouted(&self) -> bool {
        matches!(self, ConvBody::RouteChoice { route: None, .. })
    }

    /// An optional card (suggestions, an instructions or routing proposal) nobody has answered.
    /// Nothing waits on it.
    pub fn is_open_card(&self) -> bool {
        matches!(self, ConvBody::Suggestions(SuggestionCard { status: CardStatus::Open, .. }) | ConvBody::Proposal { status: CardStatus::Open, .. } | ConvBody::RoutingProposal { status: CardStatus::Open, .. })
    }

    pub fn card_status_mut(&mut self) -> Option<&mut CardStatus> {
        match self {
            ConvBody::Suggestions(SuggestionCard { status, .. })
            | ConvBody::SafeguardsReceipt(SuggestionCard { status, .. })
            | ConvBody::CheckSuggestions(SuggestionCard { status, .. })
            | ConvBody::Proposal { status, .. }
            | ConvBody::RoutingProposal { status, .. } => Some(status),
            ConvBody::User { .. }
            | ConvBody::Coordinator { .. }
            | ConvBody::System { .. }
            | ConvBody::ThreadCard { .. }
            | ConvBody::RouteChoice { .. }
            | ConvBody::DecisionReceipt { .. }
            | ConvBody::Outcome(_)
            | ConvBody::RemoteOp { .. }
            | ConvBody::ProjectQuery { .. }
            | ConvBody::Local { .. }
            | ConvBody::Unknown(_) => None,
        }
    }
}

/// The entries of a project's conversation that its sidebar row reads (unrouted messages, open
/// optional cards), by entry number. The hub sends them with the project list, so a project the
/// user has not opened since launch still shows them: its conversation is not loaded in the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ConvFlags {
    pub unrouted: Vec<u64>,
    pub open_cards: Vec<u64>,
}

impl ConvFlags {
    pub fn of(conv: &[ConvEntry]) -> Self {
        let numbers = |keep: fn(&ConvBody) -> bool| conv.iter().filter(|e| keep(&e.body)).map(|e| e.n).collect();
        ConvFlags { unrouted: numbers(ConvBody::is_unrouted), open_cards: numbers(ConvBody::is_open_card) }
    }
}

impl ConvEntry {
    pub fn text(&self) -> &str {
        self.body.text()
    }
    pub fn thread(&self) -> Option<&str> {
        self.body.thread()
    }
}

/// Old shapes of conversation rows, read into today's: a system note that a quit cut off a
/// message was `status: "interrupted_user"` with the message in `asked`.
fn upgrade_conv(row: &mut serde_json::Map<String, serde_json::Value>) {
    if row.get("kind").and_then(|k| k.as_str()) == Some("system") && row.get("status").and_then(|s| s.as_str()) == Some("interrupted_user") {
        row.remove("status");
        if let Some(asked) = row.remove("asked") {
            row.insert("interrupted".into(), asked);
        }
    }
}

impl Serialize for ConvEntry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let ConvBody::Unknown(raw) = &self.body {
            raw.serialize(s)
        } else {
            Wire { n: self.n, ts: self.ts, body: &self.body }.serialize(s)
        }
    }
}

impl crate::store::Line for ConvEntry {
    fn parse(line: &str) -> Self {
        let (n, ts, body) = parse_row(line, upgrade_conv).unwrap_or_else(|(n, ts)| (n, ts, ConvBody::Unknown(Raw(line.to_owned()))));
        ConvEntry { n, ts, body }
    }
    fn line(&self) -> serde_json::Result<String> {
        if let ConvBody::Unknown(raw) = &self.body {
            Ok(raw.0.clone())
        } else {
            serde_json::to_string(self)
        }
    }
}

/// A JSONL row this build could not read, as its exact line.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw(pub String);

impl Serialize for Raw {
    /// As the JSON it holds, or as a string when it holds none (a torn line).
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match serde_json::from_str::<serde_json::Value>(&self.0) {
            Ok(v) => v.serialize(s),
            Err(_) => s.serialize_str(&self.0),
        }
    }
}

/// A row as written: `n` and `ts`, then the body's `kind` and fields.
#[derive(Serialize)]
struct Wire<'a, B> {
    n: u64,
    ts: i64,
    #[serde(flatten)]
    body: &'a B,
}

/// Read a JSONL row as `n`, `ts` and a typed body. `Err` (with the `n` and `ts` it found, else
/// 0) when the line is not JSON, its kind or a field is not known, or writing the typed row back
/// would drop a value it had: the caller keeps such a row as its raw line.
fn parse_row<B: Serialize + serde::de::DeserializeOwned>(line: &str, upgrade: fn(&mut serde_json::Map<String, serde_json::Value>)) -> Result<(u64, i64, B), (u64, i64)> {
    use serde_json::Value;
    let Ok(Value::Object(mut row)) = serde_json::from_str::<Value>(line) else { return Err((0, 0)) };
    let n = row.get("n").and_then(Value::as_u64);
    let ts = row.get("ts").and_then(Value::as_i64);
    let (Some(n), Some(ts)) = (n, ts) else { return Err((n.unwrap_or(0), ts.unwrap_or(0))) };
    upgrade(&mut row);
    let read = Value::Object(row);
    let body = B::deserialize(&read).map_err(|_| (n, ts))?;
    let wrote = serde_json::to_value(Wire { n, ts, body: &body }).map_err(|_| (n, ts))?;
    if covers(&wrote, &read) { Ok((n, ts, body)) } else { Err((n, ts)) }
}

/// Whether `wrote` keeps every value of `read`. An empty value (null, `""`, `[]`, `{}`,
/// `false`) may be left out.
fn covers(wrote: &serde_json::Value, read: &serde_json::Value) -> bool {
    use serde_json::Value;
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Number(_) => false,
    };
    match (wrote, read) {
        (Value::Object(w), Value::Object(r)) => r.iter().all(|(k, rv)| w.get(k).map_or_else(|| empty(rv), |wv| covers(wv, rv))),
        (Value::Array(w), Value::Array(r)) => w.len() == r.len() && w.iter().zip(r).all(|(w, r)| covers(w, r)),
        (w, r) => w == r || (empty(w) && empty(r)),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub title: String,
    pub prompt: String,
    pub repo: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// The branch to fork from (a thread's report may name one); `start_thread` checks it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The reasoning effort for the new thread, when the suggester named one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Completion criteria; added directly as safeguards when the thread starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "null_as_empty")]
    pub done_when: Vec<String>,
    /// Threads (ids or exact titles) the new thread lands after.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "null_as_empty")]
    pub after: Vec<String>,
    /// Set once started: the thread id it became.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
}

pub use crate::ideas::{
    IdeaLens, IdeaLineage, IdeaOutcomeEvent, IdeaOutcomeKind, ProactiveIdea, ProjectSignal, SignalKind, StarterSpark,
    SynthMode,
};

/// `null` reads as an empty list, so a model's `"done_when": null` keeps the rest of the item.
pub(crate) fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(d)?.unwrap_or_default())
}

/// One row of a thread's `transcript.jsonl`: the UI's source of truth for a thread view.
#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptItem {
    pub n: u64,
    pub ts: i64,
    pub body: Item,
}

/// What a transcript row is. On disk, `kind` names the variant.
/// As in [`ConvBody`], a text field older builds left out when empty reads as empty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    /// A message to the agent and how far its delivery got. `steer` is set when it was written
    /// into a running turn.
    User {
        text: String,
        status: Delivery,
        #[serde(default, rename = "detail", skip_serializing_if = "Option::is_none")]
        steer: Option<Steer>,
    },
    Assistant { text: String },
    /// A note from Loom. `mark` tells notes of the same words apart.
    System {
        text: String,
        #[serde(default, rename = "detail", skip_serializing_if = "Option::is_none")]
        mark: Option<SystemMark>,
    },
    Tool(ToolCall),
    Permission(PermissionAsk),
    Report(TurnReport),
    /// A provider handoff `from` one provider `to` another. `text` is the packet once written,
    /// `detail` what happened (or `new thread` while a continue-as-new is prepared).
    Handoff {
        #[serde(default)]
        text: String,
        #[serde(default, rename = "id")]
        from: String,
        #[serde(default, rename = "tool")]
        to: String,
        status: HandoffStatus,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    /// A message the app drew itself while the hub has not written it yet. Never on disk.
    #[serde(skip)]
    Local { text: String },
    /// A row this build cannot read, written back exactly as it was read. Shows nothing.
    #[serde(skip)]
    Unknown(Raw),
}

/// One tool call: `text` is its output, `detail` a compact rendering of its input (a command, a
/// path), `step` the task-list step running when it started (in its running words), which labels
/// the call's group on the activity rail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub id: String,
    pub status: ToolStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// A permission request (or an `AskUserQuestion` question, whose `detail` is the questions'
/// JSON). `text` is the user's deny note or answer. `scope` is where the call reaches (the static
/// scope guard); unset on records written before the guard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionAsk {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub id: String,
    pub status: ReqStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<crate::scope::ScopeReach>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::perm_review::PermReviewMeta>,
}

/// How follow-up threads attached to chosen decision options should be launched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionLaunchMode {
    #[default]
    AutoStart,
    StageInline,
}

/// A follow-up thread spawned for one chosen option index on a decision card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSpawn {
    pub option: usize,
    pub thread: String,
}

/// How an in-thread decision card was resolved (single/multi-choice pick with optional follow-up
/// launch state, or closed without follow-up via "None · Mark done").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionResolution {
    Chosen {
        picks: Vec<usize>,
        #[serde(default)]
        launch: DecisionLaunchMode,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        spawned: Vec<DecisionSpawn>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        dismissed: Vec<usize>,
    },
    ClosedNone,
}

/// A turn's report. A report that asks a choice has the `question` alone (the text also carries
/// it), its decision card's `options` (2 to 4), `multi_select`, the `recommended` one and, once
/// the user chose, `picked` (legacy single-choice) or `decision` (structured resolution).
/// `safeguards` are the safeguard changes the turn made. `detail` says when the report was
/// inferred from the reply. `ui` holds stored GenUI cards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnReport {
    pub text: String,
    pub status: crate::report::ReportStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<crate::report::Choice>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<DecisionResolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub safeguards: Vec<crate::checks::Receipt>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ui: Vec<serde_json::Value>,
}

impl TurnReport {
    /// True when at least one option carries a follow-up thread spec.
    pub fn has_follow_ups(&self) -> bool {
        self.options.iter().any(|o| o.follow_up.is_some())
    }
    /// True when resolving this decision card settles the thread (no extra LLM turn) rather than
    /// steering the user's pick back to the waiting worker. Only research reports with
    /// `ReportStatus::Done` or cards carrying `follow_up` thread specs resolve on decision;
    /// mid-task `NeedsInput`/`Blocked` clarifying questions always steer the answer back.
    pub fn resolves_on_decision(&self, kind: ThreadKind) -> bool {
        self.has_follow_ups() || (kind == ThreadKind::Research && self.status == crate::report::ReportStatus::Done)
    }
    /// True when this decision card uses the structured in-thread decision UX (explicit Confirm,
    /// radio/checkbox selection, and optional staging/escape hatch) instead of legacy one-click
    /// reply buttons.
    pub fn uses_decision_gate(&self, kind: ThreadKind) -> bool {
        self.resolves_on_decision(kind) || self.multi_select
    }
    /// True when the user has already picked or resolved this decision card.
    pub fn is_decided(&self) -> bool {
        self.picked.is_some() || self.decision.is_some()
    }
}

/// How far a user message got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Saved; waits for a free slot.
    Pending,
    /// Being written to the worker.
    Sending,
    /// Held by the user's queue until the turn ends.
    Queued,
    /// Taken back from the queue.
    Removed,
    /// Never sent (a handoff that did not finish, a worker that did not start).
    Failed,
    Sent,
    /// The write may or may not have reached the worker.
    Uncertain,
}

impl Delivery {
    /// The worker has (or may have) the message.
    pub fn spoken(self) -> bool {
        matches!(self, Delivery::Sent | Delivery::Uncertain)
    }
}

/// A message written into a running turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Steer {
    /// The agent reads it at its next step.
    Steering,
    /// The agent took it into the running turn.
    Steered,
}

/// Tells system notes of the same words apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemMark {
    RetryScheduled,
    Retry,
    SilencedTests,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Ok,
    Error,
    /// Loom quit while it ran.
    Interrupted,
}

/// Where a permission request or question stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReqStatus {
    Open,
    Allowed,
    /// Allowed for the rest of the thread.
    AllowedSession,
    /// Allowed by a project rule.
    AllowedProject,
    /// Allowed by the project's outside grants.
    AllowedOutside,
    /// Allowed by a Layer 1 deterministic policy rule or preset.
    AllowedRule,
    /// Allowed by the Layer 2 AI permission reviewer.
    AllowedAi,
    /// Blocked automatically by Layer 0 floor, Layer 1 rule, or Layer 2 reviewer.
    BlockedPolicy,
    Denied,
    Answered,
    Skipped,
    /// The worker that asked is gone.
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffStatus {
    Preparing,
    Done,
    Failed,
    Interrupted,
}

impl Item {
    /// The row's words. Every kind has them; an unknown row has none.
    pub fn text(&self) -> &str {
        match self {
            Item::User { text, .. } | Item::Assistant { text } | Item::System { text, .. } | Item::Tool(ToolCall { text, .. }) | Item::Permission(PermissionAsk { text, .. }) | Item::Report(TurnReport { text, .. }) | Item::Handoff { text, .. } | Item::Local { text } => text,
            Item::Unknown(_) => "",
        }
    }
    /// The row's words, to change them. An unknown row has none.
    pub fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            Item::User { text, .. } | Item::Assistant { text } | Item::System { text, .. } | Item::Tool(ToolCall { text, .. }) | Item::Permission(PermissionAsk { text, .. }) | Item::Report(TurnReport { text, .. }) | Item::Handoff { text, .. } | Item::Local { text } => Some(text),
            Item::Unknown(_) => None,
        }
    }
}

impl TranscriptItem {
    pub fn text(&self) -> &str {
        self.body.text()
    }
    /// The delivery of a user message.
    pub fn delivery(&self) -> Option<Delivery> {
        if let Item::User { status, .. } = self.body { Some(status) } else { None }
    }
    pub fn tool_call(&self) -> Option<&ToolCall> {
        if let Item::Tool(c) = &self.body { Some(c) } else { None }
    }
    pub fn permission(&self) -> Option<&PermissionAsk> {
        if let Item::Permission(p) = &self.body { Some(p) } else { None }
    }
    pub fn report(&self) -> Option<&TurnReport> {
        if let Item::Report(r) = &self.body { Some(r) } else { None }
    }
    /// A user message the worker has (or may have).
    pub fn is_spoken(&self) -> bool {
        self.delivery().is_some_and(Delivery::spoken)
    }
}

impl Serialize for TranscriptItem {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let Item::Unknown(raw) = &self.body {
            raw.serialize(s)
        } else {
            Wire { n: self.n, ts: self.ts, body: &self.body }.serialize(s)
        }
    }
}

impl crate::store::Line for TranscriptItem {
    fn parse(line: &str) -> Self {
        let (n, ts, body) = parse_row(line, |_| {}).unwrap_or_else(|(n, ts)| (n, ts, Item::Unknown(Raw(line.to_owned()))));
        TranscriptItem { n, ts, body }
    }
    fn line(&self) -> serde_json::Result<String> {
        if let Item::Unknown(raw) = &self.body {
            Ok(raw.0.clone())
        } else {
            serde_json::to_string(self)
        }
    }
}

/// One immutable turn-versioned snapshot of a thread-produced library artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibVersion {
    pub version: u32,
    pub turn: u32,
    /// Path relative to the project's `library/` folder (`artifacts/<tid>/versions/v<N>/<rel>`).
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub added: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibItem {
    pub id: String,
    /// Path relative to the project's `library/` folder.
    pub path: String,
    /// `user` or `thread`.
    pub origin: String,
    pub thread: Option<String>,
    pub size: u64,
    pub sha256: String,
    pub added: i64,
    /// Immutable per-turn snapshots, ordered oldest-first (`v1..vN`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<LibVersion>,
}

/// How a turn's model/effort was selected, recorded on [`UsageRow`] and [`ThreadMeta`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutedBy {
    /// Inherited project or Loom defaults with no explicit override.
    #[default]
    Default,
    /// Chosen by the Coordinator (or a suggestion carrying an explicit effort/model).
    Coordinator,
    /// Explicitly chosen or switched by the user.
    User,
    /// Automatically escalated (e.g. effort bump on retry or Auto-pilot escalation).
    Escalated,
}

impl RoutedBy {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Coordinator => "coordinator",
            Self::User => "user",
            Self::Escalated => "escalated",
        }
    }
}

/// Pipeline phase that produced a [`UsageRow`] or [`PipelineEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnPhase {
    /// Read-only pre-land Advisor review.
    Advisor,
    /// Auto-pilot worker turn addressing Advisor findings.
    AdvisorFix,
    /// Auto-pilot worker turn verifying open or stale safeguards.
    SafeguardVerify,
    /// Host-side clean rebase fast-path or worker conflict-resolution rebase turn.
    Rebase,
    /// Auto-pilot worker turn fixing failing verification checks.
    VerificationFix,
    /// Push branch / open or update PR.
    PrPush,
    /// Mechanical Safeguards / pre-Land gate check.
    Gate,
    /// Layer 2 tool-free AI permission reviewer one-shot.
    PermissionReview,
    /// Initial or manual worker turn (and generic/unknown thread turns).
    #[serde(other)]
    Worker,
}

impl TurnPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Advisor => "advisor",
            Self::AdvisorFix => "advisor_fix",
            Self::SafeguardVerify => "safeguard_verify",
            Self::Rebase => "rebase",
            Self::VerificationFix => "verification_fix",
            Self::PrPush => "pr_push",
            Self::Gate => "gate",
            Self::PermissionReview => "permission_review",
        }
    }
}

/// Loop outcome recorded on a [`PipelineEvent`] in `<project>/pipeline.jsonl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineOutcome {
    /// Step completed cleanly and advanced the thread (or reduced findings/failures).
    Resolved,
    /// Step failed, hit a textual conflict, repeated without reducing issues, or tripped circuit.
    Churn,
    /// Step was superseded by a newer rebase/commit/preemption before landing.
    Superseded,
    /// Step was intentionally deferred or carried forward cleanly with 0 LLM turns.
    Skipped,
}

/// Lightweight per-phase telemetry row appended to `<project>/pipeline.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineEvent {
    pub ts: i64,
    pub tid: String,
    pub phase: TurnPhase,
    pub trigger: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub outcome: PipelineOutcome,
    /// Optional `(before, after)` count of findings/failures/safeguards across this step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings_delta: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_tier: Option<String>,
}

impl PipelineEvent {
    pub fn new(tid: impl Into<String>, phase: TurnPhase, trigger: impl Into<String>, duration_ms: u64, outcome: PipelineOutcome) -> Self {
        Self {
            ts: 0,
            tid: tid.into(),
            phase,
            trigger: trigger.into(),
            duration_ms,
            cost_usd: None,
            outcome,
            findings_delta: None,
            preset: None,
            risk_tier: None,
        }
    }

    pub fn with_cost(mut self, cost_usd: Option<f64>) -> Self {
        self.cost_usd = cost_usd;
        self
    }

    pub fn with_findings_delta(mut self, findings_delta: Option<(u32, u32)>) -> Self {
        self.findings_delta = findings_delta;
        self
    }
}

/// Lightweight per-turn GenUI render-health row appended to `<project>/genui_health.jsonl`.
/// Records only structural counts and component family mix — never prompt or reply text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenUiEvent {
    pub ts: i64,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    pub turn: u64,
    pub visual_emitted: bool,
    pub prose_only: bool,
    pub openui_blocks: u32,
    pub openui_errors: u32,
    pub mermaid_blocks: u32,
    pub mermaid_errors: u32,
    pub fallback_count: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub markdown_tables: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub families: BTreeMap<String, u32>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

impl GenUiEvent {
    pub fn from_reply(ts: i64, source: &str, thread: Option<&str>, turn: u64, reply: &str) -> Self {
        let m = crate::openui::inspect_reply(reply);
        Self {
            ts,
            source: source.to_owned(),
            thread: thread.map(str::to_owned),
            turn,
            visual_emitted: m.visual_emitted,
            prose_only: m.prose_only,
            openui_blocks: m.openui_blocks,
            openui_errors: m.openui_errors,
            mermaid_blocks: m.mermaid_blocks,
            mermaid_errors: m.mermaid_errors,
            fallback_count: m.fallback_count,
            markdown_tables: m.markdown_tables,
            families: m.families.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    pub ts: i64,
    /// `coordinator`, `thread`, or `advisor`.
    pub scope: String,
    pub thread: Option<String>,
    pub provider: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// This turn's cost (a checkpoint delta, never a raw cumulative). `None` if unreported.
    pub cost_usd: Option<f64>,
    /// Reasoning effort active for this turn (e.g. `low`, `medium`, `high`). `None` on legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Wall-clock duration of this turn in milliseconds. `None` on legacy rows or when unmeasured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Provenance of the turn's model/effort selection. `None` on legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed_by: Option<RoutedBy>,
    /// Context tokens occupied at the end of this turn (`last_context_tokens`). `None` on legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Active model's context window size in tokens, when reported. `None` on legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Pipeline phase active for this turn (`worker`, `advisor`, `rebase`, etc.). `None` on legacy rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<TurnPhase>,
}

impl UsageRow {
    /// Attach per-turn routing/timing telemetry, normalizing blank effort strings to `None`.
    pub fn with_telemetry(mut self, effort: Option<&str>, duration_ms: Option<u64>, routed_by: Option<RoutedBy>) -> Self {
        self.effort = effort.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
        self.duration_ms = duration_ms;
        self.routed_by = routed_by;
        self
    }

    /// Attach the pipeline [`TurnPhase`] for this turn.
    pub fn with_phase(mut self, phase: Option<TurnPhase>) -> Self {
        self.phase = phase;
        self
    }
}

/// One worker-reported harness or tool friction entry persisted to `projects/<slug>/friction.jsonl`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrictionEntry {
    pub ts: i64,
    pub thread: String,
    pub turn: u32,
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
}

/// A message the user queued behind the coordinator's current turn (the composer's queue mode).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldMessage {
    pub id: u64,
    pub text: String,
    pub ts: i64,
    /// The files the text names, already copied into the project (see `ConvEntry::attachments`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

/// Which Option key(s) act as Meta (`ESC` prefix) inside the bottom terminal pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalOptionAsAlt {
    #[default]
    Both,
    Left,
    Off,
}

impl TerminalOptionAsAlt {
    pub fn next(self) -> Self {
        match self {
            TerminalOptionAsAlt::Both => TerminalOptionAsAlt::Left,
            TerminalOptionAsAlt::Left => TerminalOptionAsAlt::Off,
            TerminalOptionAsAlt::Off => TerminalOptionAsAlt::Both,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TerminalOptionAsAlt::Both => "Both",
            TerminalOptionAsAlt::Left => "Left only",
            TerminalOptionAsAlt::Off => "Off",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == TerminalOptionAsAlt::Both
    }
}

/// What the window remembers between launches (`state.json`). Written by the hub, never by the UI thread.
/// How the left project sidebar is displayed: full expanded width (resizable 180–420 pt),
/// 56 pt icon-only rail, or completely hidden (0 pt, via View > Hide Sidebar Completely).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarMode {
    #[default]
    Expanded,
    Collapsed,
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct UiPrefs {
    pub last_project: Option<String>,
    pub sidebar_width: f32,
    pub sidebar_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_mode: Option<SidebarMode>,
    pub inspector_width: f32,
    pub inspector_open: bool,
    /// The first-project moment (the name materialising in dither) has played. It plays once.
    pub welcomed: bool,
    /// Per project, the plan steps the user last saw (`plan::Step::seen_key`), for "since you
    /// looked". A project missing here was never looked at.
    pub plan_seen: std::collections::BTreeMap<String, Vec<String>>,
    /// Per project, the newest conversation entry (`ConvEntry.n`) the user has had on screen.
    /// Open suggestion cards at or below it no longer count on the project row.
    pub cards_seen: std::collections::BTreeMap<String, u64>,
    /// Projects pinned to the top of the sidebar, by slug, in the order they were pinned.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
    /// How the sidebar orders its projects (pinned ones stay on top, in the same order).
    pub project_sort: ProjectSort,
    /// The bottom terminal pane's height in points (0 = the default), and whether it is open.
    #[serde(skip_serializing_if = "is_zero")]
    pub terminal_height: f32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub terminal_open: bool,
    #[serde(default, skip_serializing_if = "TerminalOptionAsAlt::is_default")]
    pub terminal_option_as_alt: TerminalOptionAsAlt,
    /// Typing not yet sent, so a quit or a crash loses none of it: the coordinator composer's
    /// text and each thread composer's, by project slug then thread id. Text only (as sent, with
    /// `@t-0025` mentions); images and paste chips are not kept.
    #[serde(skip_serializing_if = "Drafts::is_empty")]
    pub drafts: Drafts,
    /// Local count of UI surface opens (Settings tabs, Overview tabs, Review, Terminal),
    /// persisted in `state.json` for lightweight usage audits.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub surface_opens: std::collections::BTreeMap<String, u64>,
    /// Per project, conversation entry numbers (`ConvEntry.n`) of `catch_up` Away Summary cards
    /// that the user folded with "Got it".
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub away_folded: std::collections::BTreeMap<String, Vec<u64>>,
    /// The latest curated What's New release key the user has seen or dismissed (e.g. `"0.9"`),
    /// so post-update highlights show once per curated minor/major release and stay silent on
    /// patch bumps and fresh installs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_whats_new: Option<String>,
    /// Whether the user dismissed the Phase 2 interactive feature-discovery guide strip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub onboarding_phase2_dismissed: bool,
    /// Completed Phase 2 feature-discovery step indices (0..8).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub onboarding_phase2_completed: BTreeSet<u8>,
    /// 14-day half-life frecency table for ⌘K command palette tiebreaks (`"cmd:..."`, `"project:..."`,
    /// `"thread:..."`). Pruned below 0.05 and capped at 500 entries.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub palette_frecency: BTreeMap<String, crate::search::FrecencyEntry>,
    /// Opt-in preference (off by default): tint only the active 22 pt composer Working/Thinking
    /// Strand dot bed in calibrated editorial Veridian while keeping all chrome in Loom Indigo.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub veridian_strand: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            last_project: None,
            sidebar_width: 0.0,
            sidebar_open: true,
            sidebar_mode: None,
            inspector_width: 0.0,
            inspector_open: true,
            welcomed: false,
            plan_seen: BTreeMap::new(),
            cards_seen: BTreeMap::new(),
            pinned: Vec::new(),
            project_sort: ProjectSort::default(),
            terminal_height: 0.0,
            terminal_open: false,
            terminal_option_as_alt: TerminalOptionAsAlt::default(),
            drafts: Drafts::default(),
            surface_opens: BTreeMap::new(),
            away_folded: BTreeMap::new(),
            last_seen_whats_new: None,
            onboarding_phase2_dismissed: false,
            onboarding_phase2_completed: BTreeSet::new(),
            palette_frecency: BTreeMap::new(),
            veridian_strand: false,
        }
    }
}

/// Unsent composer text kept in `state.json` ([`UiPrefs::drafts`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drafts {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub coordinator: String,
    /// Project slug, then thread id, then the draft. Empty drafts are never stored.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub threads: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

impl Drafts {
    pub fn is_empty(&self) -> bool {
        self.coordinator.is_empty() && self.threads.is_empty()
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// How the sidebar orders its projects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectSort {
    /// By name, A to Z.
    #[default]
    Name,
    /// The newest coordinator or thread activity first.
    Recent,
    /// Waiting on you, Failed and No progress first, then Ready for review, then the rest.
    NeedsYou,
    /// The newest project first (the order before sorting existed).
    Created,
}

impl ProjectSort {
    pub const ALL: [ProjectSort; 4] = [ProjectSort::Name, ProjectSort::Recent, ProjectSort::NeedsYou, ProjectSort::Created];

    /// The words in the Sort menu.
    pub fn label(self) -> &'static str {
        match self {
            ProjectSort::Name => "Name",
            ProjectSort::Recent => "Recent activity",
            ProjectSort::NeedsYou => "Needs you first",
            ProjectSort::Created => "Date created",
        }
    }

    /// The stable id stored in `state.json` and used in element keys.
    pub fn id(self) -> &'static str {
        match self {
            ProjectSort::Name => "name",
            ProjectSort::Recent => "recent",
            ProjectSort::NeedsYou => "needs_you",
            ProjectSort::Created => "created",
        }
    }

    /// Whether the order follows live state, so rows can move while nobody touches them.
    pub fn is_live(self) -> bool {
        matches!(self, ProjectSort::Recent | ProjectSort::NeedsYou)
    }
}

/// Lenient: a value this build does not know (written by a newer Loom) reads as the default,
/// so it never costs the rest of `state.json`.
impl<'de> Deserialize<'de> for ProjectSort {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let id = String::deserialize(d)?;
        Ok(ProjectSort::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default())
    }
}

/// App-level configuration (`config.json` in `LOOM_HOME`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
pub struct Config {
    pub pi_bin: Option<String>,
    pub worktree_root: Option<String>,
    /// Local Loom git checkout used by Settings > Advanced > Developer to build & swap ToT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tot_repo_path: Option<String>,
    pub keep_awake: bool,
    pub default_coordinator: AgentChoice,
    pub default_threads: AgentChoice,
    #[serde(default = "default_advisor")]
    pub default_advisor: AgentChoice,
    #[serde(default)]
    pub default_advisor_review: AdvisorReview,
    /// Seconds a thread's process may sit idle before its stdin is closed.
    pub idle_grace_secs: u64,
    /// Coordinator turn timeout.
    pub coordinator_timeout_secs: u64,
    /// Optional per-call budget passed to the CLI (`--max-budget-usd`); used by smoke tests.
    pub max_budget_usd: Option<f64>,
    /// How long after a usage limit's reported reset a parked thread is resumed.
    pub limit_grace_secs: i64,
    /// After this many seconds with no keyboard or mouse input, thread results are held and
    /// arrive as one catch-up message when the person is back. 0 turns holding off.
    pub away_after_secs: u64,
    /// While other threads are still working, a finished thread's report waits up to this long
    /// to share one coordinator turn with theirs. A thread that needs the person never waits.
    pub report_batch_secs: u64,
    /// Seconds of no forward progress before a working thread is marked stalled (default 20 min).
    pub stall_after_secs: u64,
    // Loom defaults for the project settings a project can override (`default_coordinator` and
    // `default_threads` above are two more). A project without an override uses these live.
    pub default_permission_mode: PermissionMode,
    pub default_max_parallel: usize,
    pub default_require_go_ahead: bool,
    pub default_auto_continue_on_limit: bool,
    pub default_pull_requests: bool,
    #[serde(default)]
    pub default_pr_landing_mode: PrLandingMode,
    pub default_safeguard_nudge: bool,
    pub default_autopilot: bool,
    pub default_autopilot_advisor_threshold: crate::autopilot::AutopilotAdvisorThreshold,
    pub default_autopilot_max_loops: u8,
    #[serde(default)]
    pub default_autopilot_fix_verification: bool,
    #[serde(default)]
    pub default_autopilot_rebase_policy: crate::autopilot::RebasePolicy,
    pub default_notifications: NotifyMode,
    pub default_memory_enabled: bool,
    /// Standing instructions for every project, read before each project's own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    /// Environment variables for every project's processes; a project's own key wins.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    pub appearance: Appearance,
    pub density: Density,
    /// When the hourly sweep removes build output (`target`, `node_modules`, ...) from the
    /// worktree of a thread that is merged or marked done (`crate::builds`).
    pub build_cleanup: BuildCleanup,
    /// A new worktree of a Rust repository starts its `target` as an APFS clone of a recent done
    /// build made by the same `rustc` (`crate::builds`).
    pub reuse_builds: bool,
    /// Models (`provider/id`, as pi lists them) the person hid from the model pickers. A deny
    /// list, so a model pi adds later shows until it is hidden, and an unset list shows every
    /// model. A hidden model that a thread or setting uses still shows there.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_models: BTreeSet<String>,
}

/// When build output leaves the worktree of a thread that is merged or marked done. The worktree,
/// its branch and every tracked file stay; building again makes the folder again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildCleanup {
    #[default]
    AfterDay,
    AfterWeek,
    Never,
}

impl BuildCleanup {
    pub const ALL: [BuildCleanup; 3] = [BuildCleanup::AfterDay, BuildCleanup::AfterWeek, BuildCleanup::Never];

    /// Seconds after the thread is done; `None`: never.
    pub fn delay_secs(self) -> Option<i64> {
        match self {
            BuildCleanup::AfterDay => Some(86_400),
            BuildCleanup::AfterWeek => Some(7 * 86_400),
            BuildCleanup::Never => None,
        }
    }

    /// The words Loom Settings shows for it.
    pub fn label(self) -> &'static str {
        match self {
            BuildCleanup::AfterDay => "After 1 day",
            BuildCleanup::AfterWeek => "After 7 days",
            BuildCleanup::Never => "Never",
        }
    }
}

impl Config {
    /// The models a model picker offers, in pi's order: each model in `all` (pi's probe) that is
    /// not hidden, and each one in `keep` (a selection in use) even when hidden. When the hidden
    /// list covers every model, all of them show, so a picker is never empty. A `keep` model pi
    /// does not list is not added: the picker shows it as the current choice by itself.
    pub fn visible_models(&self, all: &[String], keep: &[&str]) -> Vec<String> {
        if all.iter().all(|m| self.hidden_models.contains(m)) {
            return all.to_vec();
        }
        all.iter().filter(|m| !self.hidden_models.contains(*m) || keep.contains(&m.as_str())).cloned().collect()
    }

    /// What a project without overrides uses.
    pub fn project_defaults(&self) -> Settings {
        Settings {
            coordinator: self.default_coordinator.clone(),
            threads: self.default_threads.clone(),
            advisor: self.default_advisor.clone(),
            advisor_review: self.default_advisor_review,
            permission_mode: self.default_permission_mode,
            max_parallel_threads: self.default_max_parallel.clamp(1, HARD_MAX_PARALLEL),
            require_go_ahead: self.default_require_go_ahead,
            auto_continue_on_limit: self.default_auto_continue_on_limit,
            pull_requests: self.default_pull_requests,
            pr_landing_mode: self.default_pr_landing_mode,
            safeguard_nudge: self.default_safeguard_nudge,
            autopilot: self.default_autopilot,
            autopilot_advisor_threshold: self.default_autopilot_advisor_threshold,
            autopilot_max_loops: crate::autopilot::clamp_max_loops(self.default_autopilot_max_loops),
            autopilot_fix_verification: self.default_autopilot_fix_verification,
            autopilot_rebase_policy: self.default_autopilot_rebase_policy,
            notifications: self.default_notifications,
            memory_enabled: self.default_memory_enabled,
        }
    }
}

/// The coordinator a new project starts with (D2).
pub fn default_coordinator() -> AgentChoice {
    AgentChoice { provider: "pi".into(), model: "google/gemini-4-argon".into(), effort: "low".into() }
}
/// The threads a new project starts with (D2).
pub fn default_threads() -> AgentChoice {
    AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() }
}
/// The pre-land Advisor a new project starts with (Option 2+: high-effort read-only reviewer).
pub fn default_advisor() -> AgentChoice {
    AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pi_bin: None,
            worktree_root: None,
            tot_repo_path: None,
            keep_awake: true,
            default_coordinator: default_coordinator(),
            default_threads: default_threads(),
            default_advisor: default_advisor(),
            default_advisor_review: AdvisorReview::CrossModel,
            idle_grace_secs: 120,
            coordinator_timeout_secs: 120,
            max_budget_usd: None,
            limit_grace_secs: 30,
            away_after_secs: 30 * 60,
            report_batch_secs: 90,
            stall_after_secs: crate::stall::DEFAULT_STALL_AFTER_SECS as u64,
            default_permission_mode: PermissionMode::default(),
            default_max_parallel: DEFAULT_MAX_PARALLEL,
            default_require_go_ahead: false,
            default_auto_continue_on_limit: true,
            default_pull_requests: false,
            default_pr_landing_mode: PrLandingMode::default(),
            default_safeguard_nudge: true,
            default_autopilot: false,
            default_autopilot_advisor_threshold: crate::autopilot::AutopilotAdvisorThreshold::default(),
            default_autopilot_max_loops: crate::autopilot::DEFAULT_MAX_LOOPS,
            default_autopilot_fix_verification: false,
            default_autopilot_rebase_policy: crate::autopilot::RebasePolicy::default(),
            default_notifications: NotifyMode::Default,
            default_memory_enabled: true,
            instructions: String::new(),
            env: BTreeMap::new(),
            appearance: Appearance::System,
            density: Density::Comfortable,
            build_cleanup: BuildCleanup::default(),
            reuse_builds: true,
            hidden_models: BTreeSet::new(),
        }
    }
}

// ---- phase 3 lane A (Q1 handoff, Q3 import): add above this line ----
// ----
// ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
/// Short, filesystem-safe slug.
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "untitled".into() } else { out }
}

/// [`slugify`] for a name a person reads whole, such as a thread's branch and worktree folder:
/// at most `max` bytes, ending on a whole word ("fix-the" from "Fix the cartridge reader" at
/// 14, not "fix-the-cartri"). A first word longer than `max` is cut, as `slugify` cuts it.
pub fn slugify_words(s: &str, max: usize) -> String {
    let full = slugify(s, usize::MAX);
    if full.len() <= max {
        return full;
    }
    // The slug is ASCII, so every byte index is a char boundary. A dash at `max` itself means
    // the word before it ends exactly at the limit.
    match full[..=max].rfind('-') {
        Some(i) if i > 0 => full[..i].to_owned(),
        _ => slugify(s, max),
    }
}

/// A thread's open decision card: its newest item is a `report` with options and no pick or
/// resolution, with nothing the user sent after it. Whether the thread still waits is the caller's check.
pub fn open_decision(items: &[TranscriptItem]) -> Option<OpenDecision<'_>> {
    let i = items.iter().rposition(|i| i.report().is_some())?;
    let Item::Report(TurnReport { text, status, question, options, multi_select, recommended, picked: None, decision: None, .. }) = &items[i].body else { return None };
    let answered = items[i + 1..].iter().any(|i| matches!(i.body, Item::User { .. }));
    let has_follow_ups = options.iter().any(|o| o.follow_up.is_some());
    (!options.is_empty() && !answered).then_some(OpenDecision { n: items[i].n, status: *status, text, question, options, multi_select: *multi_select, has_follow_ups, recommended: *recommended })
}

/// The parts of an open decision card (see [`open_decision`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenDecision<'a> {
    pub n: u64,
    pub status: crate::report::ReportStatus,
    pub text: &'a str,
    pub question: &'a str,
    pub options: &'a [crate::report::Choice],
    pub multi_select: bool,
    pub has_follow_ups: bool,
    pub recommended: Option<usize>,
}

impl OpenDecision<'_> {
    /// True when the queue card should route the user into the thread ("Review options") instead
    /// of offering blind one-click answer buttons in the narrow rail.
    pub fn requires_in_thread_review(&self, kind: ThreadKind) -> bool {
        self.has_follow_ups || self.multi_select || (kind == ThreadKind::Research && self.status == crate::report::ReportStatus::Done)
    }
}

/// Truncate on a char boundary, appending an ellipsis when cut.
pub fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_prefs_from_before_drafts_load_and_drafts_round_trip() {
        // A state.json written before drafts were kept still loads, with no drafts.
        let old: UiPrefs = serde_json::from_str(r#"{"last_project":"demo","sidebar_width":300.0,"sidebar_open":true}"#).unwrap();
        assert_eq!(old.last_project.as_deref(), Some("demo"));
        assert!(old.drafts.is_empty());
        // No drafts: nothing is written for them.
        assert!(!serde_json::to_string(&old).unwrap().contains("drafts"));
        let mut p = old;
        p.drafts.coordinator = "half a thought".into();
        p.drafts.threads.entry("demo".into()).or_default().insert("t-0002".into(), "also check @t-0001".into());
        let back: UiPrefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    fn project(repos: &[(&str, &str)]) -> Project {
        let repos: Vec<serde_json::Value> = repos.iter().map(|(n, p)| serde_json::json!({"name": n, "path": p})).collect();
        serde_json::from_value(serde_json::json!({"id": "p", "slug": "p", "name": "P", "created": 0, "repos": repos})).unwrap()
    }

    fn sug(repo: Option<&str>, kind: Option<&str>) -> Suggestion {
        Suggestion { title: "T".into(), prompt: "P".into(), repo: repo.map(str::to_owned), kind: kind.map(str::to_owned), ..Suggestion::default() }
    }

    fn placed(p: &Project, repo: Option<&str>, kind: Option<&str>, from_thread: bool) -> (Option<String>, Option<String>) {
        let s = p.place_suggestion(&sug(repo, kind), from_thread);
        // Idempotent: placing a placed suggestion again changes nothing.
        assert_eq!(p.place_suggestion(&s, from_thread), s);
        (s.repo, s.kind)
    }

    fn code(name: &str) -> (Option<String>, Option<String>) {
        (Some(name.into()), Some("code".into()))
    }

    fn research() -> (Option<String>, Option<String>) {
        (None, Some("research".into()))
    }

    #[test]
    fn find_repo_matches_a_name_or_a_path() {
        let p = project(&[("loom", "/Users/me/Developer/loom"), ("rune", "/Users/me/Developer/rune/")]);
        let name = |s: &str| p.find_repo(s).map(|r| r.name.clone());
        assert_eq!(name("loom").as_deref(), Some("loom"));
        assert_eq!(name(" Loom ").as_deref(), Some("loom"));
        assert_eq!(name("/Users/me/Developer/rune").as_deref(), Some("rune"));
        assert_eq!(name("/Users/me/Developer/loom/crates/loom-core/").as_deref(), Some("loom"));
        assert_eq!(name("~/Developer/loom").as_deref(), Some("loom"), "a path ending in the name");
        assert_eq!(name("/Users/me/Developer/loomish"), None, "a path prefix is not a folder prefix");
        assert_eq!(name("nope"), None);
        assert_eq!(name(""), None);
    }

    #[test]
    fn a_suggestion_runs_on_the_repo_it_names() {
        let p = project(&[("loom", "/r/loom")]);
        assert_eq!(placed(&p, Some("loom"), None, false), code("loom"));
        assert_eq!(placed(&p, Some("LOOM"), Some("code"), true), code("loom"));
        assert_eq!(placed(&p, Some("/r/loom"), None, false), code("loom"), "a path instead of a name");
    }

    #[test]
    fn a_code_suggestion_without_a_repo_uses_a_single_repo_project_repo() {
        let one = project(&[("loom", "/r/loom")]);
        assert_eq!(placed(&one, None, Some("code"), true), code("loom"));
        assert_eq!(placed(&one, None, Some(" Code "), false), code("loom"), "the coordinator's code suggestions too");
        assert_eq!(placed(&one, Some("nope"), Some("code"), false), code("loom"));
        // A thread's report that leaves the kind out suggests code work.
        assert_eq!(placed(&one, None, None, true), code("loom"));
        // The coordinator's `repo: null` stays research, as its prompt says.
        assert_eq!(placed(&one, None, None, false), research());
        assert_eq!(placed(&one, Some("nope"), None, false), research());
        // With several repositories Loom never guesses which one.
        let two = project(&[("loom", "/r/loom"), ("rune", "/r/rune")]);
        assert_eq!(placed(&two, None, Some("code"), true), research());
        assert_eq!(placed(&two, Some("rune"), Some("code"), true), code("rune"));
        // No repositories: everything is research.
        assert_eq!(placed(&project(&[]), Some("loom"), Some("code"), true), research());
    }

    #[test]
    fn an_explicit_research_suggestion_stays_research() {
        let p = project(&[("loom", "/r/loom")]);
        assert_eq!(placed(&p, None, Some("research"), true), research());
        assert_eq!(placed(&p, Some("loom"), Some("Research"), false), research(), "research drops a named repo");
    }

    #[test]
    fn a_pre_tool_script_must_be_an_absolute_executable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("loom-pre-tool-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("ok.sh");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plain = dir.join("plain.sh");
        std::fs::write(&plain, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check_pre_tool(&exe.to_string_lossy()), Ok(()));
        assert!(check_pre_tool("ok.sh").unwrap_err().contains("absolute"));
        assert!(check_pre_tool(&dir.join("gone.sh").to_string_lossy()).unwrap_err().contains("does not exist"));
        assert!(check_pre_tool(&dir.to_string_lossy()).unwrap_err().contains("not a file"));
        assert!(check_pre_tool(&plain.to_string_lossy()).unwrap_err().contains("not executable"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_saves_its_pre_tool_script_only_when_one_is_set() {
        let raw = r#"{"id":"p","slug":"p","name":"P","created":0}"#;
        let mut p: Project = serde_json::from_str(raw).unwrap();
        assert_eq!(p.pre_tool, None);
        assert!(serde_json::to_value(&p).unwrap().get("pre_tool").is_none(), "absent when off");
        p.pre_tool = Some("/usr/local/bin/policy".into());
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["pre_tool"], "/usr/local/bin/policy");
        assert_eq!(serde_json::from_value::<Project>(v).unwrap().pre_tool.as_deref(), Some("/usr/local/bin/policy"));
    }

    #[test]
    fn slugs_are_safe_and_bounded() {
        assert_eq!(slugify("Fix flaky login test!", 40), "fix-flaky-login-test");
        assert_eq!(slugify("  ../../etc/passwd ", 40), "etc-passwd");
        assert_eq!(slugify("日本語", 40), "untitled");
        assert!(slugify(&"a b ".repeat(50), 12).len() <= 12);
    }

    #[test]
    fn a_branch_slug_ends_on_a_whole_word() {
        assert_eq!(slugify_words("Implement unified Coordinator and Thread layout", 28), "implement-unified");
        assert_eq!(slugify("Implement unified Coordinator and Thread layout", 28), "implement-unified-coordinato", "slugify itself still cuts at the byte");
        assert_eq!(slugify_words("Fix the cartridge reader", 14), "fix-the", "a word cut short is dropped");
        assert_eq!(slugify_words("Fix flaky login test!", 28), "fix-flaky-login-test", "a short title is whole");
        assert_eq!(slugify_words("Fix flaky login test", 15), "fix-flaky-login", "a word ending at the limit stays");
        assert_eq!(slugify_words("Supercalifragilisticexpialidocious words", 10), "supercalif", "one long first word is cut");
        assert_eq!(slugify_words("日本語", 28), "untitled");
        for (title, max) in [("a b c d e f g h", 4), ("Refactor the hub's worker slot accounting for parked threads", 28)] {
            let s = slugify_words(title, max);
            assert!(s.len() <= max && !s.ends_with('-') && !s.is_empty(), "{title:?} at {max}: {s:?}");
        }
    }

    #[test]
    fn clip_respects_char_boundaries() {
        assert_eq!(clip("héllo wörld", 6), "héllo…");
        assert_eq!(clip("short", 10), "short");
    }

    #[test]
    fn a_project_saved_without_a_permission_mode_loads_as_accept_edits() {
        let p: Project = serde_json::from_value(serde_json::json!({
            "id":"x","slug":"x","name":"x","created":0,
            "coordinator":{"provider":"claude","model":"opus","effort":"low"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"}
        }))
        .unwrap();
        assert_eq!(p.effective(&Settings::default()).permission_mode, PermissionMode::AcceptEdits);
        assert!(p.always_allow_tools.is_empty() && p.outside_grants.is_empty(), "a project saved before grants loads with none");
    }

    #[test]
    fn parallel_cap_never_exceeds_the_hard_ceiling() {
        let mut p: Project = serde_json::from_value(serde_json::json!({
            "id":"x","slug":"x","name":"x","created":0,
            "coordinator":{"provider":"claude","model":"opus","effort":"low"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"}
        }))
        .unwrap();
        let d = Settings::default();
        assert_eq!(p.effective(&d).parallel_cap(), DEFAULT_MAX_PARALLEL, "a project file without the field gets the default");
        for n in 1..=HARD_MAX_PARALLEL {
            p.max_parallel_threads = Some(n);
            assert_eq!(p.effective(&d).parallel_cap(), n, "{n} is allowed as is");
        }
        p.max_parallel_threads = Some(HARD_MAX_PARALLEL + 1);
        assert_eq!(p.effective(&d).parallel_cap(), HARD_MAX_PARALLEL);
        p.max_parallel_threads = Some(50);
        assert_eq!(p.effective(&d).parallel_cap(), HARD_MAX_PARALLEL);
        p.max_parallel_threads = Some(0);
        assert_eq!(p.effective(&d).parallel_cap(), 1);
        let cfg = Config { default_max_parallel: 40, ..Config::default() };
        p.max_parallel_threads = None;
        assert_eq!(p.effective(&cfg.project_defaults()).parallel_cap(), HARD_MAX_PARALLEL, "the app default is clamped too");
    }

    /// A `project.json` written before overrides existed: every setting is a concrete value.
    fn legacy_project() -> serde_json::Value {
        serde_json::json!({
            "id":"x","slug":"x","name":"x","created":0,
            "coordinator":{"provider":"pi","model":"sonnet","effort":"high"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"},
            "advisor":{"provider":"pi","model":"anthropic/claude-opus-5-5","effort":"high"},
            "advisor_review":"always",
            "permission_mode":"auto","max_parallel_threads":5,"require_go_ahead":true,
            "auto_continue_on_limit":false,"memory_enabled":true,"notifications":"off",
            "pull_requests":false,"pr_landing_mode":"sign_and_push_pr","safeguard_nudge":false,"autopilot":true,"autopilot_advisor_threshold":"blockers_only","autopilot_max_loops":4,"autopilot_fix_verification":true,"autopilot_rebase_policy":"on_conflict","budget":"personal","repos":[],"env":{},"next_thread":3
        })
    }

    #[test]
    fn a_legacy_project_file_loads_every_value_as_an_override() {
        let p: Project = serde_json::from_value(legacy_project()).unwrap();
        for f in Overridable::ALL {
            assert!(p.overrides(f), "{f:?} keeps its stored value as an override");
        }
        // Loom defaults that differ from every stored value change nothing.
        let cfg = Config {
            default_permission_mode: PermissionMode::Plan,
            default_max_parallel: 1,
            default_auto_continue_on_limit: true,
            default_memory_enabled: false,
            default_pull_requests: true,
            default_pr_landing_mode: PrLandingMode::SignAndMerge,
            default_safeguard_nudge: true,
            default_autopilot: false,
            default_autopilot_advisor_threshold: crate::autopilot::AutopilotAdvisorThreshold::AllNotes,
            default_autopilot_max_loops: 2,
            default_autopilot_fix_verification: false,
            default_autopilot_rebase_policy: crate::autopilot::RebasePolicy::AtLand,
            default_notifications: NotifyMode::EveryTurn,
            ..Config::default()
        };
        let e = p.effective(&cfg.project_defaults());
        assert_eq!(e.coordinator, AgentChoice { provider: "pi".into(), model: "sonnet".into(), effort: "high".into() });
        assert_eq!((e.permission_mode, e.max_parallel_threads, e.require_go_ahead), (PermissionMode::Auto, 5, true));
        assert_eq!((e.auto_continue_on_limit, e.memory_enabled, e.pull_requests, e.pr_landing_mode, e.safeguard_nudge, e.notifications), (false, true, false, PrLandingMode::SignAndPushPr, false, NotifyMode::Off));
        assert_eq!((e.autopilot, e.autopilot_advisor_threshold, e.autopilot_max_loops, e.autopilot_fix_verification, e.autopilot_rebase_policy), (true, crate::autopilot::AutopilotAdvisorThreshold::BlockersOnly, 4, true, crate::autopilot::RebasePolicy::OnConflict));
        // Saving it again keeps every value.
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["permission_mode"], "auto");
        assert_eq!(v["pull_requests"], false);
        assert_eq!(v["pr_landing_mode"], "sign_and_push_pr");
        assert_eq!(v["safeguard_nudge"], false);
        assert_eq!(v["autopilot"], true);
        assert_eq!(v["autopilot_advisor_threshold"], "blockers_only");
        assert_eq!(v["autopilot_max_loops"], 4);
        assert_eq!(v["autopilot_fix_verification"], true);
        assert_eq!(v["autopilot_rebase_policy"], "on_conflict");
        assert_eq!(serde_json::from_value::<Project>(v).unwrap(), p);
    }

    #[test]
    fn an_inheriting_project_follows_the_loom_defaults_and_reset_returns_to_them() {
        let mut p: Project = serde_json::from_value(legacy_project()).unwrap();
        for f in Overridable::ALL {
            p.clear_override(f);
        }
        assert!(!p.has_overrides());
        let v = serde_json::to_value(&p).unwrap();
        for k in ["coordinator", "threads", "advisor", "advisor_review", "permission_mode", "max_parallel_threads", "require_go_ahead", "auto_continue_on_limit", "memory_enabled", "notifications", "pull_requests", "pr_landing_mode", "safeguard_nudge", "autopilot", "autopilot_advisor_threshold", "autopilot_max_loops", "autopilot_fix_verification", "autopilot_rebase_policy"] {
            assert!(v.get(k).is_none(), "{k} is left out so it inherits");
        }
        let mut cfg = Config::default();
        assert_eq!(p.effective(&cfg.project_defaults()).permission_mode, PermissionMode::AcceptEdits);
        cfg.default_permission_mode = PermissionMode::Plan;
        cfg.default_require_go_ahead = true;
        cfg.default_threads.model = "sonnet".into();
        let e = p.effective(&cfg.project_defaults());
        assert_eq!((e.permission_mode, e.require_go_ahead, e.threads.model.as_str()), (PermissionMode::Plan, true, "sonnet"));
        // One override, the rest still inherit.
        p.require_go_ahead = Some(false);
        let e = p.effective(&cfg.project_defaults());
        assert_eq!((e.permission_mode, e.require_go_ahead), (PermissionMode::Plan, false));
        assert!(p.has_overrides());
    }

    #[test]
    fn an_old_config_file_gets_the_new_defaults() {
        let cfg: Config = serde_json::from_value(serde_json::json!({"keep_awake": false})).unwrap();
        assert!(!cfg.keep_awake);
        assert_eq!(cfg.project_defaults(), Config::default().project_defaults());
        assert_eq!(cfg.default_permission_mode, PermissionMode::AcceptEdits);
        assert_eq!((cfg.default_max_parallel, cfg.default_auto_continue_on_limit, cfg.default_memory_enabled), (2, true, true));
        assert!(!cfg.default_autopilot, "Auto-pilot is strictly opt-in by default");
        assert!(!cfg.default_autopilot_fix_verification, "Auto-pilot verification remediation is strictly opt-in by default");
        assert_eq!(cfg.default_autopilot_rebase_policy, crate::autopilot::RebasePolicy::AtLand);
        assert_eq!(cfg.default_autopilot_advisor_threshold, crate::autopilot::AutopilotAdvisorThreshold::MajorAndAbove);
        assert_eq!(cfg.default_autopilot_max_loops, crate::autopilot::DEFAULT_MAX_LOOPS);

        // Older project.json and thread.json without autopilot fields deserialize cleanly.
        let old_proj: Project = serde_json::from_value(serde_json::json!({"id":"p1","slug":"p1","name":"P1"})).unwrap();
        assert_eq!((old_proj.autopilot, old_proj.autopilot_advisor_threshold, old_proj.autopilot_max_loops, old_proj.autopilot_fix_verification, old_proj.autopilot_rebase_policy), (None, None, None, None, None));
        let old_thread: ThreadMeta = serde_json::from_value(serde_json::json!({"id":"t-0001","title":"Old","state":"idle"})).unwrap();
        assert_eq!(old_thread.autopilot, None);
        assert!(old_thread.autopilot_state.is_default());
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|m| (*m).to_owned()).collect()
    }

    #[test]
    fn an_unset_hidden_list_shows_every_model_and_is_not_written() {
        let all = ids(&["a/opus", "a/haiku", "g/neon"]);
        let cfg = Config::default();
        assert_eq!(cfg.visible_models(&all, &[]), all);
        // An old config file has no list; a config without hidden models writes none.
        let old: Config = serde_json::from_value(serde_json::json!({"keep_awake": true})).unwrap();
        assert!(old.hidden_models.is_empty());
        assert!(!serde_json::to_string(&cfg).unwrap().contains("hidden_models"));
    }

    #[test]
    fn hidden_models_round_trip_through_config_json() {
        let home = crate::store::temp_home("hidden-models");
        let store = crate::store::Store::new(home);
        let mut cfg = Config::default();
        crate::hub::ConfigEdit::HideModels(ids(&["a/haiku", " g/neon ", ""])).apply_to(&mut cfg);
        assert_eq!(cfg.hidden_models.iter().cloned().collect::<Vec<_>>(), ids(&["a/haiku", "g/neon"]), "trimmed, and an empty id is dropped");
        store.save_config(&cfg).unwrap();
        assert_eq!(store.load_config().hidden_models, cfg.hidden_models);
        // A change is applied to the saved list: hiding again or showing an unknown id does nothing.
        crate::hub::ConfigEdit::HideModels(ids(&["a/haiku"])).apply_to(&mut cfg);
        crate::hub::ConfigEdit::ShowModels(ids(&["g/neon", "x/gone"])).apply_to(&mut cfg);
        assert_eq!(cfg.hidden_models.iter().cloned().collect::<Vec<_>>(), ids(&["a/haiku"]));
    }

    #[test]
    fn pickers_drop_hidden_models_but_keep_the_one_in_use() {
        let all = ids(&["a/opus", "a/haiku", "g/neon", "g/argon"]);
        let mut cfg = Config { hidden_models: ["a/haiku", "g/argon", "x/gone"].iter().map(|m| (*m).to_owned()).collect(), ..Config::default() };
        // Pi's order stays; an id pi no longer lists has no effect.
        assert_eq!(cfg.visible_models(&all, &[]), ids(&["a/opus", "g/neon"]));
        // A hidden model in use keeps its place in the list.
        assert_eq!(cfg.visible_models(&all, &["g/argon"]), ids(&["a/opus", "g/neon", "g/argon"]));
        // A model in use that pi does not list is not added: the picker shows it as the choice.
        assert_eq!(cfg.visible_models(&all, &["custom/model"]), ids(&["a/opus", "g/neon"]));
        // Every model hidden: the picker shows all of them, never nothing.
        cfg.hidden_models = all.iter().cloned().collect();
        assert_eq!(cfg.visible_models(&all, &[]), all);
        assert!(cfg.visible_models(&[], &["a/opus"]).is_empty());
    }

    #[test]
    fn display_states_collapse_the_engine_states_into_nine() {
        use DisplayState as D;
        use ThreadState as S;
        let auto = LimitPark { since: 0, resets_at: Some(10), auto: true };
        let manual = LimitPark { since: 0, resets_at: None, auto: false };
        let retry = Retry { at: 5, cause: String::new(), stopped_at: 0 };
        let cases = [
            (S::asked(""), D::WaitingOnYou, "Waiting on you"),
            (S::WaitingOnYou(Wait::Limit(auto)), D::ParkedOnLimit { manual: false }, "Parked on limit"),
            (S::WaitingOnYou(Wait::Limit(manual)), D::ParkedOnLimit { manual: true }, "Parked on limit"),
            (StateKind::ReadyForReview.into(), D::ReadyForReview, "Ready for review"),
            (S::Working, D::Working, "Working"),
            (StateKind::Queued.into(), D::Queued, "Queued"),
            (S::Landing, D::Merging, "Merging"),
            (StateKind::Failed.into(), D::Failed, "Failed"),
            // A failure Loom retries by itself reads as queued.
            (S::Failed { why: String::new(), retry: Some(retry) }, D::Queued, "Queued"),
            (StateKind::Stopped.into(), D::Stopped, "Stopped"),
            (StateKind::Idle.into(), D::Done, "Done"),
            (StateKind::Resolved.into(), D::Done, "Done"),
        ];
        for (st, want, label) in cases {
            let got = D::of(&st);
            assert_eq!(got, want, "{st:?}");
            assert_eq!(got.label(), label);
        }
        // Nine names, nine group keys, none of them the engine's internal words.
        let labels: std::collections::HashSet<_> = D::ALL.iter().map(|d| d.label()).collect();
        let keys: std::collections::HashSet<_> = D::ALL.iter().map(|d| d.key()).collect();
        assert_eq!((labels.len(), keys.len()), (9, 9));
        for d in D::ALL {
            for word in ["Landing", "Idle", "Resolved", "landing", "idle", "resolved"] {
                assert!(!d.label().contains(word) && !d.key().contains(word), "{d:?}");
            }
        }
        assert_eq!(D::ALL.map(|d| d.key()), ["waiting_on_you", "failed", "ready_for_review", "parked_on_limit", "working", "queued", "merging", "stopped", "done"]);
        assert_eq!(D::ParkedOnLimit { manual: true }.rank(), 3);
    }

    fn load_legacy_thread(extra: serde_json::Value) -> ThreadMeta {
        use serde_json::json;
        let mut v = json!({"id": "t-0001", "title": "x", "provider": "pi", "native_session_id": "", "model": "", "effort": "", "cwd": "/w/t-0001", "origin": "user", "created": 1, "updated": 50, "limit_continued": true, "retried": true});
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let t: ThreadMeta = serde_json::from_value(v).unwrap();
        let wrote = serde_json::to_value(&t).unwrap();
        for gone in ["reason", "ask", "limit_park", "limit_resets_at", "retry_at", "retry_cause", "retry_stopped_at", "resolved_at", "repo", "branch", "base", "base_oid", "kind"] {
            assert!(wrote.get(gone).is_none(), "{gone} is written in the new shape: {wrote}");
        }
        assert_eq!(serde_json::from_value::<ThreadMeta>(wrote).unwrap(), t, "the new shape reads back the same");
        assert!(t.limit_continued && t.retried, "the once-only latches stay");
        t
    }

    /// Hand-written `thread.json` files in the flat shape an older Loom wrote: each one loads into
    /// the typed state and workspace with nothing lost, and writes back in the new shape, which
    /// reads back the same.
    #[test]
    fn old_flat_thread_files_load_into_the_typed_state_and_workspace() {
        use serde_json::json;
        let s = |extra: serde_json::Value| load_legacy_thread(extra).state;
        assert_eq!(s(json!({"state": "queued", "reason": "Waiting for a free worker slot"})), ThreadState::Queued { why: "Waiting for a free worker slot".into() });
        assert_eq!(s(json!({"state": "working", "reason": ""})), ThreadState::Working);
        assert_eq!(s(json!({"state": "landing"})), ThreadState::Landing);
        assert_eq!(s(json!({"state": "ready_for_review", "reason": "Blocked"})), ThreadState::ReadyForReview { why: "Blocked".into() });
        assert_eq!(s(json!({"state": "idle", "reason": ""})), ThreadState::Idle { why: String::new() });
        assert_eq!(s(json!({"state": "stopped", "reason": "Stopped by you"})), ThreadState::Stopped { why: "Stopped by you".into() });
        assert_eq!(s(json!({"state": "resolved", "reason": "Merged", "resolved_at": 40})), ThreadState::Resolved { at: Some(40), why: "Merged".into() });
        assert_eq!(s(json!({"state": "resolved", "reason": "Merged", "resolved_at": null})), ThreadState::Resolved { at: None, why: "Merged".into() });
        assert_eq!(s(json!({"state": "failed", "reason": "Error: boom"})), ThreadState::Failed { why: "Error: boom".into(), retry: None });
        assert_eq!(
            s(json!({"state": "failed", "reason": "pi was busy. Loom tries again at 16:54.", "retry_at": 60, "retry_cause": "pi was busy", "retry_stopped_at": 45})),
            ThreadState::Failed { why: "pi was busy. Loom tries again at 16:54.".into(), retry: Some(Retry { at: 60, cause: "pi was busy".into(), stopped_at: 45 }) }
        );
        let w = |extra: serde_json::Value| load_legacy_thread(extra).state.wait().cloned().unwrap();
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Needs permission: BuildProject (xcode)", "ask": "allow BuildProject"})), Wait::Permission { tool: "BuildProject (xcode)".into(), ask: "allow BuildProject".into() });
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Merge conflict: a.rs, b.rs"})), Wait::MergeConflict { paths: "a.rs, b.rs".into() });
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Which DB?"})), Wait::Asked { text: "Which DB?".into() });
        let park = LimitPark { since: 30, resets_at: Some(90), auto: true };
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Usage limit reached", "limit_park": park, "limit_resets_at": 90})), Wait::Limit(park.clone()));
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Usage limit reached", "limit_resets_at": 90})), Wait::Limit(LimitPark { since: 50, resets_at: Some(90), auto: true }));
        assert_eq!(w(json!({"state": "waiting_on_you", "reason": "Usage limit reached"})), Wait::Limit(LimitPark { since: 50, resets_at: None, auto: false }));
        for reason in ["Needs permission: Bash", "Merge conflict: a.rs", "Which DB?", "Usage limit reached"] {
            assert_eq!(load_legacy_thread(json!({"state": "waiting_on_you", "reason": reason})).reason(), reason);
        }
        let ws = |extra: serde_json::Value| {
            let t = load_legacy_thread(extra);
            assert_eq!(t.cwd, "/w/t-0001");
            t.workspace
        };
        assert_eq!(
            ws(json!({"kind": "code", "repo": "api", "branch": "loom/p/t-0001-x", "base": "main", "base_oid": "abc"})),
            Workspace::Worktree { repo: "api".into(), branch: "loom/p/t-0001-x".into(), base: "main".into(), base_oid: Some("abc".into()) }
        );
        assert_eq!(ws(json!({"kind": "code", "repo": "api", "branch": "b", "base": "main", "base_oid": null})), Workspace::Worktree { repo: "api".into(), branch: "b".into(), base: "main".into(), base_oid: None });
        assert_eq!(ws(json!({"kind": "code", "repo": "api", "branch": null, "base": "main"})), Workspace::InRepo { repo: "api".into(), base: "main".into() });
        assert_eq!(ws(json!({"kind": "research", "repo": null, "branch": null, "base": null, "base_oid": null})), Workspace::Research);
        assert_eq!(ws(json!({})), Workspace::Research);
        let t = load_legacy_thread(json!({"kind": "code", "repo": null, "branch": "loom/t-0002-x", "base": "main", "base_oid": "abc"}));
        assert_eq!((t.kind(), t.repo(), t.branch(), t.base(), t.base_oid()), (ThreadKind::Code, None, Some("loom/t-0002-x"), Some("main"), Some("abc")));
        let t = load_legacy_thread(json!({"kind": "code", "repo": null, "branch": null, "base": null}));
        assert_eq!((t.kind(), t.repo(), t.branch(), t.base()), (ThreadKind::Code, None, None, None));
        let t = load_legacy_thread(json!({"state": "resolved", "reason": "Merged"}));
        assert_eq!(t.state.resolved_at(), None);
        assert_eq!(serde_json::from_value::<ThreadMeta>(json!({"id": "t-0004", "state": {"kind": "resolved", "at": 40, "why": "Merged"}})).unwrap().state.resolved_at(), Some(40));
        let t = load_legacy_thread(json!({"state": "waiting_on_you", "reason": "Usage limit reached", "limit_park": park, "repo": "api", "branch": "b", "base": "main"}));
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v["state"], json!({"kind": "waiting_on_you", "on": "limit", "since": 30, "resets_at": 90, "auto": true}));
        assert_eq!(v["workspace"], json!({"kind": "worktree", "repo": "api", "branch": "b", "base": "main", "base_oid": null}));
        serde_json::from_value::<ThreadMeta>(json!({"id": "t-0009", "state": "sleeping"})).unwrap_err();
    }

    /// Checkpoint rows keep a thread's state too: old rows (a word and a flat reason) load, and
    /// new rows write the typed state.
    #[test]
    fn old_checkpoint_rows_load_their_state() {
        use crate::checkpoint::Checkpoint;
        use serde_json::json;
        let row = |state: &str, reason: &str| -> Checkpoint {
            let cp: Checkpoint = serde_json::from_value(json!({"id": 2, "ts": 70, "turn": 1, "kind": "turn", "summary": "s", "files_changed": 0, "transcript_n": 3, "oid": null, "refname": null, "native_session_id": "n", "session_turns": 1, "started": true, "cost_checkpoint_usd": 0.0, "state": state, "reason": reason, "provider": "pi"})).unwrap();
            let back: Checkpoint = serde_json::from_value(serde_json::to_value(&cp).unwrap()).unwrap();
            assert_eq!(back, cp);
            cp
        };
        for (word, reason, want) in [
            ("queued", "", ThreadState::Queued { why: "".into() }),
            ("working", "", ThreadState::Working),
            ("idle", "", ThreadState::Idle { why: String::new() }),
            ("ready_for_review", "Blocked", ThreadState::ReadyForReview { why: "Blocked".into() }),
            ("stopped", "Stopped by you", ThreadState::Stopped { why: "Stopped by you".into() }),
            ("failed", "Error: boom", ThreadState::Failed { why: "Error: boom".into(), retry: None }),
            ("waiting_on_you", "Which DB?", ThreadState::asked("Which DB?")),
            ("waiting_on_you", "Usage limit reached", ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: 70, resets_at: None, auto: false }))),
            ("resolved", "Merged", ThreadState::Resolved { at: None, why: "Merged".into() }),
        ] {
            assert_eq!(row(word, reason).state, want, "{word}");
        }
    }

    fn check_thread_copy_roundtrip(
        src: &crate::store::Store,
        dst: &crate::store::Store,
        slug: &str,
        t: &ThreadMeta,
        miss: &mut impl FnMut(&str, bool),
    ) {
        use serde_json::Value;
        const MOVED: [&str; 14] = ["state", "reason", "ask", "limit_park", "limit_resets_at", "retry_at", "retry_cause", "retry_stopped_at", "resolved_at", "repo", "branch", "base", "base_oid", "kind"];
        let o: Value = serde_json::from_str(&std::fs::read_to_string(src.thread_dir(slug, &t.id).join("thread.json")).unwrap()).unwrap();
        dst.save_thread(slug, t).unwrap();
        let back = dst.load_thread(slug, &t.id).unwrap();
        miss("thread write/read", &back == t);
        let wrote: Value = serde_json::from_str(&std::fs::read_to_string(dst.thread_dir(slug, &t.id).join("thread.json")).unwrap()).unwrap();
        for (k, v) in o.as_object().unwrap() {
            let mut v = v.clone();
            if k == "steps" {
                v.as_object_mut().map(|m| m.remove("next_id"));
            }
            if !MOVED.contains(&k.as_str()) && wrote.get(k) != Some(&v) {
                miss(&format!("other key {k}"), false);
            }
        }
        let s = |k: &str| o.get(k).and_then(Value::as_str);
        let n = |k: &str| o.get(k).and_then(Value::as_i64);
        let word = s("state").unwrap_or("queued");
        let st = &back.state;
        miss("state", StateKind::parse(word) == Some(st.kind()));
        miss("reason", back.reason() == s("reason").unwrap_or(""));
        miss("limit_continued", back.limit_continued == o.get("limit_continued").and_then(Value::as_bool).unwrap_or(false));
        miss("retried", back.retried == o.get("retried").and_then(Value::as_bool).unwrap_or(false));
        let old_park = o.get("limit_park").filter(|v| !v.is_null()).map(|v| serde_json::from_value::<LimitPark>(v.clone()).unwrap());
        if word == "waiting_on_you" {
            let parked = old_park.is_some() || n("limit_resets_at").is_some() || s("reason") == Some("Usage limit reached");
            miss("park", st.park().is_some() == parked);
            miss("limit_resets_at", st.park().and_then(LimitPark::armed) == n("limit_resets_at"));
            if let Some(p) = &old_park {
                miss("limit_park", st.park() == Some(p));
            }
            if let Some(Wait::Permission { ask, .. }) = st.wait() {
                miss("ask", ask == s("ask").unwrap_or(""));
            }
        } else {
            miss("stale park dropped", old_park.is_none() && n("limit_resets_at").is_none());
        }
        if word == "failed" {
            miss("retry", st.retry().map(|r| (r.at, r.cause.as_str(), r.stopped_at)) == n("retry_at").map(|a| (a, s("retry_cause").unwrap_or(""), n("retry_stopped_at").unwrap_or(n("updated").unwrap_or(0)))));
        } else {
            miss("stale retry dropped", n("retry_at").is_none());
        }
        miss("resolved_at", st.resolved_at() == if word == "resolved" { n("resolved_at") } else { None });
        miss("cwd", back.cwd == s("cwd").unwrap_or(""));
        miss("repo", back.repo() == s("repo"));
        miss("branch", back.branch() == s("branch"));
        miss("base", back.base() == s("base"));
        miss("base_oid", back.base_oid() == s("base_oid").filter(|_| s("branch").is_some()));
        miss("base_oid without branch dropped", s("branch").is_some() || s("base_oid").is_none());
        miss("kind", back.kind() == s("kind").and_then(ThreadKind::parse).unwrap_or_default());
        miss("provider", back.provider == s("provider").unwrap_or(""));
        miss("origin", serde_json::to_value(&back.origin).unwrap() == o.get("origin").cloned().unwrap_or_else(|| "user".into()));
    }

    fn check_checkpoints_copy_roundtrip(
        src: &crate::store::Store,
        dst: &crate::store::Store,
        slug: &str,
        tid: &str,
        miss: &mut impl FnMut(&str, bool),
    ) -> usize {
        use crate::checkpoint::Checkpoint;
        use crate::store::{self, Row};
        use serde_json::Value;
        let path = src.thread_dir(slug, tid).join("checkpoints.jsonl");
        let Ok(text) = std::fs::read_to_string(&path) else { return 0 };
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let kept: Vec<Row<Checkpoint>> = store::read_rows(&path);
        assert_eq!(store::read_jsonl::<Checkpoint>(&path).len(), lines.len(), "a checkpoint row of {tid} did not load");
        let out = dst.thread_dir(slug, tid).join("checkpoints.jsonl");
        store::write_rows(&out, &kept).unwrap();
        let again: Vec<Row<Checkpoint>> = store::read_rows(&out);
        miss("checkpoint write/read", again == kept);
        for (row, line) in kept.iter().zip(&lines) {
            let Some(cp) = row.known() else {
                miss("checkpoint row unknown", false);
                continue;
            };
            let o: Value = serde_json::from_str(line).unwrap();
            let word = o.get("state").and_then(Value::as_str).unwrap_or("queued");
            miss("checkpoint state", StateKind::parse(word) == Some(cp.state.kind()));
            miss("checkpoint reason", cp.state.reason() == o.get("reason").and_then(Value::as_str).unwrap_or(""));
            let wrote = serde_json::to_value(cp).unwrap();
            for (k, v) in o.as_object().unwrap() {
                if !["state", "reason"].contains(&k.as_str()) && wrote.get(k) != Some(v) {
                    miss(&format!("checkpoint other key {k}"), false);
                }
            }
        }
        kept.len()
    }

    /// Every `thread.json` and checkpoint row in a copy of real data (active and archived
    /// projects) loads through the store, writes back through the store into a temp folder, and
    /// reads back the same, with each fact the old flat file held kept. Run by hand with
    /// `LOOM_DATA_COPY=<copy of a Loom data folder>`; it never writes there. Prints counts only.
    #[test]
    #[ignore]
    fn a_data_copy_loads_every_thread_and_checkpoint() {
        use crate::store::{self, Store};
        use std::collections::BTreeMap;
        let root = std::path::PathBuf::from(std::env::var("LOOM_DATA_COPY").expect("LOOM_DATA_COPY"));
        let (src, dst) = (Store::new(&root), Store::new(store::temp_home("data-copy")));
        let mut slugs = Vec::new();
        for (prefix, dir) in [("", src.projects_dir()), (".archive/", src.archive_dir())] {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.starts_with('.') && e.path().join("threads").is_dir() {
                    slugs.push(format!("{prefix}{name}"));
                }
            }
        }
        let mut bad: BTreeMap<String, usize> = BTreeMap::new();
        let mut miss = |what: &str, ok: bool| {
            if !ok {
                *bad.entry(what.to_owned()).or_default() += 1;
            }
        };
        let (mut threads, mut rows, mut projects) = (0, 0, 0);
        for slug in &slugs {
            projects += 1;
            let dirs: Vec<String> = std::fs::read_dir(src.project_dir(slug).join("threads")).unwrap().flatten().filter(|e| e.path().join("thread.json").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            let listed = src.list_threads(slug);
            assert_eq!(listed.len(), dirs.len(), "a thread.json in {slug} did not load");
            for t in &listed {
                threads += 1;
                check_thread_copy_roundtrip(&src, &dst, slug, t, &mut miss);
                rows += check_checkpoints_copy_roundtrip(&src, &dst, slug, &t.id, &mut miss);
            }
        }
        eprintln!("projects={projects} threads={threads} checkpoint_rows={rows} lost_or_changed={bad:?}");
        assert!(threads > 0);
        assert!(bad.is_empty(), "lost or changed: {bad:?}");
    }

    #[test]
    fn records_written_by_the_removed_fan_out_still_load() {
        // An archived fan-out loser: its group and archive fields are ignored, and it loads as
        // the ordinary resolved thread it was left as. Writing it back drops them.
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id":"t-0002","title":"Speed up (2 of 3)","state":"resolved","provider":"claude","native_session_id":"",
            "model":"opus","effort":"low","kind":"code","cwd":"/tmp/gone","origin":"fanout","created":0,"updated":0,
            "fanout":"f-001","archived":true,"branch":"loom/t-0002-speed-up","base":"main","base_oid":"9f3c2e1a7b"
        }))
        .unwrap();
        assert_eq!(t.state, ThreadState::from(StateKind::Resolved));
        assert_eq!(t.branch(), Some("loom/t-0002-speed-up"), "its branch is kept, so a new turn reuses it");
        let back = serde_json::to_value(&t).unwrap();
        assert!(back.get("fanout").is_none() && back.get("archived").is_none());
        // The coordinator's old suggestion card, and the group's own card: kinds this build does
        // not read, so they are kept and written back exactly as they were.
        for kind in ["fanout_suggestion", "fanout_card"] {
            let line = serde_json::json!({
                "n":7,"ts":0,"kind":kind,"thread":"f-001","status":"open",
                "items":[{"title":"Speed up","prompt":"Make it faster","repo":"demo","count":3,"started":"f-001"}]
            })
            .to_string();
            let e = <ConvEntry as crate::store::Line>::parse(&line);
            assert!(matches!(e.body, ConvBody::Unknown(_)), "{e:?}");
            assert_eq!((e.n, crate::store::Line::line(&e).unwrap()), (7, line));
        }
    }

    #[test]
    fn app_env_merges_under_the_project_env() {
        let map = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect::<BTreeMap<String, String>>();
        let app = map(&[("TZ", "UTC"), ("LANG", "en_US.UTF-8")]);
        let project = map(&[("TZ", "Europe/Paris"), ("NODE_ENV", "test")]);
        let got = merged_env(&app, &project);
        assert_eq!(got, vec![("LANG".into(), "en_US.UTF-8".into()), ("NODE_ENV".into(), "test".into()), ("TZ".into(), "Europe/Paris".into())], "a project key wins over the same app key");
        assert_eq!(merged_env(&app, &BTreeMap::new()).len(), 2);
        assert!(merged_env(&BTreeMap::new(), &BTreeMap::new()).is_empty());
    }

    #[test]
    fn app_instructions_come_first_and_empty_layers_drop_out() {
        let both = combined_instructions("Be brief.", "Use Rust.");
        assert_eq!(both, format!("{APP_INSTRUCTIONS_LABEL}\nBe brief.\n\nProject instructions:\nUse Rust."));
        assert!(both.find("Be brief.").unwrap() < both.find("Use Rust.").unwrap());
        assert_eq!(combined_instructions("  ", "Use Rust.\n"), "Use Rust.", "without app instructions the project text is unchanged");
        assert_eq!(combined_instructions("Be brief.", ""), format!("{APP_INSTRUCTIONS_LABEL}\nBe brief."));
        assert_eq!(combined_instructions("", " "), "");
    }

    #[test]
    fn appearance_resolves_against_the_system_and_defaults_to_it() {
        assert_eq!(Config::default().appearance, Appearance::System);
        assert!(Appearance::System.is_dark(true) && !Appearance::System.is_dark(false));
        assert!(!Appearance::Light.is_dark(true));
        assert!(Appearance::Dark.is_dark(false));
        assert_eq!(serde_json::to_string(&Appearance::Light).unwrap(), "\"light\"");
    }

    #[test]
    fn density_defaults_to_comfortable_and_serializes_snake_case() {
        assert_eq!(Config::default().density, Density::Comfortable);
        assert_eq!(serde_json::to_string(&Density::Comfortable).unwrap(), "\"comfortable\"");
        assert_eq!(serde_json::to_string(&Density::Compact).unwrap(), "\"compact\"");
        let missing: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.density, Density::Comfortable);
    }

    #[test]
    fn legacy_engine_config_and_threads_load_safely() {
        let legacy_cfg: Config = serde_json::from_str(r#"{"retired_alpha":true,"retired_bin":"/opt/homebrew/bin/retired"}"#).unwrap();
        assert_eq!(legacy_cfg.pi_bin, None);

        let legacy_thread: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0001", "provider": "retired"})).unwrap();
        assert!(legacy_thread.read_only(), "threads of a retired engine load read-only");
        let legacy_claude_thread: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0002", "provider": "claude"})).unwrap();
        assert!(legacy_claude_thread.read_only(), "historical claude threads load read-only");
        let pi_thread: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0003", "provider": "pi"})).unwrap();
        assert!(!pi_thread.read_only());

        assert_eq!(valid_provider("pi"), "pi");
        assert_eq!(valid_provider("retired"), "pi");
        assert_eq!(valid_provider("claude"), "pi");
        assert_eq!(valid_provider("unknown"), "pi");
    }

    /// Words an older Loom wrote, written by hand: every one still loads, and the ones this build
    /// does not know are kept as they are.
    #[test]
    fn old_words_load_and_unknown_words_survive() {
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0001", "origin": "fanout", "kind": ""})).unwrap();
        assert_eq!((t.origin.clone(), t.kind()), (ThreadOrigin::Other("fanout".into()), ThreadKind::Research));
        assert_eq!(serde_json::to_value(&t).unwrap()["origin"], "fanout", "an unknown origin is written back as read");
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0002", "origin": "import", "kind": "code", "repo": "api"})).unwrap();
        assert_eq!((t.kind(), t.origin), (ThreadKind::Code, ThreadOrigin::Import));
        // A thread file with no origin and no kind at all (the oldest shape) loads too.
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({"id": "t-0003"})).unwrap();
        assert_eq!((t.kind(), t.origin, t.state), (ThreadKind::Research, ThreadOrigin::User, ThreadState::from(StateKind::Queued)));
        assert_eq!(serde_json::from_value::<PermissionMode>(serde_json::json!("bypassPermissions")).unwrap(), PermissionMode::Manual);
        for m in PermissionMode::ALL {
            assert_eq!(serde_json::from_value::<PermissionMode>(serde_json::to_value(m).unwrap()).unwrap(), m);
        }
        for k in [ThreadKind::Code, ThreadKind::Research] {
            assert_eq!(serde_json::from_value::<ThreadKind>(serde_json::to_value(k).unwrap()).unwrap(), k);
        }
        for o in [ThreadOrigin::User, ThreadOrigin::Coordinator, ThreadOrigin::Suggestion, ThreadOrigin::Import, ThreadOrigin::Other("x".into())] {
            assert_eq!(serde_json::from_value::<ThreadOrigin>(serde_json::to_value(&o).unwrap()).unwrap(), o);
        }
    }

    #[test]
    fn a_new_thread_waits_on_the_coordinator_unless_the_user_started_it() {
        let user = ThreadMeta::new("t-0001", "Fix it", ThreadOrigin::User, 7);
        assert_eq!((user.coord_pending, user.pending_prompt, user.created, user.updated), (false, true, 7, 7));
        assert!(ThreadMeta::new("t-0002", "Fix it", ThreadOrigin::Coordinator, 7).coord_pending);
        assert!(ThreadMeta::new("t-0003", "Fix it", ThreadOrigin::Suggestion, 7).coord_pending);
    }

    #[test]
    fn a_target_names_a_thread_or_the_coordinator() {
        assert_eq!(Target::Coordinator.thread(), None);
        assert_eq!(Target::Thread("t-0001".into()).thread(), Some("t-0001"));
    }

    /// Config, Project and UiPrefs files from before the struct-level defaults: a missing field
    /// takes the same value the per-field defaults gave it.
    #[test]
    fn short_old_files_load_with_the_old_defaults() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.default_permission_mode, PermissionMode::AcceptEdits);
        let ui: UiPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(ui, UiPrefs::default());
        let p: Project = serde_json::from_value(serde_json::json!({"id": "x", "slug": "x", "name": "x", "created": 0})).unwrap();
        assert_eq!((p.next_thread, p.permission_mode), (1, None));
    }

    /// Reads `line` and writes it back: it must read as a known row, and the line it writes must
    /// read as the same row.
    fn round_trip<T: crate::store::Line + PartialEq + std::fmt::Debug>(line: &str, known: impl Fn(&T) -> bool) -> T {
        let row = T::parse(line);
        assert!(known(&row), "{line} did not read: {row:?}");
        let back = row.line().unwrap();
        assert_eq!(T::parse(&back), row, "{line} -> {back}");
        row
    }

    fn conv(line: serde_json::Value) -> ConvEntry {
        round_trip(&line.to_string(), |e: &ConvEntry| !matches!(e.body, ConvBody::Unknown(_)))
    }

    fn item(line: serde_json::Value) -> TranscriptItem {
        round_trip(&line.to_string(), |i: &TranscriptItem| !matches!(i.body, Item::Unknown(_)))
    }

    #[test]
    fn every_conversation_kind_and_state_round_trips() {
        use serde_json::json;
        conv(json!({"n": 1, "ts": 1, "kind": "user", "text": "Fix the build.", "attachments": ["/tmp/shot.png (copy of /tmp/a.png)"]}));
        conv(json!({"n": 1, "ts": 1, "kind": "user", "text": "Fix the build."}));
        for event in ["project_created", "thread_digest", "thread_reports", "user_message", "watcher_matched", ""] {
            let e = conv(json!({"n": 2, "ts": 1, "kind": "coordinator", "text": "On it.", "turn": 3, "event": event}));
            assert!(matches!(&e.body, ConvBody::Coordinator { turn: 3, event: ev, .. } if ev == event));
        }
        conv(json!({"n": 2, "ts": 1, "kind": "coordinator", "text": "", "turn": 1, "ui": [{"v": 1, "id": "c", "fallback": "Plan", "component": {"kind": "table"}}]}));
        conv(json!({"n": 3, "ts": 1, "kind": "system", "text": "Saved to memory."}));
        conv(json!({"n": 3, "ts": 1, "kind": "system", "text": "Loom quit.", "interrupted": "Split the fix."}));
        conv(json!({"n": 4, "ts": 1, "kind": "thread_card", "text": "Fix login", "thread": "t-0001", "asked": "Fix the login bug."}));
        conv(json!({"n": 5, "ts": 1, "kind": "decision_receipt", "text": "All 31", "thread": "t-0001", "asked": "Which locales?"}));
        for status in [CardStatus::Open, CardStatus::Accepted, CardStatus::Applied, CardStatus::Dismissed, CardStatus::Replaced, CardStatus::Started, CardStatus::Undone] {
            let w = word(&status);
            let items = json!([{"title": "Audit dates", "prompt": "List the tests.", "repo": "demo", "kind": "code", "started": "t-0002"}]);
            for kind in ["suggestions", "safeguards_receipt", "check_suggestions"] {
                let e = conv(json!({"n": 6, "ts": 1, "kind": kind, "text": "Two ideas.", "thread": "t-0001", "items": items, "status": w}));
                assert_eq!(e.body.card_status(), Some(status));
            }
            conv(json!({"n": 6, "ts": 1, "kind": "suggestions", "text": "", "items": [], "status": w}));
            conv(json!({"n": 7, "ts": 1, "kind": "proposal", "text": "Use pnpm.", "status": w}));
        }
        for (status, route) in [("open", None), ("answer_here", Some(Route::AnswerHere)), ("new_thread", Some(Route::NewThread)), ("sent:t-0003", Some(Route::Existing("t-0003".into())))] {
            let e = conv(json!({"n": 9, "ts": 1, "kind": "route_choice", "text": "Also the dark theme.", "attachments": ["/tmp/a.png"], "status": status}));
            assert!(matches!(&e.body, ConvBody::RouteChoice { route: r, .. } if *r == route), "{status}");
        }
        for status in [OutcomeStatus::Ready, OutcomeStatus::Parked, OutcomeStatus::Waiting, OutcomeStatus::Failed, OutcomeStatus::Stopped, OutcomeStatus::Done] {
            conv(json!({"n": 10, "ts": 1, "kind": "outcome", "text": "+2 commits · 14m", "thread": "t-0001", "title": "Fix login", "status": word(&status), "told": [{"to": "t-0002", "text": "Rebase.", "wait": false}]}));
            conv(json!({"n": 10, "ts": 1, "kind": "outcome", "text": "", "thread": "t-0001", "title": "Fix login", "status": word(&status)}));
        }
    }

    #[test]
    fn every_transcript_kind_and_state_round_trips() {
        use crate::report::ReportStatus;
        use serde_json::json;
        for status in [Delivery::Pending, Delivery::Sending, Delivery::Queued, Delivery::Removed, Delivery::Failed, Delivery::Sent, Delivery::Uncertain] {
            let i = item(json!({"n": 1, "ts": 1, "kind": "user", "text": "Fix it.", "status": word(&status)}));
            assert_eq!(i.delivery(), Some(status));
        }
        for steer in [Steer::Steering, Steer::Steered] {
            let i = item(json!({"n": 1, "ts": 1, "kind": "user", "text": "Use pnpm.", "status": "sent", "detail": word(&steer)}));
            assert!(matches!(i.body, Item::User { steer: Some(s), .. } if s == steer));
        }
        item(json!({"n": 2, "ts": 1, "kind": "assistant", "text": "Done."}));
        item(json!({"n": 3, "ts": 1, "kind": "system", "text": "Stopped."}));
        for mark in [SystemMark::RetryScheduled, SystemMark::Retry, SystemMark::SilencedTests] {
            item(json!({"n": 3, "ts": 1, "kind": "system", "text": "Retrying.", "detail": word(&mark)}));
        }
        for status in [ToolStatus::Running, ToolStatus::Ok, ToolStatus::Error, ToolStatus::Interrupted] {
            let i = item(json!({"n": 4, "ts": 1, "kind": "tool", "text": "ok", "tool": "Bash", "id": "tu-4", "status": word(&status), "detail": "cargo test", "step": "Running the tests"}));
            assert_eq!(i.tool_call().map(|c| c.status), Some(status));
            item(json!({"n": 4, "ts": 1, "kind": "tool", "tool": "read", "id": "tu-4", "status": word(&status)}));
        }
        for status in [ReqStatus::Open, ReqStatus::Allowed, ReqStatus::AllowedSession, ReqStatus::AllowedProject, ReqStatus::AllowedOutside, ReqStatus::Denied, ReqStatus::Answered, ReqStatus::Skipped, ReqStatus::Expired] {
            let i = item(json!({"n": 5, "ts": 1, "kind": "permission", "text": "", "tool": "bash", "id": "req-5", "status": word(&status), "detail": "rm -rf ~/x", "scope": {"reach": "always_ask", "reason": "It deletes a home folder."}}));
            assert_eq!(i.permission().map(|p| p.status), Some(status));
            item(json!({"n": 5, "ts": 1, "kind": "permission", "text": "Blue", "tool": "AskUserQuestion", "id": "req-6", "status": word(&status), "detail": "[]"}));
            item(json!({"n": 5, "ts": 1, "kind": "permission", "tool": "Edit", "id": "req-7", "status": word(&status), "scope": {"reach": "inside"}}));
        }
        let receipt = serde_json::to_value(crate::checks::Receipt::default()).unwrap();
        for status in [ReportStatus::Done, ReportStatus::NeedsInput, ReportStatus::Blocked, ReportStatus::InProgress] {
            item(json!({"n": 6, "ts": 1, "kind": "report", "text": "Fixed.", "status": word(&status)}));
            item(json!({"n": 6, "ts": 1, "kind": "report", "text": "Which?", "status": word(&status), "question": "Which?", "options": [{"label": "A", "description": "First"}, {"label": "B"}], "recommended": 0, "picked": 1, "safeguards": [receipt], "detail": "No report block; inferred from the reply.", "ui": [{"v": 1, "id": "baseline", "key": "baseline", "fallback": "t", "component": {"kind": "table", "title": "T", "columns": [], "rows": []}}]}));
        }
        for status in [HandoffStatus::Preparing, HandoffStatus::Done, HandoffStatus::Failed, HandoffStatus::Interrupted] {
            item(json!({"n": 7, "ts": 1, "kind": "handoff", "text": "packet", "id": "claude", "tool": "pi", "status": word(&status), "detail": "Summary written by pi."}));
            item(json!({"n": 7, "ts": 1, "kind": "handoff", "id": "pi", "tool": "pi", "status": word(&status)}));
        }
    }

    #[test]
    fn old_row_shapes_read_into_todays() {
        use crate::store::Line;
        // A system note a quit wrote, before `interrupted`: the message was in `asked`.
        let e = ConvEntry::parse(r#"{"n":1,"ts":5,"kind":"system","text":"Loom quit.","status":"interrupted_user","asked":"Split the fix."}"#);
        assert!(matches!(&e.body, ConvBody::System { interrupted: Some(m), .. } if m == "Split the fix."), "{e:?}");
        assert_eq!(e.line().unwrap(), r#"{"n":1,"ts":5,"kind":"system","text":"Loom quit.","interrupted":"Split the fix."}"#);
        // A coordinator reply before `turn` was written reads as turn 0.
        let e = ConvEntry::parse(r#"{"n":2,"ts":5,"kind":"coordinator","text":"Hi."}"#);
        assert!(matches!(e.body, ConvBody::Coordinator { turn: 0, .. }), "{e:?}");
        // A handoff without its packet, and a tool call without output or input.
        let i = TranscriptItem::parse(r#"{"n":3,"ts":5,"kind":"handoff","id":"claude","tool":"pi","status":"done"}"#);
        assert!(matches!(&i.body, Item::Handoff { text, from, to, status: HandoffStatus::Done, .. } if text.is_empty() && from == "claude" && to == "pi"), "{i:?}");
        let i = TranscriptItem::parse(r#"{"n":4,"ts":5,"kind":"tool","tool":"Bash","id":"tu-4","status":"ok"}"#);
        assert!(i.tool_call().is_some_and(|c| c.text.is_empty() && c.step.is_empty()), "{i:?}");
        // Older builds left out empty text and list fields: a thread card from before `asked`, a
        // receipt of a question with no words, a pi tool call with no id, cards with no items.
        for line in [
            r#"{"n":6,"ts":5,"kind":"thread_card","text":"Fix login","thread":"t-0001"}"#,
            r#"{"n":6,"ts":5,"kind":"decision_receipt","text":"A","thread":"t-0001"}"#,
            r#"{"n":6,"ts":5,"kind":"suggestions","text":"Why.","status":"open"}"#,
            r#"{"n":6,"ts":5,"kind":"safeguards_receipt","text":"","thread":"t-0001","status":"applied"}"#,
            r#"{"n":6,"ts":5,"kind":"outcome","text":"14m","thread":"t-0001","status":"done"}"#,
        ] {
            let e = round_trip(line, |e: &ConvEntry| !matches!(e.body, ConvBody::Unknown(_)));
            assert!(covers(&serde_json::from_str(&e.line().unwrap()).unwrap(), &serde_json::from_str(line).unwrap()), "{line}");
        }
        for line in [
            r#"{"n":7,"ts":5,"kind":"tool","text":"","tool":"bash","status":"ok"}"#,
            r#"{"n":7,"ts":5,"kind":"tool","text":"","id":"c1","status":"running"}"#,
            r#"{"n":7,"ts":5,"kind":"permission","text":"","tool":"bash","status":"open"}"#,
            r#"{"n":7,"ts":5,"kind":"handoff","text":"","status":"preparing"}"#,
        ] {
            let i = round_trip(line, |i: &TranscriptItem| !matches!(i.body, Item::Unknown(_)));
            assert!(covers(&serde_json::from_str(&i.line().unwrap()).unwrap(), &serde_json::from_str(line).unwrap()), "{line}");
        }
        // Empty fields older builds wrote are dropped on rewrite; nothing else is.
        let i = TranscriptItem::parse(r#"{"n":5,"ts":5,"kind":"assistant","text":"Done.","detail":"","tool":"","id":"","status":""}"#);
        assert_eq!(i.line().unwrap(), r#"{"n":5,"ts":5,"kind":"assistant","text":"Done."}"#);
    }

    #[test]
    fn a_row_this_build_cannot_read_is_written_back_byte_for_byte() {
        use crate::store::Line;
        for line in [
            r#"{"n":5,"ts":1,"kind":"future_kind","text":"x","extra":[1,2]}"#,
            // Kinds older builds wrote and this build no longer draws.
            r#"{"n":8,"ts":1,"kind":"model_switch_suggestion","text":"Parked.","thread":"t-0002","model":"google/gemini-4-argon","status":"open"}"#,
            r#"{"n":9,"ts":1,"kind":"setup_suggestion","repo":"demo","command":"npm ci","category":"install","status":"open"}"#,
            r#"{"n":6,"ts":1,"kind":"assistant","text":"a","from_a_newer_build":true}"#,
            r#"{"n":7,"ts":1,"kind":"tool","tool":"Bash","id":"tu","status":"paused"}"#,
            r#"{"n":"#,
            "not json",
        ] {
            let e = ConvEntry::parse(line);
            assert!(matches!(e.body, ConvBody::Unknown(_)), "{line}: {e:?}");
            assert_eq!(e.line().unwrap(), line);
            let i = TranscriptItem::parse(line);
            assert!(matches!(i.body, Item::Unknown(_)), "{line}: {i:?}");
            assert_eq!(i.line().unwrap(), line);
        }
        // A transcript message must say how far it got.
        let line = r#"{"n":8,"ts":1,"kind":"user","text":"hi"}"#;
        assert_eq!(TranscriptItem::parse(line).line().unwrap(), line);
        assert!(matches!(TranscriptItem::parse(line).body, Item::Unknown(_)));
        // The row keeps its number, so the next row is numbered after it.
        assert_eq!(TranscriptItem::parse(r#"{"n":9,"ts":3,"kind":"mystery"}"#).n, 9);
    }

    #[test]
    fn pr_landing_mode_defaults_persists_and_overrides_cleanly() {
        // Absent from legacy project.json and config.json -> defaults to SignAndMerge.
        let p_old: Project = serde_json::from_str(r#"{"id":"1","slug":"s","name":"N","pull_requests":true}"#).unwrap();
        assert_eq!(p_old.pr_landing_mode, None);
        let cfg_old: Config = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(cfg_old.default_pr_landing_mode, PrLandingMode::SignAndMerge);
        assert_eq!(p_old.effective(&cfg_old.project_defaults()).pr_landing_mode, PrLandingMode::SignAndMerge);

        // App default propagates to inheriting projects.
        let cfg_push = Config { default_pr_landing_mode: PrLandingMode::SignAndPushPr, ..Config::default() };
        assert_eq!(p_old.effective(&cfg_push.project_defaults()).pr_landing_mode, PrLandingMode::SignAndPushPr);

        // Project override beats app default, round-trips as snake_case, and resets cleanly.
        let mut p = p_old;
        p.pr_landing_mode = Some(PrLandingMode::SignAndPushPr);
        assert!(p.overrides(Overridable::PrLandingMode));
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["pr_landing_mode"], "sign_and_push_pr");
        let p2: Project = serde_json::from_value(json).unwrap();
        assert_eq!(p2.pr_landing_mode, Some(PrLandingMode::SignAndPushPr));
        assert_eq!(p2.effective(&cfg_old.project_defaults()).pr_landing_mode, PrLandingMode::SignAndPushPr);

        let mut p3 = p2;
        p3.clear_override(Overridable::PrLandingMode);
        assert!(!p3.overrides(Overridable::PrLandingMode));
        assert!(serde_json::to_value(&p3).unwrap().get("pr_landing_mode").is_none());
        assert_eq!(PrLandingMode::parse("sign_and_merge"), Some(PrLandingMode::SignAndMerge));
        assert_eq!(PrLandingMode::parse("sign_and_push_pr"), Some(PrLandingMode::SignAndPushPr));
        assert_eq!(PrLandingMode::parse("unknown"), None);
    }

    #[test]
    fn legacy_disk_files_with_removed_fields_deserialize_cleanly() {
        let p: Project = serde_json::from_str(r#"{"id":"1","slug":"s","name":"N","goal":"","status":"active","created":1,"repos":[],"env":{},"next_thread":1,"fuse_day":0,"fuse_count":0,"always_allow_tools":[],"outside_grants":[],"host_checks":[{"name":"gate","command":"true"}]}"#).unwrap();
        assert!(!p.freeze_new_threads);
        let cfg: Config = serde_json::from_str(r#"{"background_schedules":true}"#).unwrap();
        assert!(cfg.keep_awake);
        let tm: ThreadMeta = serde_json::from_str(r#"{"id":"t-0001","title":"T","status":"waiting","metric_observations":[{"check":"size","measured":10.0,"max_growth_pct":2.0,"passed":true,"recorded_at":1}],"autopilot_state":{"stage":"running_host_check"}}"#).unwrap();
        assert_eq!(tm.id, "t-0001");
        assert_eq!(tm.autopilot_state.stage, crate::autopilot::AutopilotStage::Idle);
    }

    #[test]
    fn thread_helpers_read_the_trust_stop_a_failed_setup_and_a_permission_wait() {
        let tm = |state: ThreadState| -> ThreadMeta {
            let mut t: ThreadMeta = serde_json::from_str(r#"{"id":"t-0001","title":"Fix login","status":"waiting","cwd":"/wt/t-0001"}"#).unwrap();
            t.state = state;
            t
        };
        // A failed setup that never prepared the workspace re-runs on Resume.
        let reason = format!("Error: workspace could not be created: {SETUP_FAILED}: npm ERR!");
        let mut setup = tm(ThreadState::from_old(StateKind::Failed, &reason));
        setup.prepared = false;
        assert!(setup.setup_failed());
        setup.prepared = true;
        assert!(!setup.setup_failed(), "a prepared workspace failed later, for another reason");
        assert!(!tm(ThreadState::from_old(StateKind::Failed, "Error: workspace could not be created: git said no")).setup_failed());

        // A permission wait reads as the request, not the stored tag.
        let ask = tm(ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash"));
        assert_eq!((ask.reason().as_ref(), ask.reason_words().as_ref()), ("Needs permission: Bash", "Allow Bash?"));
        assert_eq!(tm(ThreadState::from_old(StateKind::WaitingOnYou, "Which DB?")).reason_words(), "Which DB?");
    }

    #[test]
    fn conv_flags_number_the_entries_a_sidebar_row_reads() {
        let entry = |n, body| ConvEntry { n, ts: 0, body };
        let card = |status| ConvBody::Suggestions(SuggestionCard { text: String::new(), thread: None, items: Vec::new(), status });
        let route = |route| ConvBody::RouteChoice { text: String::new(), attachments: Vec::new(), route };
        let conv = vec![
            entry(1, route(None)),
            entry(2, route(Some(Route::AnswerHere))),
            entry(3, card(CardStatus::Open)),
            entry(4, card(CardStatus::Started)),
            entry(5, ConvBody::Proposal { text: String::new(), status: CardStatus::Open }),
            entry(6, ConvBody::System { text: "note".into(), interrupted: None, memory_diff: None }),
        ];
        let flags = ConvFlags::of(&conv);
        assert_eq!((flags.unrouted.as_slice(), flags.open_cards.as_slice()), (&[1][..], &[3, 5][..]));
        assert_eq!(ConvFlags::of(&[]), ConvFlags::default());
    }

    #[test]
    fn memory_diff_from_change_and_roundtrip() {
        let added = MemoryDiff::from_change("pitfalls.md", "TZ rule", None, Some("Tests need TZ=UTC.\nRun cargo test."));
        assert_eq!(added.added, vec!["Tests need TZ=UTC.", "Run cargo test."]);
        assert!(added.removed.is_empty());

        let updated = MemoryDiff::from_change(
            "pitfalls.md",
            "TZ rule",
            Some("Old line.\nKeep line."),
            Some("Keep line.\nNew line."),
        );
        assert_eq!(updated.removed, vec!["Old line."]);
        assert_eq!(updated.added, vec!["New line."]);

        let forgotten = MemoryDiff::from_change("pitfalls.md", "TZ rule", Some("Removed line."), None);
        assert_eq!(forgotten.removed, vec!["Removed line."]);
        assert!(forgotten.added.is_empty());

        // Identical or reordered re-save produces no fabricated added/removed lines.
        let noop = MemoryDiff::from_change("pitfalls.md", "TZ rule", Some("Line A.\nLine B."), Some("Line B.\nLine A."));
        assert!(noop.added.is_empty() && noop.removed.is_empty());

        let body = ConvBody::System {
            text: "Saved to memory: TZ rule".into(),
            interrupted: None,
            memory_diff: Some(updated.clone()),
        };
        let raw = serde_json::to_string(&body).unwrap();
        let back: ConvBody = serde_json::from_str(&raw).unwrap();
        assert_eq!(back, body);
        // Legacy System row without memory_diff still deserializes cleanly.
        let legacy: ConvBody = serde_json::from_str(r#"{"kind":"system","text":"Saved to memory: TZ rule"}"#).unwrap();
        assert!(matches!(legacy, ConvBody::System { memory_diff: None, .. }));
    }

}
