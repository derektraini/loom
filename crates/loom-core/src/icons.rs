//! Project icons: 32 curated symbols × 10 curated OKLCH identity tints, stored in `Project.icon`
//! as `"glyph-<symbol>:<color>"` (e.g. `"glyph-layers:indigo"`).
//!
//! Legacy `project.json` ids (`"letter-<color>"`, `"tile-<pattern>"`, or empty/unknown) map
//! losslessly to distinct canonical `"glyph-<symbol>:<color>"` ids so existing projects never
//! break or collide. The vector glyphs themselves are drawn by `loom-app/src/icons.rs`.

/// One curated project symbol: its stored id and the name a screen reader says for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub id: &'static str,
    pub name: &'static str,
}

/// One curated OKLCH identity tint: its stored id and accessible name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tint {
    pub id: &'static str,
    pub name: &'static str,
}

/// A resolved project icon: a curated symbol paired with a curated OKLCH identity tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedIcon {
    pub symbol: Symbol,
    pub color: Tint,
}

impl ResolvedIcon {
    /// Canonical stored id (`"glyph-<symbol>:<color>"`).
    pub fn id(self) -> String {
        format!("glyph-{}:{}", self.symbol.id, self.color.id)
    }

    /// Accessible spoken name (`"Layers, Indigo"`).
    pub fn spoken(self) -> String {
        format!("{}, {}", self.symbol.name, self.color.name)
    }
}

/// The default symbol id (`"layers"`).
pub const DEFAULT_SYMBOL: &str = "layers";
/// The default tint id (`"indigo"`).
pub const DEFAULT_COLOR: &str = "indigo";
/// The canonical id a project without a choice shows.
pub const DEFAULT: &str = "glyph-layers:indigo";

/// 32 curated symbols in picker order (8 × 4 grid).
pub const SYMBOLS: &[Symbol] = &[
    // Row 1: Core & Engineering
    Symbol { id: "home", name: "Home" },
    Symbol { id: "terminal", name: "Terminal" },
    Symbol { id: "code", name: "Code" },
    Symbol { id: "cube", name: "Cube" },
    Symbol { id: "layers", name: "Layers" },
    Symbol { id: "globe", name: "Globe" },
    Symbol { id: "bolt", name: "Bolt" },
    Symbol { id: "sparkles", name: "Sparkles" },
    // Row 2: Systems & Structure
    Symbol { id: "rocket", name: "Rocket" },
    Symbol { id: "folder", name: "Folder" },
    Symbol { id: "book", name: "Book" },
    Symbol { id: "shield", name: "Shield" },
    Symbol { id: "database", name: "Database" },
    Symbol { id: "cpu", name: "Chip" },
    Symbol { id: "wrench", name: "Wrench" },
    Symbol { id: "compass", name: "Compass" },
    // Row 3: Planning & Craft
    Symbol { id: "check", name: "Checklist" },
    Symbol { id: "calendar", name: "Calendar" },
    Symbol { id: "mail", name: "Inbox" },
    Symbol { id: "chart", name: "Metrics" },
    Symbol { id: "search", name: "Research" },
    Symbol { id: "pen", name: "Design" },
    Symbol { id: "palette", name: "Palette" },
    Symbol { id: "leaf", name: "Growth" },
    // Row 4: Ops, QA & Personal
    Symbol { id: "flame", name: "Flame" },
    Symbol { id: "bug", name: "QA / Bug" },
    Symbol { id: "branch", name: "Git" },
    Symbol { id: "cloud", name: "Cloud" },
    Symbol { id: "phone", name: "Device" },
    Symbol { id: "music", name: "Audio" },
    Symbol { id: "brief", name: "Work" },
    Symbol { id: "heart", name: "Personal" },
];

/// 10 curated OKLCH identity tints in picker order (2 × 5 swatches).
pub const TINTS: &[Tint] = &[
    Tint { id: "indigo", name: "Indigo" },
    Tint { id: "cobalt", name: "Cobalt" },
    Tint { id: "teal", name: "Teal" },
    Tint { id: "veridian", name: "Veridian" },
    Tint { id: "sage", name: "Sage" },
    Tint { id: "amber", name: "Amber" },
    Tint { id: "coral", name: "Coral" },
    Tint { id: "rose", name: "Rose" },
    Tint { id: "plum", name: "Plum" },
    Tint { id: "slate", name: "Slate" },
];

fn default_symbol() -> Symbol {
    find_symbol(DEFAULT_SYMBOL).unwrap_or(SYMBOLS[0])
}

fn default_tint() -> Tint {
    find_tint(DEFAULT_COLOR).unwrap_or(TINTS[0])
}

/// Look up a curated symbol by id.
pub fn find_symbol(id: &str) -> Option<Symbol> {
    SYMBOLS.iter().copied().find(|s| s.id == id)
}

/// Look up a curated identity tint by id.
pub fn find_tint(id: &str) -> Option<Tint> {
    TINTS.iter().copied().find(|t| t.id == id)
}

/// Format a symbol id and tint id into the canonical `"glyph-<symbol>:<color>"` string,
/// falling back to defaults if either part is unknown.
pub fn format_id(symbol: &str, color: &str) -> String {
    let sym = find_symbol(symbol.trim()).unwrap_or_else(default_symbol);
    let col = find_tint(color.trim()).unwrap_or_else(default_tint);
    ResolvedIcon { symbol: sym, color: col }.id()
}

/// Map a legacy `"letter-<color>"` suffix to its matching curated tint, keeping all 7 distinct.
fn legacy_letter_tint(color: &str) -> Option<Tint> {
    let mapped = match color {
        "indigo" => "indigo",
        "teal" => "teal",
        "green" => "sage",
        "amber" => "amber",
        "rose" => "rose",
        "slate" => "slate",
        "veridian" => "veridian",
        _ => return None,
    };
    find_tint(mapped)
}

/// Map each of the 7 legacy `"tile-<pattern>"` ids to a distinct non-default curated symbol so
/// previously distinct projects remain visually distinguishable after migration and never collide
/// with `"letter-indigo"` (`"glyph-layers:indigo"`).
fn legacy_tile_symbol(name: &str) -> Option<Symbol> {
    let mapped = match name {
        "weave" => "globe",
        "twill" => "branch",
        "dusk" => "sparkles",
        "halo" => "compass",
        "knot" => "cube",
        "spindle" => "bolt",
        "rift" => "code",
        _ => return None,
    };
    find_symbol(mapped)
}

/// Resolve any stored `Project.icon` string (`"glyph-<sym>:<col>"`, legacy `"letter-<color>"`,
/// legacy `"tile-<pattern>"`, or empty/unknown) into a valid [`ResolvedIcon`].
pub fn resolve(id: &str) -> ResolvedIcon {
    let id = id.trim();
    if let Some(rest) = id.strip_prefix("glyph-")
        && let Some((sym, col)) = rest.split_once(':')
    {
        return ResolvedIcon {
            symbol: find_symbol(sym).unwrap_or_else(default_symbol),
            color: find_tint(col).unwrap_or_else(default_tint),
        };
    }
    if let Some(color) = id.strip_prefix("letter-")
        && let Some(tint) = legacy_letter_tint(color)
    {
        return ResolvedIcon { symbol: default_symbol(), color: tint };
    }
    if let Some(tile) = id.strip_prefix("tile-")
        && let Some(symbol) = legacy_tile_symbol(tile)
    {
        return ResolvedIcon { symbol, color: default_tint() };
    }
    ResolvedIcon { symbol: default_symbol(), color: default_tint() }
}

/// What the hub stores for a requested id: a valid `"glyph-<sym>:<col>"` as is, a known legacy
/// `"letter-*"` / `"tile-*"` id normalized to its canonical `"glyph-..."` id, or empty for
/// unknown/invalid input so `project.json` never carries an icon the app cannot draw.
pub fn validate(id: &str) -> String {
    let id = id.trim();
    if let Some(rest) = id.strip_prefix("glyph-")
        && let Some((sym, col)) = rest.split_once(':')
        && find_symbol(sym).is_some()
        && find_tint(col).is_some()
    {
        return format!("glyph-{sym}:{col}");
    }
    if let Some(color) = id.strip_prefix("letter-")
        && let Some(tint) = legacy_letter_tint(color)
    {
        return ResolvedIcon { symbol: default_symbol(), color: tint }.id();
    }
    if let Some(tile) = id.strip_prefix("tile-")
        && let Some(symbol) = legacy_tile_symbol(tile)
    {
        return ResolvedIcon { symbol, color: default_tint() }.id();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_sets_have_exact_counts_and_unique_ids() {
        assert_eq!(SYMBOLS.len(), 32, "8x4 symbol grid");
        assert_eq!(TINTS.len(), 10, "2x5 OKLCH tint swatches");

        let mut sym_ids: Vec<&str> = SYMBOLS.iter().map(|s| s.id).collect();
        sym_ids.sort();
        sym_ids.dedup();
        assert_eq!(sym_ids.len(), 32, "symbol ids are unique");

        let mut tint_ids: Vec<&str> = TINTS.iter().map(|t| t.id).collect();
        tint_ids.sort();
        tint_ids.dedup();
        assert_eq!(tint_ids.len(), 10, "tint ids are unique");

        assert!(find_symbol(DEFAULT_SYMBOL).is_some());
        assert!(find_tint(DEFAULT_COLOR).is_some());
        assert_eq!(resolve("").id(), DEFAULT);
    }

    #[test]
    fn canonical_glyph_ids_round_trip_and_validate() {
        assert_eq!(resolve("glyph-terminal:cobalt").id(), "glyph-terminal:cobalt");
        assert_eq!(resolve("glyph-terminal:cobalt").spoken(), "Terminal, Cobalt");
        assert_eq!(resolve(" glyph-bug:coral ").id(), "glyph-bug:coral");
        assert_eq!(validate("glyph-layers:indigo"), "glyph-layers:indigo");
        assert_eq!(validate(" glyph-sparkles:plum\n"), "glyph-sparkles:plum");
        assert_eq!(validate("glyph-unknown:indigo"), "");
        assert_eq!(validate("glyph-layers:neon"), "");
        assert_eq!(validate(""), "");
        assert_eq!(validate("https://example.com/icon.png"), "");
    }

    #[test]
    fn legacy_letter_and_tile_ids_map_losslessly_and_distinctly() {
        let cases = [
            ("letter-indigo", "glyph-layers:indigo"),
            ("letter-teal", "glyph-layers:teal"),
            ("letter-green", "glyph-layers:sage"),
            ("letter-amber", "glyph-layers:amber"),
            ("letter-rose", "glyph-layers:rose"),
            ("letter-slate", "glyph-layers:slate"),
            ("letter-veridian", "glyph-layers:veridian"),
            ("tile-weave", "glyph-globe:indigo"),
            ("tile-twill", "glyph-branch:indigo"),
            ("tile-dusk", "glyph-sparkles:indigo"),
            ("tile-halo", "glyph-compass:indigo"),
            ("tile-knot", "glyph-cube:indigo"),
            ("tile-spindle", "glyph-bolt:indigo"),
            ("tile-rift", "glyph-code:indigo"),
        ];
        for (legacy, expected) in cases {
            assert_eq!(resolve(legacy).id(), expected, "legacy id {legacy}");
            assert_eq!(validate(legacy), expected, "validate legacy id {legacy}");
        }
        // All 14 legacy ids resolve to 14 distinct canonical ids (unique across both groups).
        let all_set: std::collections::HashSet<String> = cases.iter().map(|(id, _)| resolve(id).id()).collect();
        assert_eq!(all_set.len(), cases.len(), "all 14 legacy letter-* and tile-* ids stay distinct across groups");
        let letter_set: std::collections::HashSet<String> = cases[..7].iter().map(|(l, _)| resolve(l).id()).collect();
        assert_eq!(letter_set.len(), 7, "all 7 legacy letter-* colors stay distinct");
        let tile_set: std::collections::HashSet<String> = cases[7..].iter().map(|(t, _)| resolve(t).id()).collect();
        assert_eq!(tile_set.len(), 7, "all 7 legacy tile-* patterns stay distinct");

        assert_eq!(resolve("letter-plaid").id(), "glyph-layers:indigo");
        assert_eq!(resolve("").id(), "glyph-layers:indigo");
        assert_eq!(validate("letter-plaid"), "");
    }
}
