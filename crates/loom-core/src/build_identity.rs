//! Build channel and provenance metadata stamped into `Loom.app/Contents/Info.plist`, plus the
//! shared swap-result receipt schema written by `loomctl swap` and surfaced by Loom on relaunch.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Installed macOS application path targeted by Local ToT swaps and Release reverts.
pub const DEFAULT_APP_PATH: &str = "/Applications/Loom.app";
/// Relative path under `LOOM_HOME` holding the single pre-swap backup bundle.
pub const BACKUP_REL_PATH: &str = "backups/Loom.app.prev";
/// Receipt file under `LOOM_HOME` written by `loomctl swap` on rollback or swap completion.
pub const SWAP_RESULT_FILE: &str = "tot-swap-result.json";

/// Which build channel produced a `Loom.app` bundle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildChannel {
    /// Official release bundle (or a legacy bundle with no `LOOM_BUILD_CHANNEL` key).
    #[default]
    Release,
    /// Local Tip-of-Tree build produced by `scripts/bundle.sh`.
    Tot,
}

impl BuildChannel {
    pub fn is_tot(self) -> bool {
        matches!(self, Self::Tot)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Release => "Official Release",
            Self::Tot => "Local ToT",
        }
    }
}

/// Build identity parsed from `Contents/Info.plist`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildIdentity {
    pub channel: BuildChannel,
    /// True when `LOOM_BUILD_CHANNEL` was explicitly stamped in `Info.plist` (present on every
    /// build from this feature onward, absent on older official releases that predate `hub.lock`).
    #[serde(default)]
    pub has_channel_key: bool,
    pub version: String,
    pub sha: Option<String>,
    pub branch: Option<String>,
    pub dirty: bool,
    pub bundle_id: Option<String>,
}

impl Default for BuildIdentity {
    fn default() -> Self {
        Self {
            channel: BuildChannel::Release,
            has_channel_key: false,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            sha: None,
            branch: None,
            dirty: false,
            bundle_id: None,
        }
    }
}

impl BuildIdentity {
    /// Parse build identity from an XML `Info.plist`.
    ///
    /// An absent or unrecognized `LOOM_BUILD_CHANNEL` defaults to [`BuildChannel::Release`] so
    /// existing releases stamped before this key existed continue to report as official releases.
    pub fn from_plist(xml: &str) -> Self {
        let raw_channel = plist_string(xml, "LOOM_BUILD_CHANNEL").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let has_channel_key = raw_channel.is_some();
        let channel = match raw_channel.as_deref() {
            Some(c) if c.eq_ignore_ascii_case("tot") => BuildChannel::Tot,
            _ => BuildChannel::Release,
        };
        let version = plist_string(xml, "CFBundleShortVersionString")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
        let sha = plist_string(xml, "LOOM_BUILD_SHA")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let branch = plist_string(xml, "LOOM_BUILD_BRANCH")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let dirty = plist_bool(xml, "LOOM_BUILD_DIRTY").unwrap_or(false);
        let bundle_id = plist_string(xml, "CFBundleIdentifier")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Self { channel, has_channel_key, version, sha, branch, dirty, bundle_id }
    }

    /// True when this bundle is expected to acquire `<home>/hub.lock` on startup.
    ///
    /// Every ToT build and every future release stamped with `LOOM_BUILD_CHANNEL` takes `hub.lock`;
    /// older official releases stamped before `LOOM_BUILD_CHANNEL` existed do not.
    pub fn expects_hub_lock(&self) -> bool {
        self.channel == BuildChannel::Tot || self.has_channel_key
    }

    /// Read build identity from `<app_path>/Contents/Info.plist`.
    pub fn from_app_bundle(app_path: &Path) -> Option<Self> {
        let xml = std::fs::read_to_string(app_path.join("Contents/Info.plist")).ok()?;
        Some(Self::from_plist(&xml))
    }

    /// Inspect the running process's own `.app` bundle, if launched from one.
    pub fn current_app_bundle() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        // <App>.app/Contents/MacOS/<exe>
        let contents = exe.parent()?.parent()?;
        let app = contents.parent()?;
        let is_app = app.extension().and_then(|e| e.to_str()) == Some("app");
        (is_app && contents.join("Info.plist").is_file()).then(|| app.to_path_buf())
    }

    /// Detect the running binary's [`BuildIdentity`] once per process.
    ///
    /// Outside an `.app` bundle (for example `cargo test`), returns a default Release identity
    /// carrying the compiled crate version.
    pub fn detect_current() -> Self {
        static CURRENT: std::sync::OnceLock<BuildIdentity> = std::sync::OnceLock::new();
        CURRENT
            .get_or_init(|| {
                Self::current_app_bundle()
                    .and_then(|app| Self::from_app_bundle(&app))
                    .unwrap_or_default()
            })
            .clone()
    }

    /// Short pill text summarizing this identity (e.g. `Official Release · 0.10.0` or
    /// `Local ToT · 3f8a9c1 · dirty`).
    pub fn pill_text(&self) -> String {
        match self.channel {
            BuildChannel::Release => format!("Official Release · {}", self.version),
            BuildChannel::Tot => {
                let mut parts = vec!["Local ToT".to_owned()];
                if let Some(sha) = &self.sha {
                    parts.push(sha.clone());
                } else {
                    parts.push(self.version.clone());
                }
                if self.dirty {
                    parts.push("dirty".to_owned());
                }
                parts.join(" · ")
            }
        }
    }
}

/// Outcome recorded by detached `loomctl swap` in `$LOOM_HOME/tot-swap-result.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwapOutcome {
    /// New bundle was atomically swapped into place and acquired `hub.lock`.
    Swapped,
    /// New bundle failed health check; previous bundle was restored and relaunched.
    RolledBack,
    /// Swap aborted before modifying the installed bundle (or rollback failed).
    Failed,
}

/// Structured receipt written by `loomctl swap` so the relaunched Loom can notify the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapResult {
    pub outcome: SwapOutcome,
    pub message: String,
    pub detail: Option<String>,
    pub target_channel: Option<BuildChannel>,
    pub target_sha: Option<String>,
    pub target_version: Option<String>,
    pub backup_available: bool,
    pub ts: i64,
}

/// Path to the single pre-swap backup bundle under `home`.
pub fn backup_app_path(home: &Path) -> PathBuf {
    home.join("backups").join("Loom.app.prev")
}

/// Path to the swap receipt JSON file under `home`.
pub fn swap_result_path(home: &Path) -> PathBuf {
    home.join(SWAP_RESULT_FILE)
}

/// Persist a swap receipt atomically under `home`.
pub fn write_swap_result(home: &Path, result: &SwapResult) -> Result<()> {
    let path = swap_result_path(home);
    let bytes = serde_json::to_vec_pretty(result).context("serializing tot-swap-result.json")?;
    crate::store::write_atomic(&path, &bytes)
}

/// Read and remove `$LOOM_HOME/tot-swap-result.json` if present, so Loom surfaces it once.
pub fn take_swap_result(home: &Path) -> Option<SwapResult> {
    let path = swap_result_path(home);
    let bytes = std::fs::read(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_slice(&bytes).ok()
}

/// Parse `<string>...</string>` immediately following `<key>name</key>`, unescaping XML entities.
pub fn plist_string(xml: &str, name: &str) -> Option<String> {
    let rest = after_plist_key(xml, name)?;
    let body = rest.strip_prefix("<string>")?;
    let end = body.find("</string>")?;
    Some(
        body[..end]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// Parse a plist boolean (`<true/>`, `<false/>`, or `<string>true|false|1|0</string>`) after
/// `<key>name</key>`.
pub fn plist_bool(xml: &str, name: &str) -> Option<bool> {
    let rest = after_plist_key(xml, name)?;
    if rest.starts_with("<true/>") || rest.starts_with("<true />") {
        return Some(true);
    }
    if rest.starts_with("<false/>") || rest.starts_with("<false />") {
        return Some(false);
    }
    if let Some(s) = plist_string(xml, name) {
        match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => return Some(true),
            "false" | "no" | "0" => return Some(false),
            _ => {}
        }
    }
    None
}

fn after_plist_key<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("<key>{name}</key>");
    let at = xml.find(&needle)? + needle.len();
    Some(xml[at..].trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_channel_defaults_to_release() {
        let xml = r#"<plist><dict>
            <key>CFBundleIdentifier</key><string>dev.loom.app</string>
            <key>CFBundleShortVersionString</key><string>0.10.0</string>
        </dict></plist>"#;
        let id = BuildIdentity::from_plist(xml);
        assert_eq!(id.channel, BuildChannel::Release);
        assert!(!id.has_channel_key);
        assert!(!id.expects_hub_lock());
        assert_eq!(id.version, "0.10.0");
        assert_eq!(id.sha, None);
        assert_eq!(id.branch, None);
        assert!(!id.dirty);
        assert_eq!(id.bundle_id.as_deref(), Some("dev.loom.app"));
        assert_eq!(id.pill_text(), "Official Release · 0.10.0");
    }

    #[test]
    fn parses_tot_identity_with_bool_and_xml_escapes() {
        let xml = r#"<plist><dict>
            <key>CFBundleIdentifier</key><string>dev.loom.app</string>
            <key>CFBundleShortVersionString</key><string>0.10.0</string>
            <key>LOOM_BUILD_CHANNEL</key><string>tot</string>
            <key>LOOM_BUILD_SHA</key><string>3f8a9c1</string>
            <key>LOOM_BUILD_BRANCH</key><string>feat/a&amp;b</string>
            <key>LOOM_BUILD_DIRTY</key><true/>
        </dict></plist>"#;
        let id = BuildIdentity::from_plist(xml);
        assert_eq!(id.channel, BuildChannel::Tot);
        assert!(id.has_channel_key);
        assert!(id.expects_hub_lock());
        assert_eq!(id.sha.as_deref(), Some("3f8a9c1"));
        assert_eq!(id.branch.as_deref(), Some("feat/a&b"));
        assert!(id.dirty);
        assert_eq!(id.pill_text(), "Local ToT · 3f8a9c1 · dirty");
    }

    #[test]
    fn parses_release_channel_and_string_dirty_flag() {
        let xml = r#"<plist><dict>
            <key>CFBundleShortVersionString</key><string>0.10.0</string>
            <key>LOOM_BUILD_CHANNEL</key><string>release</string>
            <key>LOOM_BUILD_SHA</key><string>abcdef1</string>
            <key>LOOM_BUILD_DIRTY</key><string>false</string>
        </dict></plist>"#;
        let id = BuildIdentity::from_plist(xml);
        assert_eq!(id.channel, BuildChannel::Release);
        assert_eq!(id.sha.as_deref(), Some("abcdef1"));
        assert!(!id.dirty);
    }

    #[test]
    fn swap_result_roundtrip_and_take_removes_file() {
        let dir = std::env::temp_dir().join(format!("loom-swap-result-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let res = SwapResult {
            outcome: SwapOutcome::RolledBack,
            message: "New build exited before startup; restored previous Loom.".into(),
            detail: Some("hub.lock not acquired within 15s".into()),
            target_channel: Some(BuildChannel::Tot),
            target_sha: Some("3f8a9c1".into()),
            target_version: Some("0.10.0".into()),
            backup_available: true,
            ts: 1_700_000_000,
        };
        write_swap_result(&dir, &res).unwrap();
        assert!(swap_result_path(&dir).is_file());
        assert_eq!(take_swap_result(&dir), Some(res));
        assert!(!swap_result_path(&dir).exists());
        assert_eq!(take_swap_result(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
