//! Local schedules: five-field cron in local time, evaluated by the hub (the app, or the background
//! runner while Loom is closed when that is turned on; see `crate::background`). A missed
//! window fires once (never a backlog).

use anyhow::{Result, bail};

#[derive(Clone, Debug, PartialEq)]
pub struct Cron {
    minutes: Vec<bool>,
    hours: Vec<bool>,
    dom: Vec<bool>,
    months: Vec<bool>,
    dow: Vec<bool>,
    dom_any: bool,
    dow_any: bool,
}

fn field(spec: &str, lo: u32, hi: u32) -> Result<(Vec<bool>, bool)> {
    let mut set = vec![false; (hi + 1) as usize];
    let any = spec == "*";
    for part in spec.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().map_err(|_| anyhow::anyhow!("bad step in `{part}`"))?),
            None => (part, 1),
        };
        if step == 0 {
            bail!("step cannot be 0 in `{part}`");
        }
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (a.parse()?, b.parse()?)
        } else {
            let v: u32 = range.parse().map_err(|_| anyhow::anyhow!("bad value `{range}`"))?;
            (v, if part.contains('/') { hi } else { v })
        };
        if a < lo || b > hi || a > b {
            bail!("`{part}` is outside {lo}-{hi}");
        }
        let mut v = a;
        while v <= b {
            set[v as usize] = true;
            match v.checked_add(step) {
                Some(next) => v = next,
                None => break,
            }
        }
    }
    Ok((set, any))
}

impl Cron {
    pub fn parse(expr: &str) -> Result<Cron> {
        let f: Vec<&str> = expr.split_whitespace().collect();
        if f.len() != 5 {
            bail!("cron needs five fields (minute hour day-of-month month day-of-week), got {}", f.len());
        }
        let (minutes, _) = field(f[0], 0, 59)?;
        let (hours, _) = field(f[1], 0, 23)?;
        let (dom, dom_any) = field(f[2], 1, 31)?;
        let (months, _) = field(f[3], 1, 12)?;
        // 7 is Sunday too.
        let (mut dow, dow_any) = field(f[4], 0, 7)?;
        if dow[7] {
            dow[0] = true;
        }
        Ok(Cron { minutes, hours, dom, months, dow, dom_any, dow_any })
    }

    fn matches(&self, tm: &libc::tm) -> bool {
        let day = match (self.dom_any, self.dow_any) {
            // Standard cron: when both are restricted, either may match.
            (false, false) => self.dom[tm.tm_mday as usize] || self.dow[tm.tm_wday as usize],
            _ => self.dom[tm.tm_mday as usize] && self.dow[tm.tm_wday as usize],
        };
        self.minutes[tm.tm_min as usize] && self.hours[tm.tm_hour as usize] && self.months[(tm.tm_mon + 1) as usize] && day
    }

    /// The first matching minute strictly after `after` (unix seconds), in local time.
    pub fn next_after(&self, after: i64) -> Option<i64> {
        let mut t = after - after.rem_euclid(60) + 60;
        // Two years of minutes is the worst case for a valid expression (Feb 29).
        for _ in 0..(366 * 2 * 24 * 60) {
            let tm = local(t);
            if !self.months[(tm.tm_mon + 1) as usize] {
                t += 86_400 - (tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60);
                continue;
            }
            if self.matches(&tm) {
                return Some(t);
            }
            t += 60;
        }
        None
    }
}

fn local(t: i64) -> libc::tm {
    // SAFETY: `localtime_r` writes into the zeroed `tm` we own; `t` is a valid time_t.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let tt = t as libc::time_t;
        libc::localtime_r(&tt, &mut tm);
        tm
    }
}

/// Human-readable local time for the Scheduled tab.
pub fn format_local(t: i64) -> String {
    let tm = local(t);
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {} {:02}:{:02}", DAYS[tm.tm_wday as usize % 7], tm.tm_mday, MONTHS[tm.tm_mon as usize % 12], tm.tm_hour, tm.tm_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: i64) -> (i32, i32, i32, i32) {
        let tm = local(t);
        (tm.tm_wday, tm.tm_mday, tm.tm_hour, tm.tm_min)
    }

    #[test]
    fn every_minute_and_steps() {
        let c = Cron::parse("* * * * *").unwrap();
        assert_eq!(c.next_after(120), Some(180));
        assert_eq!(c.next_after(121), Some(180));
        let c = Cron::parse("*/15 * * * *").unwrap();
        let n = c.next_after(1_800_000_000).unwrap();
        assert_eq!(at(n).3 % 15, 0);
        assert!(n > 1_800_000_000 && n - 1_800_000_000 <= 15 * 60);
    }

    #[test]
    fn weekly_monday_nine() {
        let c = Cron::parse("0 9 * * 1").unwrap();
        let n = c.next_after(1_800_000_000).unwrap();
        let (wday, _, hour, min) = at(n);
        assert_eq!((wday, hour, min), (1, 9, 0));
        let n2 = c.next_after(n).unwrap();
        // A week later (give or take a DST hour).
        assert!((n2 - n - 7 * 86_400).abs() <= 3600);
    }

    #[test]
    fn lists_ranges_and_sunday_as_seven() {
        let c = Cron::parse("30 8,18 1-5 * *").unwrap();
        let n = c.next_after(1_800_000_000).unwrap();
        let (_, mday, hour, min) = at(n);
        assert!((1..=5).contains(&mday) && (hour == 8 || hour == 18) && min == 30);
        let sun = Cron::parse("0 0 * * 7").unwrap();
        assert_eq!(at(sun.next_after(1_800_000_000).unwrap()).0, 0);
    }

    #[test]
    fn a_huge_step_does_not_overflow() {
        let c = Cron::parse("1/4294967295 * * * *").unwrap();
        assert!(c.next_after(0).is_some());
    }

    #[test]
    fn bad_expressions_are_rejected() {
        for bad in ["", "* * * *", "61 * * * *", "* 25 * * *", "*/0 * * * *", "a b c d e", "5-1 * * * *"] {
            assert!(Cron::parse(bad).is_err(), "{bad:?} should fail");
        }
    }
}
