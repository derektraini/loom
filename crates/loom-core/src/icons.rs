//! Project icons: the small built-in set a project can choose from in Settings, by id.
//!
//! `Project.icon` holds one of these ids, or nothing. Nothing (and anything not in the set, such
//! as an id from a newer build or a hand-edited `project.json`) means the default: the
//! letter-mark for the project's own name in Loom's indigo. The pictures themselves are drawn by
//! the app (`loom-app/src/icons.rs`) from its own primitives; nothing is loaded or fetched.

/// One built-in icon: its stored id and the name a screen reader says for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub id: &'static str,
    pub name: &'static str,
}

/// The id a project without a choice shows.
pub const DEFAULT: &str = "letter-indigo";

/// The whole set, in picker order: the letter-mark in six colors, then four dither tiles.
pub const ICONS: &[Icon] = &[
    Icon { id: "letter-indigo", name: "Letter-mark, indigo" },
    Icon { id: "letter-teal", name: "Letter-mark, teal" },
    Icon { id: "letter-green", name: "Letter-mark, green" },
    Icon { id: "letter-amber", name: "Letter-mark, amber" },
    Icon { id: "letter-rose", name: "Letter-mark, rose" },
    Icon { id: "letter-slate", name: "Letter-mark, slate" },
    Icon { id: "tile-weave", name: "Dither tile, weave" },
    Icon { id: "tile-twill", name: "Dither tile, twill" },
    Icon { id: "tile-dusk", name: "Dither tile, dusk" },
    Icon { id: "tile-halo", name: "Dither tile, halo" },
];

/// The icon an id stands for; an empty or unknown id falls back to the default.
pub fn resolve(id: &str) -> Icon {
    let id = id.trim();
    ICONS.iter().copied().find(|i| i.id == id).unwrap_or(ICONS[0])
}

/// What the hub stores for a requested id: a known id as is, anything else as empty (the
/// default), so `project.json` never carries an icon the app cannot draw.
pub fn validate(id: &str) -> String {
    let id = id.trim();
    if ICONS.iter().any(|i| i.id == id) { id.to_owned() } else { String::new() }
}

/// The character a letter-mark draws for a project name: its first letter or digit, upper-cased,
/// with the common Latin accents folded (the mark has a picture for A-Z and 0-9 only). `None` (a
/// name that starts with any other script, or has no letter at all) draws Loom's own woven mark.
pub fn initial(name: &str) -> Option<char> {
    let c = name.chars().find(|c| c.is_alphanumeric())?;
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase());
    }
    let folded = match c.to_uppercase().next().unwrap_or(c) {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'Ç' => 'C',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'Ñ' => 'N',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'Ý' => 'Y',
        _ => return None,
    };
    Some(folded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_is_small_unique_and_named_for_a_screen_reader() {
        assert_eq!(ICONS.len(), 10);
        assert_eq!(ICONS.iter().filter(|i| i.id.starts_with("letter-")).count(), 6);
        assert_eq!(ICONS.iter().filter(|i| i.id.starts_with("tile-")).count(), 4);
        let mut ids: Vec<&str> = ICONS.iter().map(|i| i.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ICONS.len(), "ids are unique");
        for i in ICONS {
            assert!(i.name.starts_with("Letter-mark, ") || i.name.starts_with("Dither tile, "), "{}", i.name);
        }
        assert_eq!(ICONS[0].id, DEFAULT, "the default leads the picker");
    }

    #[test]
    fn unknown_and_empty_ids_fall_back_to_the_default() {
        assert_eq!(resolve("").id, DEFAULT);
        assert_eq!(resolve("letter-plaid").id, DEFAULT);
        assert_eq!(resolve("https://example.com/icon.png").id, DEFAULT);
        assert_eq!(resolve("tile-halo").name, "Dither tile, halo");
        assert_eq!(resolve(" letter-teal ").id, "letter-teal");
        assert_eq!(validate("tile-weave"), "tile-weave");
        assert_eq!(validate(" letter-rose\n"), "letter-rose");
        assert_eq!(validate("letter-plaid"), "");
        assert_eq!(validate(""), "");
    }

    #[test]
    fn the_letter_is_the_first_letter_or_digit_of_the_name() {
        assert_eq!(initial("checkout redesign"), Some('C'));
        assert_eq!(initial("  2026 roadmap"), Some('2'));
        assert_eq!(initial("— billing audit"), Some('B'));
        assert_eq!(initial("équipe"), Some('E'), "common accents fold to the letter under them");
        assert_eq!(initial("日本 notes"), None, "another script draws the woven mark, never a wrong letter");
        assert_eq!(initial(""), None);
    }
}
