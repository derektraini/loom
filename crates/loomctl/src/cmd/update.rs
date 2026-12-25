//! `loomctl update [version] [--check] [--force] [--no-relaunch] [--app <path>] [--home <dir>] [--json]`:
//! resolve the latest Loom release on `github.com/derektraini/loom`, download the DMG
//! with a live progress bar, verify its SHA-256 checksum, safely swap `/Applications/Loom.app`,
//! and relaunch Loom if it was running.

use std::cmp::Ordering;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use loom_core::build_identity::{BuildChannel, BuildIdentity};
use loom_core::model::DisplayState;
use loom_core::store::Store;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::args::Args;

const GH_HOST: &str = "github.com";
const GH_API: &str = "https://api.github.com";
const GH_REPO: &str = "derektraini/loom";
const EXPECTED_BUNDLE_ID: &str = "dev.loom.app";
const DEFAULT_APP_PATH: &str = "/Applications/Loom.app";

const PROGRESS_WIDTH: usize = 24;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);
const CHUNK_SIZE: usize = 64 * 1024;
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

enum UpdateMode {
    CheckOnly,
    StageTo(PathBuf),
    Install { relaunch: bool },
}

struct UpdateOptions {
    requested_version: Option<String>,
    mode: UpdateMode,
    force: bool,
    json: bool,
    app_path: PathBuf,
    home: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Version {
    pub(crate) fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let trimmed = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre_part) = match trimmed.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (trimmed, None),
        };
        let mut parts = core.split('.');
        let major = parse_u64_part(parts.next(), raw)?;
        let minor = parse_u64_part(parts.next(), raw)?;
        let patch = parse_u64_part(parts.next(), raw)?;
        if parts.next().is_some() {
            bail!("invalid version `{raw}`: expected MAJOR.MINOR.PATCH");
        }
        let mut pre = Vec::new();
        if let Some(p) = pre_part {
            if p.is_empty() {
                bail!("invalid version `{raw}`: empty pre-release suffix");
            }
            for seg in p.split('.') {
                if seg.is_empty() {
                    bail!("invalid version `{raw}`: empty pre-release identifier");
                }
                if seg.chars().all(|c| c.is_ascii_digit()) {
                    let n = seg.parse::<u64>().with_context(|| format!("invalid version `{raw}`"))?;
                    pre.push(PreIdent::Numeric(n));
                } else {
                    pre.push(PreIdent::AlphaNum(seg.to_owned()));
                }
            }
        }
        Ok(Self { major, minor, patch, pre })
    }
}

fn parse_u64_part(part: Option<&str>, raw: &str) -> Result<u64> {
    let s = part.ok_or_else(|| anyhow!("invalid version `{raw}`: expected MAJOR.MINOR.PATCH"))?;
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
        bail!("invalid version `{raw}`: expected numeric MAJOR.MINOR.PATCH");
    }
    s.parse::<u64>().with_context(|| format!("invalid version `{raw}`"))
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
            (PreIdent::Numeric(_), PreIdent::AlphaNum(_)) => Ordering::Less,
            (PreIdent::AlphaNum(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNum(a), PreIdent::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            f.write_str("-")?;
            for (i, seg) in self.pre.iter().enumerate() {
                if i > 0 {
                    f.write_str(".")?;
                }
                match seg {
                    PreIdent::Numeric(n) => write!(f, "{n}")?,
                    PreIdent::AlphaNum(s) => f.write_str(s)?,
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssetInfo {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub api_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseInfo {
    pub tag: String,
    pub version: Version,
    pub html_url: Option<String>,
    pub dmg: AssetInfo,
    pub sha_asset: Option<AssetInfo>,
    pub body_sha256: Option<String>,
}

/// RAII cleanup for the temporary download directory, DMG mount point, and staging bundle.
struct TempWorkspace {
    dir: PathBuf,
    mount_dir: Option<PathBuf>,
    staging_app: Option<PathBuf>,
}

impl TempWorkspace {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("loom-update-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).with_context(|| format!("creating temp workspace {}", dir.display()))?;
        Ok(Self { dir, mount_dir: None, staging_app: None })
    }

    fn detach_mount(&mut self) {
        if let Some(mnt) = self.mount_dir.take() {
            detach_dmg(&mnt);
        }
    }

    fn take_staging(&mut self) -> Option<PathBuf> {
        self.staging_app.take()
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        self.detach_mount();
        if let Some(stage) = self.staging_app.take() {
            let _ = fs::remove_dir_all(&stage);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn run(args: &mut Args) -> Result<i32> {
    let opts = parse_options(args)?;
    run_with_options(opts)
}

fn parse_options(args: &mut Args) -> Result<UpdateOptions> {
    let check_only = args.flag("--check");
    let force = args.flag("--force");
    let no_relaunch = args.flag("--no-relaunch");
    let json = args.flag("--json");
    let app_path = match args.opt("--app")? {
        Some(p) => PathBuf::from(p),
        None => std::env::var_os("LOOM_UPDATE_APP_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_APP_PATH)),
    };
    let home = args.opt("--home")?.map(PathBuf::from);
    let stage_to = args.opt("--stage-to")?.map(PathBuf::from);
    let pos = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    if pos.len() > 1 {
        bail!("expected at most one version argument, got {}", pos.len());
    }
    let requested_version = pos.into_iter().next();
    let mode = if check_only {
        UpdateMode::CheckOnly
    } else if let Some(dest) = stage_to {
        UpdateMode::StageTo(dest)
    } else {
        UpdateMode::Install { relaunch: !no_relaunch }
    };
    Ok(UpdateOptions {
        requested_version,
        mode,
        force,
        json,
        app_path,
        home,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdatePolicy {
    DefaultLatest,
    ExplicitVersion,
    Force,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownloadOutput {
    Normal,
    Quiet,
    StageProgress,
}

/// Decide whether installing `target` over `installed` should be skipped as already up-to-date.
///
/// Reverting from a local ToT build (`LOOM_BUILD_CHANNEL == tot`) to an official release with the
/// same version bypasses the version-equal skip even without `--force`, and `--force` always
/// proceeds.
pub(crate) fn should_skip_update(
    installed: &Version,
    installed_channel: BuildChannel,
    target: &Version,
    policy: UpdatePolicy,
) -> Result<bool> {
    if policy == UpdatePolicy::Force {
        return Ok(false);
    }
    if installed_channel == BuildChannel::Tot && *installed == *target {
        return Ok(false);
    }
    let requested = policy == UpdatePolicy::ExplicitVersion;
    if *installed == *target || (!requested && *installed > *target) {
        return Ok(true);
    }
    if requested && *installed > *target {
        bail!(
            "installed Loom {installed} is newer than requested {target}. Pass --force to downgrade"
        );
    }
    Ok(false)
}

fn emit_check_only(
    opts: &UpdateOptions,
    installed: Option<&Version>,
    installed_channel: BuildChannel,
    release: &ReleaseInfo,
    update_available: bool,
) -> Result<i32> {
    if opts.json {
        let out = json!({
            "status": if update_available { "update_available" } else { "up_to_date" },
            "installed_version": installed.map(ToString::to_string),
            "installed_channel": installed_channel,
            "latest_version": release.version.to_string(),
            "tag": release.tag,
            "dmg": release.dmg.name,
            "dmg_size": release.dmg.size,
            "release_url": release.html_url,
            "app_path": opts.app_path.display().to_string(),
            "update_available": update_available,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        match installed {
            Some(cur) if update_available => {
                println!("Update available: Loom {cur} -> {} ({})", release.version, release.tag);
                println!("Run `loomctl update` to install it.");
            }
            Some(cur) => println!("Loom {cur} is up to date (latest: {}).", release.version),
            None => {
                println!("Loom is not installed at {} (latest: {}).", opts.app_path.display(), release.version);
                println!("Run `loomctl update` to install it.");
            }
        }
    }
    Ok(0)
}

fn download_and_mount_release(
    opts: &UpdateOptions,
    release: &ReleaseInfo,
    expected_sha256: &str,
    emit_stage: bool,
) -> Result<(TempWorkspace, PathBuf, String)> {
    let mut ws = TempWorkspace::new()?;
    let dmg_path = ws.dir.join(&release.dmg.name);
    if !opts.json && !emit_stage {
        eprintln!("Downloading {} ({}) from {}...", release.dmg.name, format_bytes(release.dmg.size), release.tag);
    }
    let token = resolve_auth_token()?;
    let dl_out = if emit_stage { DownloadOutput::StageProgress } else if opts.json { DownloadOutput::Quiet } else { DownloadOutput::Normal };
    let actual_sha256 = download_with_progress(&release.dmg, &token, &dmg_path, dl_out)?;
    verify_sha256(expected_sha256, &actual_sha256, &release.dmg.name, &opts.app_path)?;
    if emit_stage {
        eprintln!("LOOM_STAGE_PROGRESS phase=verified pct=75 detail=Verified SHA-256 · Mounting {}…", release.dmg.name);
    } else if !opts.json {
        eprintln!("Verified SHA-256: {actual_sha256}");
    }
    let mount_dir = ws.dir.join("mnt");
    fs::create_dir_all(&mount_dir).context("creating DMG mount directory")?;
    mount_dmg(&dmg_path, &mount_dir)?;
    ws.mount_dir = Some(mount_dir.clone());
    let src_app = mount_dir.join("Loom.app");
    if !src_app.is_dir() {
        bail!("Loom.app not found inside {}", release.dmg.name);
    }
    let src_bundle_id = read_plist_key(&src_app, "CFBundleIdentifier")?
        .ok_or_else(|| anyhow!("missing CFBundleIdentifier in downloaded Loom.app"))?;
    if src_bundle_id != EXPECTED_BUNDLE_ID {
        bail!("downloaded Loom.app has unexpected CFBundleIdentifier `{src_bundle_id}` (expected `{EXPECTED_BUNDLE_ID}`)");
    }
    Ok((ws, src_app, actual_sha256))
}

fn finish_stage_only(
    opts: &UpdateOptions,
    ws: &mut TempWorkspace,
    src_app: &Path,
    dest: &Path,
    release: &ReleaseInfo,
    actual_sha256: &str,
) -> Result<i32> {
    let _ = fs::remove_dir_all(dest);
    ws.staging_app = Some(dest.to_path_buf());
    eprintln!("LOOM_STAGE_PROGRESS phase=staging pct=88 detail=Staging Loom {}…", release.version);
    copy_app_bundle(src_app, dest)?;
    clear_quarantine(dest);
    let _ = ws.take_staging();
    ws.detach_mount();
    eprintln!("LOOM_STAGE_PROGRESS phase=staged pct=100 detail=Staged Loom {} (SHA-256 verified)", release.version);
    if opts.json {
        let out = json!({
            "status": "staged",
            "version": release.version.to_string(),
            "tag": release.tag,
            "sha256": actual_sha256,
            "staged_path": dest.display().to_string(),
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    }
    Ok(0)
}

fn install_mounted_release(
    opts: &UpdateOptions,
    ws: &mut TempWorkspace,
    src_app: &Path,
    stage_parent: &Path,
    release: &ReleaseInfo,
    installed: Option<&Version>,
    actual_sha256: &str,
) -> Result<i32> {
    let was_running = is_loom_running(&opts.app_path);
    if was_running && !opts.force {
        let store = match &opts.home {
            Some(h) => Store::new(h.clone()),
            None => Store::open_default(),
        };
        let busy = active_threads(&store);
        if !busy.is_empty() {
            bail!("Loom has {} active thread(s) ({}). Wait for them to finish or re-run with --force.", busy.len(), busy.join(", "));
        }
    }
    let pid = std::process::id();
    let staging_app = stage_parent.join(format!(".Loom.app.staging.{pid}"));
    let backup_app = stage_parent.join(format!(".Loom.app.prev.{pid}"));
    let _ = fs::remove_dir_all(&staging_app);
    let _ = fs::remove_dir_all(&backup_app);
    ws.staging_app = Some(staging_app.clone());
    if !opts.json {
        eprintln!("Staging Loom {}...", release.version);
    }
    copy_app_bundle(src_app, &staging_app)?;
    clear_quarantine(&staging_app);
    if was_running {
        if !opts.json {
            eprintln!("Quitting running Loom...");
        }
        quit_loom(&opts.app_path, QUIT_TIMEOUT)?;
    }
    let _ = inspect_installed_app(&opts.app_path)?;
    swap_app_bundle(&staging_app, &opts.app_path, &backup_app)?;
    let _ = ws.take_staging();
    ws.detach_mount();
    let (relaunched, relaunch_error) = relaunch_after_install(opts, release, was_running);
    if opts.json {
        let out = json!({
            "status": "updated",
            "previous_version": installed.map(ToString::to_string),
            "installed_version": release.version.to_string(),
            "tag": release.tag,
            "sha256": actual_sha256,
            "app_path": opts.app_path.display().to_string(),
            "was_running": was_running,
            "relaunched": relaunched,
            "relaunch_error": relaunch_error,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if let Some(prev) = installed {
        println!("Updated Loom {prev} -> {} at {}", release.version, opts.app_path.display());
    } else {
        println!("Installed Loom {} at {}", release.version, opts.app_path.display());
    }
    Ok(0)
}

fn relaunch_after_install(opts: &UpdateOptions, release: &ReleaseInfo, was_running: bool) -> (bool, Option<String>) {
    if !(was_running && matches!(opts.mode, UpdateMode::Install { relaunch: true })) {
        return (false, None);
    }
    if !opts.json {
        eprintln!("Relaunching Loom...");
    }
    match relaunch_loom(&opts.app_path) {
        Ok(()) => (true, None),
        Err(e) => {
            if !opts.json {
                eprintln!("warning: Loom {} was installed, but relaunch failed: {e:#}\nOpen it manually with: open -a {}", release.version, opts.app_path.display());
            }
            (false, Some(format!("{e:#}")))
        }
    }
}

fn run_with_options(opts: UpdateOptions) -> Result<i32> {
    // 1. Validate existing target bundle identity before doing any network or disk work.
    let installed = inspect_installed_app(&opts.app_path)?;
    let installed_channel = BuildIdentity::from_app_bundle(&opts.app_path).map_or(BuildChannel::Release, |id| id.channel);
    let stage_to = match &opts.mode {
        UpdateMode::StageTo(dest) => Some(dest.as_path()),
        UpdateMode::CheckOnly | UpdateMode::Install { .. } => None,
    };
    if let Some(dest) = stage_to {
        // Staging replaces what is there, so only another Loom bundle may be there.
        inspect_installed_app(dest)?;
    }
    let emit_stage = stage_to.is_some();

    // 2. Resolve target release metadata from github.com/derektraini/loom.
    if emit_stage {
        eprintln!("LOOM_STAGE_PROGRESS phase=fetch pct=5 detail=Checking latest release…");
    }
    let release = fetch_release(opts.requested_version.as_deref())?;
    let update_available = installed.as_ref().is_none_or(|cur| release.version > *cur || (installed_channel == BuildChannel::Tot && release.version == *cur));
    if matches!(opts.mode, UpdateMode::CheckOnly) {
        return emit_check_only(&opts, installed.as_ref(), installed_channel, &release, update_available);
    }

    // 3. Compare installed version/channel against target release unless --force is set.
    let policy = if opts.force { UpdatePolicy::Force } else if opts.requested_version.is_some() { UpdatePolicy::ExplicitVersion } else { UpdatePolicy::DefaultLatest };
    if let Some(cur) = &installed
        && should_skip_update(cur, installed_channel, &release.version, policy)?
    {
        if opts.json {
            let out = json!({"status": "up_to_date", "installed_version": cur.to_string(), "installed_channel": installed_channel, "latest_version": release.version.to_string(), "tag": release.tag, "app_path": opts.app_path.display().to_string()});
            println!("{}", serde_json::to_string_pretty(&out)?);
        } else {
            println!("Loom {cur} is already up to date.");
        }
        return Ok(0);
    }

    // 4-5. Resolve expected SHA-256 and check target parent directory before downloading.
    let expected_sha256 = resolve_expected_sha256(&release)?;
    let target_path = stage_to.unwrap_or(&opts.app_path);
    let stage_parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("invalid {} path: {}", if stage_to.is_some() { "stage" } else { "app" }, target_path.display()))?;
    if !stage_parent.is_dir() {
        bail!("target directory does not exist: {}", stage_parent.display());
    }

    // 6-8. Download, verify SHA-256, mount DMG, and verify bundled Loom.app identity.
    let (mut ws, src_app, actual_sha256) = download_and_mount_release(&opts, &release, &expected_sha256, emit_stage)?;
    if let Some(dest) = stage_to {
        return finish_stage_only(&opts, &mut ws, &src_app, dest, &release, &actual_sha256);
    }
    install_mounted_release(&opts, &mut ws, &src_app, stage_parent, &release, installed.as_ref(), &actual_sha256)
}

/// Inspect an existing app bundle, enforcing the `dev.loom.app` bundle ID guard and returning its
/// installed version (or `None` if no bundle exists at `app_path`).
pub(crate) fn inspect_installed_app(app_path: &Path) -> Result<Option<Version>> {
    if !app_path.exists() {
        return Ok(None);
    }
    let bundle_id = read_plist_key(app_path, "CFBundleIdentifier")?;
    match bundle_id.as_deref() {
        Some(EXPECTED_BUNDLE_ID) => {}
        Some(other) => bail!(
            "{} has unexpected CFBundleIdentifier `{other}` (expected `{EXPECTED_BUNDLE_ID}`). Refusing to overwrite it.",
            app_path.display()
        ),
        None => bail!(
            "{} exists but has no readable CFBundleIdentifier in Contents/Info.plist. Refusing to overwrite it.",
            app_path.display()
        ),
    }
    let version_str = read_plist_key(app_path, "CFBundleShortVersionString")?
        .ok_or_else(|| anyhow!("{} has no CFBundleShortVersionString in Contents/Info.plist", app_path.display()))?;
    let version = Version::parse(&version_str)
        .with_context(|| format!("invalid CFBundleShortVersionString `{version_str}` in {}", app_path.display()))?;
    Ok(Some(version))
}

fn read_plist_key(app_path: &Path, key: &str) -> Result<Option<String>> {
    let plist = app_path.join("Contents/Info.plist");
    if !plist.is_file() {
        return Ok(None);
    }
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print :{key}")])
        .arg(&plist)
        .output()
        .with_context(|| format!("running PlistBuddy on {}", plist.display()))?;
    if !out.status.success() {
        return Ok(None);
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if val.is_empty() { Ok(None) } else { Ok(Some(val)) }
}

fn fetch_release(requested_version: Option<&str>) -> Result<ReleaseInfo> {
    let endpoint = match requested_version {
        Some(raw) => {
            let v = Version::parse(raw)?;
            format!("repos/{GH_REPO}/releases/tags/v{v}")
        }
        None => format!("repos/{GH_REPO}/releases/latest"),
    };
    let out = Command::new("gh")
        .env("GH_HOST", GH_HOST)
        .args(["api", "--hostname", GH_HOST, &endpoint])
        .output()
        .context("running `gh` (install GitHub CLI with `brew install gh`)")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        if detail.contains("not logged into") || detail.contains("authentication") || detail.contains("Bad credentials") {
            bail!("gh is not signed in to {GH_HOST}. Run: gh auth login --hostname {GH_HOST}");
        }
        bail!("could not fetch release from {GH_HOST}/{GH_REPO} ({endpoint}): {detail}");
    }
    let json: Value = serde_json::from_slice(&out.stdout)
        .context("parsing GitHub release JSON from `gh api`")?;
    parse_release(&json)
}

/// Parse GitHub REST API release JSON into [`ReleaseInfo`].
pub(crate) fn parse_release(json: &Value) -> Result<ReleaseInfo> {
    let tag = json["tag_name"]
        .as_str()
        .ok_or_else(|| anyhow!("release JSON missing `tag_name`"))?
        .to_owned();
    let version = Version::parse(&tag)
        .with_context(|| format!("release tag `{tag}` is not a valid semantic version"))?;
    let html_url = json["html_url"].as_str().map(ToOwned::to_owned);
    let dmg_name = format!("Loom-{version}.dmg");
    let sha_name = format!("{dmg_name}.sha256");

    let assets = json["assets"]
        .as_array()
        .ok_or_else(|| anyhow!("release `{tag}` has no assets array"))?;

    let expected_prefix = format!("{GH_API}/repos/{GH_REPO}/releases/assets/");
    let mut dmg: Option<AssetInfo> = None;
    let mut sha_asset: Option<AssetInfo> = None;
    for a in assets {
        let Some(name) = a["name"].as_str() else { continue };
        let id = a["id"].as_u64().unwrap_or(0);
        let size = a["size"].as_u64().unwrap_or(0);
        let api_url = a["url"].as_str().unwrap_or("").to_owned();
        if name == dmg_name || (name == sha_name && !api_url.is_empty()) {
            if api_url.is_empty() { bail!("release `{tag}` asset `{dmg_name}` is missing API `url`"); }
            if !api_url.starts_with(&expected_prefix) { bail!("release `{tag}` asset `{name}` has an untrusted API URL `{api_url}`"); }
            let asset = AssetInfo { id, name: name.to_owned(), size, api_url };
            if name == dmg_name { dmg = Some(asset); } else { sha_asset = Some(asset); }
        }
    }

    let dmg = dmg.ok_or_else(|| anyhow!("release `{tag}` does not contain `{dmg_name}`"))?;
    let body_sha256 = json["body"]
        .as_str()
        .and_then(|body| extract_sha256_from_body(body, &dmg_name));

    Ok(ReleaseInfo { tag, version, html_url, dmg, sha_asset, body_sha256 })
}

fn extract_sha256_from_body(body: &str, dmg_name: &str) -> Option<String> {
    for line in body.lines() {
        if !line.contains(dmg_name) {
            continue;
        }
        for tok in line.split(|c: char| c.is_whitespace() || c == '`' || c == '*' || c == '|') {
            if is_sha256_hex(tok) {
                return Some(tok.to_ascii_lowercase());
            }
        }
    }
    None
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parse a `shasum -a 256` file (`<64-hex>  Loom-0.8.0.dmg`, `<64-hex> *Loom-0.8.0.dmg`, or bare `<64-hex>`).
pub(crate) fn parse_sha256_file(content: &str, expected_filename: &str) -> Result<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts
            .next()
            .ok_or_else(|| anyhow!("checksum file is empty"))?;
        if !is_sha256_hex(hash) {
            bail!("invalid SHA-256 digest `{hash}` in checksum file");
        }
        if let Some(raw_name) = parts.next() {
            let name = raw_name.strip_prefix('*').unwrap_or(raw_name);
            let base = Path::new(name)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(name);
            if base != expected_filename {
                bail!(
                    "checksum file references `{base}`, expected `{expected_filename}`"
                );
            }
        }
        return Ok(hash.to_ascii_lowercase());
    }
    bail!("checksum file did not contain a SHA-256 digest")
}

fn resolve_expected_sha256(release: &ReleaseInfo) -> Result<String> {
    if let Some(sha_asset) = &release.sha_asset {
        let endpoint = format!("repos/{GH_REPO}/releases/assets/{}", sha_asset.id);
        let out = Command::new("gh")
            .env("GH_HOST", GH_HOST)
            .args([
                "api",
                "--hostname",
                GH_HOST,
                "-H",
                "Accept: application/octet-stream",
                &endpoint,
            ])
            .output()
            .context("downloading SHA-256 checksum asset via `gh api`")?;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            return parse_sha256_file(&text, &release.dmg.name);
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if let Some(body_hash) = &release.body_sha256 {
            return Ok(body_hash.clone());
        }
        bail!("failed to download checksum asset `{}`: {}", sha_asset.name, err.trim());
    }
    if let Some(body_hash) = &release.body_sha256 {
        return Ok(body_hash.clone());
    }
    bail!(
        "release `{}` has no `{}.sha256` asset and no SHA-256 checksum in its release notes. Refusing to install unverified DMG",
        release.tag,
        release.dmg.name
    )
}

fn resolve_auth_token() -> Result<String> {
    if let Ok(val) = std::env::var("GH_TOKEN")
        && !val.trim().is_empty()
    {
        return Ok(val.trim().to_owned());
    }
    let out = Command::new("gh")
        .env("GH_HOST", GH_HOST)
        .args(["auth", "token", "--hostname", GH_HOST])
        .output()
        .context("running `gh auth token`")?;
    if !out.status.success() {
        bail!(
            "could not read auth token for {GH_HOST} (run `gh auth login --hostname {GH_HOST}`): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if token.is_empty() {
        bail!("empty auth token returned by `gh auth token --hostname {GH_HOST}`");
    }
    Ok(token)
}

fn emit_stage_download_progress(asset_name: &str, downloaded: u64, total: u64, elapsed: Duration) {
    let pct = if total > 0 {
        10 + ((downloaded as f64 / total as f64).clamp(0.0, 1.0) * 60.0).round() as u64
    } else {
        35
    };
    let secs = elapsed.as_secs_f64();
    let speed = if secs >= 0.05 { format!("{}/s", format_bytes((downloaded as f64 / secs) as u64)) } else { "--/s".to_owned() };
    let detail = if total > 0 {
        format!("Downloading {asset_name} ({} / {} · {speed})…", format_bytes(downloaded), format_bytes(total))
    } else {
        format!("Downloading {asset_name} ({} · {speed})…", format_bytes(downloaded))
    };
    eprintln!("LOOM_STAGE_PROGRESS phase=download pct={pct} detail={detail}");
}

fn download_with_progress(asset: &AssetInfo, token: &str, dest: &Path, output_mode: DownloadOutput) -> Result<String> {
    let quiet = output_mode == DownloadOutput::Quiet;
    let emit_stage = output_mode == DownloadOutput::StageProgress;
    if token.chars().any(|c| matches!(c, '\r' | '\n' | '"')) { bail!("GitHub auth token contains invalid header characters"); }
    let mut child = Command::new("curl")
        .args(["-fSL", "--silent", "--show-error", "--retry", "2", "--retry-delay", "1", "-K", "-", "--proto", "=https", "--", &asset.api_url])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().context("spawning `curl` to download release DMG")?;

    // Pass Authorization header via stdin config so the token never appears in `ps` argv.
    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "header = \"Accept: application/octet-stream\"")?;
        writeln!(stdin, "header = \"Authorization: token {token}\"")?;
    }
    let mut stdout = child.stdout.take().ok_or_else(|| anyhow!("missing stdout pipe from curl"))?;
    let mut file = File::create(dest).with_context(|| format!("creating temp DMG file {}", dest.display()))?;

    let is_tty = !quiet && !emit_stage && io::stderr().is_terminal();
    let stream_res = stream_and_hash(&mut stdout, &mut file, asset.size, |downloaded, total, elapsed| {
        if emit_stage {
            emit_stage_download_progress(&asset.name, downloaded, total, elapsed);
        } else if is_tty {
            let line = format_progress_line(downloaded, total, elapsed);
            let _ = write!(io::stderr(), "\r{line}");
            let _ = io::stderr().flush();
        }
    });
    if is_tty {
        let _ = writeln!(io::stderr());
    }
    let output = child.wait_with_output().context("waiting for `curl`")?;
    if !output.status.success() {
        bail!("download of `{}` failed: {}", asset.name, String::from_utf8_lossy(&output.stderr).trim());
    }
    let (downloaded, digest) = stream_res?;
    file.flush().context("flushing downloaded DMG")?;
    if !quiet && !emit_stage && !is_tty {
        eprintln!("Downloaded {} ({})", asset.name, format_bytes(downloaded));
    }
    Ok(digest)
}

/// Stream bytes from `reader` into `writer`, computing SHA-256 and invoking `on_progress` at most
/// every [`PROGRESS_INTERVAL`] (plus once at completion).
pub(crate) fn stream_and_hash<R: Read, W: Write, F: FnMut(u64, u64, Duration)>(
    reader: &mut R,
    writer: &mut W,
    total_bytes: u64,
    mut on_progress: F,
) -> Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut downloaded: u64 = 0;
    let start = Instant::now();
    let mut last_draw = Instant::now();
    on_progress(0, total_bytes, Duration::ZERO);

    loop {
        let n = reader.read(&mut buf).context("reading download stream")?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n]).context("writing DMG to temp file")?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if last_draw.elapsed() >= PROGRESS_INTERVAL {
            on_progress(downloaded, total_bytes, start.elapsed());
            last_draw = Instant::now();
        }
    }
    on_progress(downloaded, total_bytes, start.elapsed());

    let digest = format!("{:x}", hasher.finalize());
    Ok((downloaded, digest))
}

pub(crate) fn verify_sha256(expected: &str, actual: &str, dmg_name: &str, app_path: &Path) -> Result<()> {
    if !expected.eq_ignore_ascii_case(actual) {
        bail!(
            "SHA-256 verification failed for `{dmg_name}`\n  expected: {}\n  actual:   {}\n{} was not modified.",
            expected.to_ascii_lowercase(),
            actual.to_ascii_lowercase(),
            app_path.display()
        );
    }
    Ok(())
}

pub(crate) fn format_progress_line(downloaded: u64, total: u64, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64();
    let speed = if secs >= 0.05 {
        format!("{}/s", format_bytes((downloaded as f64 / secs) as u64))
    } else {
        "--/s".to_owned()
    };
    if total > 0 {
        let ratio = (downloaded as f64 / total as f64).clamp(0.0, 1.0);
        let pct = (ratio * 100.0).round() as u64;
        let filled = ((ratio * PROGRESS_WIDTH as f64).round() as usize).min(PROGRESS_WIDTH);
        let mut bar = String::with_capacity(PROGRESS_WIDTH);
        for i in 0..PROGRESS_WIDTH {
            if i < filled {
                bar.push('=');
            } else if i == filled && filled < PROGRESS_WIDTH {
                bar.push('>');
            } else {
                bar.push(' ');
            }
        }
        format!(
            "[{bar}] {pct:>3}%  {} / {}  {speed}   ",
            format_bytes(downloaded),
            format_bytes(total)
        )
    } else {
        format!("Downloaded {}  {speed}   ", format_bytes(downloaded))
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn mount_dmg(dmg_path: &Path, mount_dir: &Path) -> Result<()> {
    let out = Command::new("hdiutil")
        .arg("attach")
        .arg(dmg_path)
        .args(["-nobrowse", "-readonly", "-mountpoint"])
        .arg(mount_dir)
        .arg("-quiet")
        .output()
        .context("running `hdiutil attach`")?;
    if !out.status.success() {
        bail!(
            "failed to mount {}: {}",
            dmg_path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn detach_dmg(mount_dir: &Path) {
    let ok = Command::new("hdiutil")
        .arg("detach")
        .arg(mount_dir)
        .arg("-quiet")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        let _ = Command::new("hdiutil")
            .arg("detach")
            .arg(mount_dir)
            .args(["-force", "-quiet"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub(crate) fn copy_app_bundle(src: &Path, dst: &Path) -> Result<()> {
    let out = Command::new("ditto")
        .arg(src)
        .arg(dst)
        .output()
        .context("running `ditto` to stage Loom.app")?;
    if !out.status.success() {
        bail!(
            "failed to copy Loom.app to staging path {}: {}",
            dst.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

pub(crate) fn clear_quarantine(app_path: &Path) {
    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(app_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Atomically replace `target` with `staging`, keeping `backup` in place on success so callers
/// (like `loomctl swap`) can health-check the new bundle and auto-rollback or archive `backup`.
/// Returns `Ok(true)` when a previous bundle was moved to `backup`, `Ok(false)` when `target` did
/// not exist yet.
pub(crate) fn swap_app_bundle_keep_backup(staging: &Path, target: &Path, backup: &Path) -> Result<bool> {
    if target.exists() {
        fs::rename(target, backup).with_context(|| {
            format!(
                "moving existing {} to backup {} (check write permissions on {})",
                target.display(),
                backup.display(),
                target.parent().unwrap_or(Path::new("/")).display()
            )
        })?;
        if let Err(err) = fs::rename(staging, target) {
            match fs::rename(backup, target) {
                Ok(()) => bail!(
                    "failed to move staged Loom.app into {}: {err}. Restored previous installation",
                    target.display()
                ),
                Err(restore_err) => bail!(
                    "failed to move staged Loom.app into {}: {err}. Rollback also failed ({restore_err}). Previous app is at {}",
                    target.display(),
                    backup.display()
                ),
            }
        }
        Ok(true)
    } else {
        fs::rename(staging, target).with_context(|| {
            format!(
                "moving staged Loom.app into {} (check write permissions)",
                target.display()
            )
        })?;
        Ok(false)
    }
}

/// Atomically replace `target` with `staging`, keeping `backup` until the swap succeeds and
/// restoring `backup` if moving `staging` into `target` fails.
pub(crate) fn swap_app_bundle(staging: &Path, target: &Path, backup: &Path) -> Result<()> {
    if swap_app_bundle_keep_backup(staging, target, backup)? {
        // New app is live; remove backup best-effort.
        let _ = fs::remove_dir_all(backup);
    }
    Ok(())
}

fn loom_pids(app_path: &Path) -> Vec<String> {
    let pattern = format!("^{}/Contents/MacOS/loom([[:space:]]|$)", app_path.display());
    let Ok(out) = Command::new("pgrep").args(["-f", &pattern]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn loom_pids_u32(app_path: &Path) -> Vec<u32> {
    loom_pids(app_path)
        .into_iter()
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|&p| p != 0)
        .collect()
}

fn is_loom_running(app_path: &Path) -> bool {
    !loom_pids(app_path).is_empty()
}

fn active_threads(store: &Store) -> Vec<String> {
    let mut busy = Vec::new();
    for p in store.list_projects() {
        for t in store.list_threads(&p.slug) {
            if matches!(
                t.display_state(),
                DisplayState::Working | DisplayState::Queued | DisplayState::Merging
            ) {
                busy.push(format!("{}/{} ({})", p.slug, t.id, t.display_state().label()));
            }
        }
    }
    busy
}

fn quit_loom(app_path: &Path, timeout: Duration) -> Result<()> {
    // 1. Ask Loom to quit cleanly via Apple Event (works in user Terminal).
    let _ = Command::new("osascript")
        .args(["-e", &format!("tell application id \"{EXPECTED_BUNDLE_ID}\" to quit")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let half = timeout / 2;
    let start = Instant::now();
    while start.elapsed() < half {
        if !is_loom_running(app_path) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    // 2. Fallback: send SIGTERM to the exact Loom PIDs matched for this app bundle.
    let pids = loom_pids(app_path);
    if !pids.is_empty() {
        let _ = Command::new("kill")
            .arg("-TERM")
            .args(&pids)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    while start.elapsed() < timeout {
        if !is_loom_running(app_path) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    bail!(
        "Loom did not quit within {}s. Aborting update before modifying {}. Quit Loom manually and re-run `loomctl update`.",
        timeout.as_secs(),
        app_path.display()
    )
}

/// Launch `app_path` through `open -a`, retrying briefly. Right after the old Loom exits (or the
/// bundle is renamed in place), LaunchServices can still hold the dead instance and reject the
/// open with error -600 (procNotFound); a retry a moment later succeeds.
pub(crate) fn relaunch_loom(app_path: &Path) -> Result<()> {
    let backoff_ms = [250, 500, 1000, 2000].map(Duration::from_millis);
    relaunch_with_retry(app_path, &backoff_ms, |p| {
        let out = Command::new("open").arg("-a").arg(p).output().context("running `open -a`")?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            bail!("`open -a {}` exited with {}: {}", p.display(), out.status, stderr.trim());
        }
        Ok(())
    })
}

fn relaunch_with_retry(app: &Path, backoff: &[Duration], mut open: impl FnMut(&Path) -> Result<()>) -> Result<()> {
    for delay in backoff {
        if open(app).is_ok() {
            return Ok(());
        }
        std::thread::sleep(*delay);
    }
    open(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn relaunch_retries_transient_open_failure() {
        let backoff = [Duration::ZERO; 3];
        let mut calls = 0;
        let res = relaunch_with_retry(Path::new("/Applications/Loom.app"), &backoff, |_| {
            calls += 1;
            if calls < 3 { bail!("error -600") } else { Ok(()) }
        });
        res.unwrap();
        assert_eq!(calls, 3);

        let mut calls = 0;
        let res = relaunch_with_retry(Path::new("/Applications/Loom.app"), &backoff, |_| {
            calls += 1;
            bail!("error -600")
        });
        assert!(res.is_err());
        assert_eq!(calls, 4, "one try plus one per backoff step");
    }

    fn make_temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("loomctl-update-test-{}-{name}-{nonce}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_fake_bundle(app_path: &Path, bundle_id: &str, version: &str) {
        let contents = app_path.join("Contents");
        fs::create_dir_all(&contents).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{bundle_id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
</dict>
</plist>
"#
        );
        fs::write(contents.join("Info.plist"), plist).unwrap();
    }

    #[test]
    fn version_parsing_and_ordering() {
        assert_eq!(Version::parse("v0.8.0").unwrap(), Version::parse("0.8.0").unwrap());
        assert!(Version::parse("0.7.1").unwrap() < Version::parse("0.8.0").unwrap());
        assert!(Version::parse("0.9.0").unwrap() < Version::parse("0.10.0").unwrap());
        assert!(Version::parse("0.8.0-rc.1").unwrap() < Version::parse("0.8.0").unwrap());
        assert!(Version::parse("0.8.0-rc.2").unwrap() < Version::parse("0.8.0-rc.10").unwrap());
        assert!(Version::parse("0.8.0-alpha.1").unwrap() < Version::parse("0.8.0-beta.1").unwrap());
        assert_eq!(Version::parse("v1.2.3-rc.1").unwrap().to_string(), "1.2.3-rc.1");

        Version::parse("").unwrap_err();
        Version::parse("0.8").unwrap_err();
        Version::parse("0.8.0.1").unwrap_err();
        Version::parse("0.8.x").unwrap_err();
        Version::parse("0.8.0-").unwrap_err();
    }

    #[test]
    fn parse_release_resolves_dmg_and_sha_assets() {
        let payload = json!({
            "tag_name": "v0.9.0",
            "html_url": "https://github.com/derektraini/loom/releases/tag/v0.9.0",
            "body": "Highlights",
            "assets": [
                {
                    "id": 1001,
                    "name": "Loom-0.9.0.dmg",
                    "size": 45_000_000,
                    "url": "https://api.github.com/repos/derektraini/loom/releases/assets/1001"
                },
                {
                    "id": 1002,
                    "name": "Loom-0.9.0.dmg.sha256",
                    "size": 82,
                    "url": "https://api.github.com/repos/derektraini/loom/releases/assets/1002"
                }
            ]
        });
        let rel = parse_release(&payload).unwrap();
        assert_eq!(rel.tag, "v0.9.0");
        assert_eq!(rel.version, Version::parse("0.9.0").unwrap());
        assert_eq!(rel.dmg.id, 1001);
        assert_eq!(rel.dmg.size, 45_000_000);
        assert_eq!(rel.sha_asset.as_ref().unwrap().id, 1002);
        assert_eq!(rel.body_sha256, None);
    }

    #[test]
    fn parse_release_falls_back_to_body_sha_and_errors_on_missing_dmg() {
        let digest = "a".repeat(64);
        let with_body = json!({
            "tag_name": "v0.9.1",
            "body": format!("Checksum:\n`{digest}`  Loom-0.9.1.dmg\n"),
            "assets": [
                {
                    "id": 2001,
                    "name": "Loom-0.9.1.dmg",
                    "size": 1234,
                    "url": "https://api.github.com/repos/derektraini/loom/releases/assets/2001"
                }
            ]
        });
        let rel = parse_release(&with_body).unwrap();
        assert!(rel.sha_asset.is_none());
        assert_eq!(rel.body_sha256.as_deref(), Some(digest.as_str()));

        let missing_dmg = json!({
            "tag_name": "v0.9.1",
            "assets": []
        });
        let err = parse_release(&missing_dmg).unwrap_err().to_string();
        assert!(err.contains("Loom-0.9.1.dmg"), "{err}");
    }

    #[test]
    fn parse_sha256_file_accepts_standard_formats_and_rejects_mismatches() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let upper = hex.to_ascii_uppercase();

        assert_eq!(
            parse_sha256_file(&format!("{hex}  Loom-0.8.0.dmg\n"), "Loom-0.8.0.dmg").unwrap(),
            hex
        );
        assert_eq!(
            parse_sha256_file(&format!("{upper} *Loom-0.8.0.dmg\n"), "Loom-0.8.0.dmg").unwrap(),
            hex
        );
        assert_eq!(parse_sha256_file(&format!("{hex}\n"), "Loom-0.8.0.dmg").unwrap(), hex);

        // Wrong filename inside checksum file must fail.
        let err = parse_sha256_file(&format!("{hex}  Loom-0.7.0.dmg\n"), "Loom-0.8.0.dmg")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Loom-0.7.0.dmg"), "{err}");

        // Invalid hex digest must fail.
        parse_sha256_file("not-a-hash  Loom-0.8.0.dmg\n", "Loom-0.8.0.dmg").unwrap_err();
        parse_sha256_file("   \n", "Loom-0.8.0.dmg").unwrap_err();
    }

    #[test]
    fn stream_and_hash_computes_exact_sha256_and_verify_catches_mismatch() {
        let payload = b"loom-dmg-test-bytes-1234567890";
        let expected = format!("{:x}", Sha256::digest(payload));
        let mut reader = Cursor::new(payload);
        let mut sink = Vec::new();
        let mut progress_calls = Vec::new();

        let (count, actual) = stream_and_hash(&mut reader, &mut sink, payload.len() as u64, |d, t, _| {
            progress_calls.push((d, t));
        })
        .unwrap();

        assert_eq!(count, payload.len() as u64);
        assert_eq!(sink, payload);
        assert_eq!(actual, expected);
        assert_eq!(progress_calls.first(), Some(&(0, payload.len() as u64)));
        assert_eq!(progress_calls.last(), Some(&(payload.len() as u64, payload.len() as u64)));

        let app = Path::new("/Applications/Loom.app");
        verify_sha256(&expected, &actual, "Loom-0.8.0.dmg", app).unwrap();
        let wrong = "0".repeat(64);
        let err = verify_sha256(&wrong, &actual, "Loom-0.8.0.dmg", app).unwrap_err().to_string();
        assert!(err.contains("SHA-256 verification failed"), "{err}");
        assert!(err.contains("was not modified"), "{err}");
    }

    #[test]
    fn format_progress_line_renders_bar_and_speed() {
        let line = format_progress_line(5 * 1024 * 1024, 10 * 1024 * 1024, Duration::from_secs(1));
        assert!(line.contains(" 50%"), "{line}");
        assert!(line.contains("5.0 MiB / 10.0 MiB"), "{line}");
        assert!(line.contains("5.0 MiB/s"), "{line}");

        let unknown = format_progress_line(2048, 0, Duration::from_secs(1));
        assert!(unknown.contains("Downloaded 2.0 KiB"), "{unknown}");
    }

    #[test]
    fn inspect_installed_app_guards_bundle_ids() {
        let dir = make_temp_dir("guard");
        let missing = dir.join("Missing.app");
        assert_eq!(inspect_installed_app(&missing).unwrap(), None);

        let loom = dir.join("Loom.app");
        write_fake_bundle(&loom, EXPECTED_BUNDLE_ID, "0.8.0");
        assert_eq!(
            inspect_installed_app(&loom).unwrap(),
            Some(Version::parse("0.8.0").unwrap())
        );

        let foreign = dir.join("Other.app");
        write_fake_bundle(&foreign, "com.example.other", "1.0.0");
        let err = inspect_installed_app(&foreign).unwrap_err().to_string();
        assert!(err.contains("com.example.other"), "{err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_app_bundle_replaces_existing_and_rolls_back_on_failure() {
        let dir = make_temp_dir("swap");
        let target = dir.join("Loom.app");
        let staging = dir.join(".Loom.app.staging");
        let backup = dir.join(".Loom.app.prev");

        write_fake_bundle(&target, EXPECTED_BUNDLE_ID, "0.7.1");
        write_fake_bundle(&staging, EXPECTED_BUNDLE_ID, "0.8.0");

        swap_app_bundle(&staging, &target, &backup).unwrap();
        assert_eq!(
            inspect_installed_app(&target).unwrap(),
            Some(Version::parse("0.8.0").unwrap())
        );
        assert!(!staging.exists());
        assert!(!backup.exists());

        // Now force swap failure (staging does not exist) and verify rollback restores 0.8.0.
        let missing_staging = dir.join(".Loom.app.staging.missing");
        let err = swap_app_bundle(&missing_staging, &target, &backup)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Restored previous installation"), "{err}");
        assert_eq!(
            inspect_installed_app(&target).unwrap(),
            Some(Version::parse("0.8.0").unwrap())
        );
        assert!(!backup.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_skip_update_bypasses_same_version_when_reverting_from_tot() {
        let v010 = Version::parse("0.10.0").unwrap();
        let v009 = Version::parse("0.9.0").unwrap();

        // Release 0.10.0 -> Release 0.10.0 skips without --force.
        assert!(should_skip_update(&v010, BuildChannel::Release, &v010, UpdatePolicy::DefaultLatest).unwrap());
        // Release 0.10.0 -> Release 0.10.0 proceeds with --force.
        assert!(!should_skip_update(&v010, BuildChannel::Release, &v010, UpdatePolicy::Force).unwrap());
        // ToT 0.10.0 -> Release 0.10.0 bypasses version-equal skip even without --force.
        assert!(!should_skip_update(&v010, BuildChannel::Tot, &v010, UpdatePolicy::DefaultLatest).unwrap());
        // ToT 0.10.0 -> Release 0.10.0 also proceeds with --force.
        assert!(!should_skip_update(&v010, BuildChannel::Tot, &v010, UpdatePolicy::Force).unwrap());
        // Explicit downgrade requires --force.
        should_skip_update(&v010, BuildChannel::Release, &v009, UpdatePolicy::ExplicitVersion).unwrap_err();
        assert!(!should_skip_update(&v010, BuildChannel::Release, &v009, UpdatePolicy::Force).unwrap());
    }
}
