//! Counted phrases: the one place a number meets a noun. Every surface that says "2 threads" or
//! "1 file changed" builds the phrase here, so 0, 1, 2 and 100+ all read right everywhere.

/// A count in figures, grouped by thousands past 999: "7", "100", "1,204".
pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The noun alone, singular for exactly one: `noun(2, "thread")` is "threads". Regular plurals
/// only (an "s"); see [`noun_with`] for the rest.
pub fn noun(n: usize, one: &str) -> String {
    if n == 1 { one.to_owned() } else { format!("{one}s") }
}

/// The noun alone with an irregular plural: `noun_with(2, "entry", "entries")`.
pub fn noun_with(n: usize, one: &str, many: &str) -> String {
    if n == 1 { one } else { many }.to_owned()
}

/// The count and its noun: `plural(0, "thread")` is "0 threads", `plural(1, "thread")` "1 thread".
pub fn plural(n: usize, one: &str) -> String {
    format!("{} {}", number(n), noun(n, one))
}

/// [`plural`] with an irregular plural: `plural_with(2, "entry", "entries")` is "2 entries".
pub fn plural_with(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), noun_with(n, one, many))
}

/// A phrase whose first word is a counted noun and whose tail follows it: `phrase(2, "file",
/// "changed")` is "2 files changed".
pub fn phrase(n: usize, one: &str, tail: &str) -> String {
    format!("{} {tail}", plural(n, one))
}

/// A size in bytes in decimal units, as Finder shows them: "650 MB", "4.2 GB", "224 GB".
pub fn size(bytes: u64) -> String {
    let units = [(1e12, "TB"), (1e9, "GB"), (1e6, "MB"), (1e3, "KB")];
    let Some((v, unit)) = units.iter().find(|(scale, _)| bytes as f64 >= *scale).map(|(scale, unit)| (bytes as f64 / scale, *unit)) else { return plural(bytes as usize, "byte") };
    if v < 9.95 { format!("{v:.1} {unit}") } else { format!("{} {unit}", number(v.round() as usize)) }
}

/// Format byte sizes compactly (e.g. `41.8 MiB`).
pub fn format_bytes(bytes: u64) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_right_at_0_1_2_and_100_plus() {
        for (n, want) in [(0, "0 threads"), (1, "1 thread"), (2, "2 threads"), (100, "100 threads"), (1204, "1,204 threads")] {
            assert_eq!(plural(n, "thread"), want);
        }
        for (n, want) in [(0, "0 entries"), (1, "1 entry"), (2, "2 entries"), (100, "100 entries")] {
            assert_eq!(plural_with(n, "entry", "entries"), want);
        }
        for (n, want) in [(0, "0 files changed"), (1, "1 file changed"), (2, "2 files changed"), (100, "100 files changed")] {
            assert_eq!(phrase(n, "file", "changed"), want);
        }
        assert_eq!(number(999), "999");
        assert_eq!(number(1000), "1,000");
        for (b, want) in [(0, "0 bytes"), (1, "1 byte"), (999, "999 bytes"), (650_000_000, "650 MB"), (4_240_000_000, "4.2 GB"), (9_960_000_000, "10 GB"), (241_160_000_000, "241 GB"), (1_200_000_000_000, "1.2 TB")] {
            assert_eq!(size(b), want);
        }
        assert_eq!(number(1_000_000), "1,000,000");
        assert_eq!(noun(1, "commit"), "commit");
        assert_eq!(noun(0, "commit"), "commits");
    }
}
