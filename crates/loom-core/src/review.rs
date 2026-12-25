//! Pure Review diff intelligence: explain-first file ordering, Advisor finding location parsing
//! and fix prompts, and deterministic diff comment re-anchoring.

use crate::advisor::{Finding, is_test_path};
use crate::comments::{DiffComment, Side};
use std::borrow::Cow;

/// Explain-first diff ordering tiers, from highest reviewer signal to lowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiffBucket {
    /// Production source files, schemas, and migrations (`*.sql`, `migrations/`).
    Core,
    /// Manifests, docs, and CI/config (`Cargo.toml`, `package.json`, `*.md`, `*.yml`, `*.yaml`, `*.toml`).
    Config,
    /// Test suites (delegated to `advisor::is_test_path`).
    Test,
    /// Test fixtures, snapshots, and golden files.
    Fixture,
    /// Lockfiles, codegen outputs, minified bundles, and vendored/build trees.
    Generated,
}

impl DiffBucket {
    /// True for lower-signal tiers that auto-collapse in `ExplainFirst` when a primary file exists.
    pub fn is_muted(self) -> bool {
        matches!(self, Self::Test | Self::Fixture | Self::Generated)
    }

    /// Quiet tier label shown in `DiffView::header_actions` for muted files.
    pub fn tier_tag(self, path: &str) -> Option<&'static str> {
        match self {
            Self::Core | Self::Config => None,
            Self::Test => Some("Test"),
            Self::Fixture => Some("Fixture"),
            Self::Generated => Some(if is_lockfile(path) { "Lockfile" } else { "Generated" }),
        }
    }
}

/// How files are ordered on the Review page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffOrder {
    #[default]
    ExplainFirst,
    Alphabetical,
}

fn normalize_rel_path(path: &str) -> Cow<'_, str> {
    let trimmed = path.trim();
    let stripped = trimmed
        .strip_prefix("./")
        .unwrap_or(trimmed);
    let stripped = stripped
        .strip_prefix("a/")
        .or_else(|| stripped.strip_prefix("b/"))
        .unwrap_or(stripped);
    if stripped.contains('\\') {
        Cow::Owned(stripped.replace('\\', "/"))
    } else {
        Cow::Borrowed(stripped)
    }
}

fn is_lockfile(path: &str) -> bool {
    let norm = normalize_rel_path(path);
    let name = norm.rsplit('/').next().unwrap_or(norm.as_ref()).to_ascii_lowercase();
    matches!(
        name.as_str(),
        "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "podfile.lock"
            | "package.resolved"
    )
}

/// Classify a repo-relative diff path into its explain-first [`DiffBucket`].
pub fn classify_path(path: &str) -> DiffBucket {
    let norm = normalize_rel_path(path);
    let mut parts = norm.rsplit('/');
    let Some(name_orig) = parts.next().filter(|s| !s.is_empty()) else {
        return DiffBucket::Core;
    };
    let parents: Vec<&str> = parts.collect();
    let name_lower = name_orig.to_ascii_lowercase();
    let ext = name_lower.rsplit_once('.').map(|(_, e)| e);

    // Tier 4: Generated (lockfiles, vendor/dist/build trees, codegen & minified files).
    if is_lockfile(norm.as_ref())
        || parents.iter().any(|seg| matches!(seg.to_ascii_lowercase().as_str(), "vendor" | "dist" | "build"))
        || name_lower.contains(".pb.")
        || name_lower.contains(".generated.")
        || name_lower.contains(".min.")
        || name_lower.ends_with(".g.dart")
    {
        return DiffBucket::Generated;
    }

    // Tier 3: Fixture (fixtures/snapshots/testdata/golden dirs and files).
    if parents
        .iter()
        .any(|seg| matches!(seg.to_ascii_lowercase().as_str(), "fixtures" | "__snapshots__" | "testdata" | "golden"))
        || name_lower.ends_with(".snap")
        || name_lower.contains(".fixture.")
        || name_lower.contains(".golden.")
    {
        return DiffBucket::Fixture;
    }

    // Tier 2: Test (delegated directly to `advisor::is_test_path`).
    if is_test_path(norm.as_ref()) {
        return DiffBucket::Test;
    }

    // Tier 1: Config (manifests, docs, and YAML/TOML config).
    if matches!(name_lower.as_str(), "cargo.toml" | "package.json")
        || matches!(ext, Some("md" | "yml" | "yaml" | "toml"))
    {
        return DiffBucket::Config;
    }

    // Tier 0: Core (production source, SQL schemas, migrations, and everything else).
    DiffBucket::Core
}

/// Sort diff items deterministically according to `order`.
pub fn sort_by_order<T>(items: &mut [T], order: DiffOrder, path_of: impl Fn(&T) -> &str) {
    match order {
        DiffOrder::ExplainFirst => {
            items.sort_by(|a, b| {
                let pa = path_of(a);
                let pb = path_of(b);
                (classify_path(pa), pa).cmp(&(classify_path(pb), pb))
            });
        }
        DiffOrder::Alphabetical => {
            items.sort_by(|a, b| path_of(a).cmp(path_of(b)));
        }
    }
}

/// True when at least one `Core` or `Config` file exists in the diff.
/// Auto-collapsing muted files is disabled when this is false (test-only or lockfile-only diffs).
pub fn has_primary<T>(items: &[T], path_of: impl Fn(&T) -> &str) -> bool {
    items.iter().any(|item| !classify_path(path_of(item)).is_muted())
}

/// Whether `path` should auto-collapse by default under `order` given `has_primary`.
pub fn should_auto_collapse(path: &str, has_primary: bool, order: DiffOrder) -> bool {
    order == DiffOrder::ExplainFirst && has_primary && classify_path(path).is_muted()
}

/// Parse an Advisor `Finding::location` into `(normalized_path, optional_1based_line)`.
///
/// Strips leading `./`, `a/`, `b/` prefixes and accepts `path:line`, `path:start-end` (using
/// `start`), `path:line:col`, or a bare `path`.
pub fn parse_location(raw: &str) -> Option<(String, Option<u32>)> {
    let trimmed = raw.trim().trim_matches('`').trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = normalize_rel_path(trimmed);
    let s = norm.as_ref().trim();
    if s.is_empty() {
        return None;
    }

    if let Some((head, tail)) = s.rsplit_once(':') {
        let start_str = tail.split('-').next().unwrap_or(tail);
        if let Ok(n) = start_str.parse::<u32>() {
            // Handle `path:line:col` where both `line` and `col` are numeric.
            if !tail.contains('-')
                && let Some((path2, line2)) = head.rsplit_once(':')
                && let Ok(ln) = line2.parse::<u32>()
            {
                let path = path2.trim();
                return (!path.is_empty()).then(|| (path.to_owned(), (ln > 0).then_some(ln)));
            }
            let path = head.trim();
            return (!path.is_empty()).then(|| (path.to_owned(), (n > 0).then_some(n)));
        }
    }

    Some((s.to_owned(), None))
}

/// Build a tightly scoped fix prompt for a single Advisor finding.
pub fn advisor_fix_prompt(finding: &Finding) -> String {
    let loc = if finding.location.trim().is_empty() { "(general)" } else { finding.location.trim() };
    let mut out = format!(
        "Fix only this Advisor finding in this worktree:\n\n\
         - Location: {loc}\n\
         - Severity: {}\n\
         - Category: {}\n\
         - Title: {}\n",
        finding.severity.label(),
        finding.category.label(),
        finding.title.trim(),
    );
    let detail = finding.detail.trim();
    if !detail.is_empty() {
        out.push_str(&format!("- Detail: {detail}\n"));
    }
    out.push_str(
        "\nScope: fix only this finding in the worktree and run the relevant tests to verify the fix. Do not merge or push.",
    );
    out
}

/// One visible line in a file's current diff hunks, passed to [`anchor_comment`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffLineProbe<'a> {
    pub side: Side,
    pub line: u32,
    pub text: &'a str,
}

/// Where a saved [`DiffComment`] attaches in the current diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentAnchor {
    Exact { file: usize, side: Side, line: u32 },
    Moved { file: usize, side: Side, line: u32, from_line: u32 },
    Adrift,
}

impl CommentAnchor {
    pub fn placement(self) -> Option<(usize, Side, u32)> {
        match self {
            Self::Exact { file, side, line } | Self::Moved { file, side, line, .. } => Some((file, side, line)),
            Self::Adrift => None,
        }
    }

    pub fn moved_from(self) -> Option<u32> {
        match self {
            Self::Moved { from_line, .. } => Some(from_line),
            Self::Exact { .. } | Self::Adrift => None,
        }
    }
}

/// Re-anchor a saved [`DiffComment`] against the current hunk lines of `file`.
///
/// Matching order:
/// 1. Exact: `c.end_line` exists on `c.side` and either `c.line_text` is blank or its trimmed text
///    matches (checking `c.line` for multi-line ranges since `line_text` captures the first line).
/// 2. Moved: scan same-side lines matching `c.line_text.trim()`, ranked by `(raw_exact_mismatch,
///    |cand - origin|, cand)`, guarded at `<= 15` lines for ambiguous short (`< 4`-char) boilerplate
///    and `<= 40` lines otherwise.
/// 3. Adrift: falls back to the list above the diff.
pub fn anchor_comment(c: &DiffComment, file: usize, lines: &[DiffLineProbe<'_>]) -> CommentAnchor {
    let needle_raw = c.line_text.as_str();
    let needle = needle_raw.trim();

    let end_probe = lines.iter().find(|p| p.side == c.side && p.line == c.end_line);
    if let Some(ep) = end_probe {
        let range_start_matches = c.end_line > c.line
            && lines.iter().any(|p| p.side == c.side && p.line == c.line && p.text.trim() == needle);
        if needle.is_empty() || ep.text.trim() == needle || range_start_matches {
            return CommentAnchor::Exact { file, side: c.side, line: c.end_line };
        }
    }

    if needle.is_empty() {
        return CommentAnchor::Adrift;
    }

    let origin = if c.end_line > c.line { c.line } else { c.end_line };
    let delta = c.end_line.saturating_sub(c.line);
    let candidates: Vec<&DiffLineProbe<'_>> =
        lines.iter().filter(|p| p.side == c.side && p.text.trim() == needle).collect();
    if candidates.is_empty() {
        return CommentAnchor::Adrift;
    }

    let max_dist = if needle.len() < 4 && candidates.len() > 1 { 15 } else { 40 };
    let best = candidates
        .into_iter()
        .filter(|p| p.line.abs_diff(origin) <= max_dist)
        .min_by_key(|p| (u8::from(p.text != needle_raw), p.line.abs_diff(origin), p.line));

    let Some(best) = best else {
        return CommentAnchor::Adrift;
    };

    let target_line = if delta > 0 {
        let shifted = best.line.saturating_add(delta);
        if lines.iter().any(|p| p.side == c.side && p.line == shifted) {
            shifted
        } else {
            best.line
        }
    } else {
        best.line
    };

    if target_line == c.end_line {
        CommentAnchor::Exact { file, side: c.side, line: target_line }
    } else {
        CommentAnchor::Moved { file, side: c.side, line: target_line, from_line: c.end_line }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advisor::{Category, Severity};
    use crate::comments::CommentState;

    fn sample_comment(line: u32, end_line: u32, line_text: &str) -> DiffComment {
        DiffComment {
            id: 1,
            path: "src/cart/total.ts".into(),
            side: Side::New,
            line,
            end_line,
            line_text: line_text.into(),
            text: "Check rounding".into(),
            state: CommentState::Open,
            created: 0,
            sent: None,
        }
    }

    #[test]
    fn classify_path_assigns_all_five_buckets_and_tags() {
        assert_eq!(classify_path("src/cart/total.ts"), DiffBucket::Core);
        assert_eq!(classify_path("migrations/001_init.sql"), DiffBucket::Core);
        assert_eq!(classify_path("schema.sql"), DiffBucket::Core);
        assert_eq!(classify_path("src/cart/total.ts").tier_tag("src/cart/total.ts"), None);

        assert_eq!(classify_path("Cargo.toml"), DiffBucket::Config);
        assert_eq!(classify_path("package.json"), DiffBucket::Config);
        assert_eq!(classify_path("README.md"), DiffBucket::Config);
        assert_eq!(classify_path(".github/workflows/ci.yml"), DiffBucket::Config);
        assert_eq!(classify_path("config/settings.yaml"), DiffBucket::Config);
        assert_eq!(classify_path("rust-toolchain.toml"), DiffBucket::Config);
        assert_eq!(classify_path("Cargo.toml").tier_tag("Cargo.toml"), None);

        assert_eq!(classify_path("src/cart/total.test.ts"), DiffBucket::Test);
        assert_eq!(classify_path("tests/checkout_test.py"), DiffBucket::Test);
        assert_eq!(classify_path("src/cart/total.test.ts").tier_tag("src/cart/total.test.ts"), Some("Test"));

        assert_eq!(classify_path("tests/fixtures/cart.json"), DiffBucket::Fixture);
        assert_eq!(classify_path("src/__snapshots__/total.test.ts.snap"), DiffBucket::Fixture);
        assert_eq!(classify_path("testdata/input.txt"), DiffBucket::Fixture);
        assert_eq!(classify_path("golden/out.golden.txt"), DiffBucket::Fixture);
        assert_eq!(classify_path("foo.fixture.json"), DiffBucket::Fixture);
        assert_eq!(classify_path("foo.fixture.json").tier_tag("foo.fixture.json"), Some("Fixture"));

        assert_eq!(classify_path("Cargo.lock"), DiffBucket::Generated);
        assert_eq!(classify_path("package-lock.json"), DiffBucket::Generated);
        assert_eq!(classify_path("pnpm-lock.yaml"), DiffBucket::Generated);
        assert_eq!(classify_path("yarn.lock"), DiffBucket::Generated);
        assert_eq!(classify_path("Podfile.lock"), DiffBucket::Generated);
        assert_eq!(classify_path("Package.resolved"), DiffBucket::Generated);
        assert_eq!(classify_path("Cargo.lock").tier_tag("Cargo.lock"), Some("Lockfile"));
        assert_eq!(classify_path("proto/api.pb.go"), DiffBucket::Generated);
        assert_eq!(classify_path("src/schema.generated.ts"), DiffBucket::Generated);
        assert_eq!(classify_path("lib/model.g.dart"), DiffBucket::Generated);
        assert_eq!(classify_path("static/app.min.js"), DiffBucket::Generated);
        assert_eq!(classify_path("vendor/dep/lib.rs"), DiffBucket::Generated);
        assert_eq!(classify_path("dist/bundle.js"), DiffBucket::Generated);
        assert_eq!(classify_path("build/out.js"), DiffBucket::Generated);
        assert_eq!(classify_path("proto/api.pb.go").tier_tag("proto/api.pb.go"), Some("Generated"));
    }

    #[test]
    fn explain_first_sorting_and_test_only_non_collapse() {
        let mut files = vec![
            "Cargo.lock",
            "src/cart/total.test.ts",
            "README.md",
            "src/cart/total.ts",
            "tests/fixtures/cart.json",
            "src/api/checkout.ts",
        ];
        sort_by_order(&mut files, DiffOrder::ExplainFirst, |s| s);
        assert_eq!(
            files,
            vec![
                "src/api/checkout.ts",
                "src/cart/total.ts",
                "README.md",
                "src/cart/total.test.ts",
                "tests/fixtures/cart.json",
                "Cargo.lock",
            ]
        );
        let primary = has_primary(&files, |s| s);
        assert!(primary);
        assert!(!should_auto_collapse("src/cart/total.ts", primary, DiffOrder::ExplainFirst));
        assert!(!should_auto_collapse("README.md", primary, DiffOrder::ExplainFirst));
        assert!(should_auto_collapse("src/cart/total.test.ts", primary, DiffOrder::ExplainFirst));
        assert!(should_auto_collapse("Cargo.lock", primary, DiffOrder::ExplainFirst));
        assert!(!should_auto_collapse("Cargo.lock", primary, DiffOrder::Alphabetical));

        sort_by_order(&mut files, DiffOrder::Alphabetical, |s| s);
        assert_eq!(
            files,
            vec![
                "Cargo.lock",
                "README.md",
                "src/api/checkout.ts",
                "src/cart/total.test.ts",
                "src/cart/total.ts",
                "tests/fixtures/cart.json",
            ]
        );

        let test_only = ["src/cart/total.test.ts", "tests/fixtures/cart.json"];
        assert!(!has_primary(&test_only, |s| s));
        assert!(!should_auto_collapse("src/cart/total.test.ts", false, DiffOrder::ExplainFirst));

        let lockfile_only = ["Cargo.lock"];
        assert!(!has_primary(&lockfile_only, |s| s));
        assert!(!should_auto_collapse("Cargo.lock", false, DiffOrder::ExplainFirst));
    }

    #[test]
    fn parse_location_handles_prefixes_ranges_and_bare_paths() {
        assert_eq!(parse_location(""), None);
        assert_eq!(parse_location("   "), None);
        assert_eq!(parse_location(":42"), None);
        assert_eq!(parse_location("src/cart/total.ts:42"), Some(("src/cart/total.ts".into(), Some(42))));
        assert_eq!(parse_location("./src/cart/total.ts:42-50"), Some(("src/cart/total.ts".into(), Some(42))));
        assert_eq!(parse_location("a/src/cart/total.ts:12"), Some(("src/cart/total.ts".into(), Some(12))));
        assert_eq!(parse_location("b/src/cart/total.ts:12:4"), Some(("src/cart/total.ts".into(), Some(12))));
        assert_eq!(parse_location("src/cart/total.ts"), Some(("src/cart/total.ts".into(), None)));
        assert_eq!(parse_location("src/cart/total.ts:0"), Some(("src/cart/total.ts".into(), None)));
    }

    #[test]
    fn advisor_fix_prompt_names_finding_fields_and_scope() {
        let f = Finding {
            severity: Severity::Major,
            category: Category::UnprovedSafeguard,
            location: "src/cart/total.ts:42".into(),
            title: "Rounding overflow on multi-currency discounts".into(),
            detail: "Percent discount multiplies float before cent conversion.".into(),
            escalate: true,
            safeguard: None,
            check_id: Some(1),
        };
        let prompt = advisor_fix_prompt(&f);
        assert!(prompt.contains("src/cart/total.ts:42"));
        assert!(prompt.contains("Major"));
        assert!(prompt.contains("unproved safeguard"));
        assert!(prompt.contains("Rounding overflow on multi-currency discounts"));
        assert!(prompt.contains("Percent discount multiplies float before cent conversion."));
        assert!(prompt.contains("Do not merge or push"));
    }

    #[test]
    fn anchor_comment_handles_exact_moved_boilerplate_guard_and_adrift() {
        let lines = vec![
            DiffLineProbe { side: Side::New, line: 10, text: "  const tax = subtotal * rate;" },
            DiffLineProbe { side: Side::New, line: 15, text: "  const cents = Math.round((tax + Number.EPSILON) * 100);" },
            DiffLineProbe { side: Side::New, line: 18, text: "  return subtotal + cents / 100;" },
            DiffLineProbe { side: Side::New, line: 19, text: "}" },
            DiffLineProbe { side: Side::New, line: 45, text: "}" },
            DiffLineProbe { side: Side::New, line: 70, text: "  const cents = Math.round((tax + Number.EPSILON) * 100);" },
        ];

        // Exact match with matching text.
        let exact = sample_comment(15, 15, "  const cents = Math.round((tax + Number.EPSILON) * 100);");
        assert_eq!(anchor_comment(&exact, 0, &lines), CommentAnchor::Exact { file: 0, side: Side::New, line: 15 });

        // Exact match with empty line_text when line still exists.
        let empty_text = sample_comment(15, 15, "");
        assert_eq!(anchor_comment(&empty_text, 0, &lines), CommentAnchor::Exact { file: 0, side: Side::New, line: 15 });

        // Multi-line range comment whose `line_text` matches `c.line` while `c.end_line` exists.
        let range = sample_comment(15, 18, "  const cents = Math.round((tax + Number.EPSILON) * 100);");
        assert_eq!(anchor_comment(&range, 0, &lines), CommentAnchor::Exact { file: 0, side: Side::New, line: 18 });

        // Moved: commented at line 12, line moved to line 15 (dist 3 <= 40).
        let moved = sample_comment(12, 12, "  const cents = Math.round((tax + Number.EPSILON) * 100);");
        assert_eq!(
            anchor_comment(&moved, 0, &lines),
            CommentAnchor::Moved { file: 0, side: Side::New, line: 15, from_line: 12 }
        );

        // Moved prefers raw-exact indentation over trimmed-only match at equal distance.
        let indent_lines = vec![
            DiffLineProbe { side: Side::New, line: 12, text: "    return subtotal;" },
            DiffLineProbe { side: Side::New, line: 18, text: "  return subtotal;" },
        ];
        let indented = sample_comment(15, 15, "  return subtotal;");
        assert_eq!(
            anchor_comment(&indented, 0, &indent_lines),
            CommentAnchor::Moved { file: 0, side: Side::New, line: 18, from_line: 15 }
        );

        // Boilerplate `< 4` chars with multiple candidates: allowed within <= 15 lines, adrift beyond 15.
        let brace_near = sample_comment(25, 25, "}");
        assert_eq!(
            anchor_comment(&brace_near, 0, &lines),
            CommentAnchor::Moved { file: 0, side: Side::New, line: 19, from_line: 25 }
        );
        let brace_far = sample_comment(100, 100, "}");
        assert_eq!(anchor_comment(&brace_far, 0, &lines), CommentAnchor::Adrift);
        let brace_mid_ambiguous = sample_comment(2, 2, "}");
        assert_eq!(
            anchor_comment(&brace_mid_ambiguous, 0, &lines),
            CommentAnchor::Adrift,
            "dist 17 > 15 must go Adrift when multiple `< 4`-char matches exist"
        );

        // Non-boilerplate beyond 40 lines goes Adrift.
        let too_far = sample_comment(200, 200, "  const tax = subtotal * rate;");
        assert_eq!(anchor_comment(&too_far, 0, &lines), CommentAnchor::Adrift);

        // Text gone completely goes Adrift.
        let gone = sample_comment(15, 15, "  return oldFormula(subtotal);");
        assert_eq!(anchor_comment(&gone, 0, &lines), CommentAnchor::Adrift);
    }
}
