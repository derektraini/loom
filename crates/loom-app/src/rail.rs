//! The window's horizontal space (R6): how wide each pane is at a given window width, and when
//! the right rail (the Overview pane, where a thread opens) shows by itself.
//!
//! Widths: the thread panel opens wide enough for about 50 characters of body text per line at
//! the standard window and never goes below about 45 by itself. When the window is too narrow
//! for every pane at its chosen width, the coordinator pane yields first, down to its own
//! minimum; then the rail, down to its minimum; then the sidebar, down to its minimum. Only past
//! all three does the coordinator pane go below its minimum (narrower than the app's minimum
//! window, which never happens in practice).
//!
//! The rail: a project with no threads opens with the rail hidden, so the conversation has the
//! width. It opens by itself when the project's first thread is created, unless the user closed
//! it by hand in this session.

use rune_kit::shell::PaneState;

/// The sidebar's default width and range.
pub const SIDEBAR: (f32, f32, f32) = (248.0, 180.0, 420.0);
/// The collapsed icon-only sidebar rail width (8 pt pad + 40 pt tile + 8 pt pad; spine at X = 28 pt).
pub const SIDEBAR_COLLAPSED: f32 = 56.0;
/// The rail's default width and range. 440 points is about 52 characters of thread prose per
/// line; 384 is about 45.
pub const RAIL: (f32, f32, f32) = (440.0, 384.0, 720.0);
/// The narrowest the coordinator pane gets while another pane can still give way.
pub const MAIN_MIN: f32 = 316.0;

pub fn sidebar_pane() -> PaneState {
    PaneState::new(SIDEBAR.0).range(SIDEBAR.1, SIDEBAR.2)
}

pub fn collapsed_sidebar_pane() -> PaneState {
    PaneState::new(SIDEBAR_COLLAPSED).range(SIDEBAR_COLLAPSED, SIDEBAR_COLLAPSED)
}

pub fn rail_pane() -> PaneState {
    PaneState::new(RAIL.0).range(RAIL.1, RAIL.2)
}

/// The widths the sidebar and the rail are drawn at in a window `window` points wide, from their
/// chosen widths (`None` for a pane that is closed). Each returned width is at least that
/// pane's minimum and at most its chosen width.
pub fn fit(window: f32, sidebar: Option<(f32, f32)>, rail: Option<(f32, f32)>) -> (f32, f32) {
    let (mut s, s_min) = sidebar.unwrap_or((0.0, 0.0));
    let (mut r, r_min) = rail.unwrap_or((0.0, 0.0));
    let mut short = MAIN_MIN - (window - s - r);
    if short > 0.0 {
        let give = short.min((r - r_min).max(0.0));
        r -= give;
        short -= give;
    }
    if short > 0.0 {
        let give = short.min((s - s_min).max(0.0));
        s -= give;
    }
    (s.round(), r.round())
}

/// A pane drawn at `width` (clamped into its range) with everything else as chosen.
pub fn drawn(p: &PaneState, width: f32) -> PaneState {
    let mut d = *p;
    d.set_width(width);
    d
}

/// What the app remembers about the rail between events in this session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RailMemory {
    /// The rail is closed because the project in view has no threads, not because the user
    /// closed it: it comes back when a project with threads is in view.
    pub auto_hidden: bool,
    /// The user closed the rail by hand (the toolbar toggle, Cmd+Option+I) in this session and
    /// has not opened it since: a first thread does not open it.
    pub closed_by_hand: bool,
    /// The project whose opening has been fitted (the empty-project rule runs once per entry).
    fitted: Option<u64>,
}

impl RailMemory {
    /// The user toggled the rail by hand.
    pub fn toggled(&mut self, pane: &mut PaneState) {
        pane.toggle();
        self.auto_hidden = false;
        self.closed_by_hand = !pane.is_open();
    }

    /// A project came into view whose thread list is known (`entry` names that entry, so the
    /// rule runs once each time a project is entered): with no threads the rail hides; with
    /// threads a rail this rule hid comes back.
    pub fn entered(&mut self, pane: &mut PaneState, entry: u64, has_threads: bool) {
        if self.fitted == Some(entry) {
            return;
        }
        self.fitted = Some(entry);
        if !has_threads {
            if pane.is_open() {
                pane.set_open(false);
                self.auto_hidden = true;
            }
        } else if self.auto_hidden {
            pane.set_open(true);
            self.auto_hidden = false;
        }
    }

    /// The project in view got its first thread.
    pub fn first_thread(&mut self, pane: &mut PaneState) {
        if !self.closed_by_hand && !pane.is_open() {
            pane.set_open(true);
        }
        self.auto_hidden = false;
    }

    /// Something other than the toggle opened the rail (a notification).
    pub fn opened(&mut self, pane: &mut PaneState) {
        pane.set_open(true);
        self.auto_hidden = false;
        self.closed_by_hand = false;
    }

    /// Whether the rail counts as open in the saved layout: a rail hidden only because the
    /// project is empty is still the user's open rail.
    pub fn saved_open(&self, pane: &PaneState) -> bool {
        pane.is_open() || self.auto_hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Option<(f32, f32)> = Some((SIDEBAR.0, SIDEBAR.1));
    const R: Option<(f32, f32)> = Some((RAIL.0, RAIL.1));

    #[test]
    fn at_the_standard_width_every_pane_keeps_its_width() {
        assert_eq!(fit(1280.0, S, R), (248.0, 440.0));
        const { assert!(1280.0 - 248.0 - 440.0 >= MAIN_MIN) };
    }

    #[test]
    fn the_coordinator_yields_first_then_the_rail_then_the_sidebar() {
        // 1100: the coordinator has 412, above its minimum: nothing yields.
        assert_eq!(fit(1100.0, S, R), (248.0, 440.0));
        // 1000: the coordinator would have 312; the rail gives 4.
        assert_eq!(fit(1000.0, S, R), (248.0, 436.0));
        // 900 (the minimum window): the rail is at its minimum, the sidebar gives the rest.
        let (s, r) = fit(900.0, S, R);
        assert_eq!(r, RAIL.1);
        assert_eq!(900.0 - s - r, MAIN_MIN);
        assert!(s >= SIDEBAR.1);
    }

    #[test]
    fn without_a_rail_or_sidebar_nothing_is_fitted() {
        assert_eq!(fit(900.0, S, None), (248.0, 0.0));
        assert_eq!(fit(900.0, None, R), (0.0, 440.0));
        assert_eq!(fit(600.0, None, R), (0.0, RAIL.1));
    }

    #[test]
    fn an_empty_project_hides_the_rail_and_its_first_thread_brings_it_back() {
        let mut p = rail_pane();
        let mut m = RailMemory::default();
        m.entered(&mut p, 1, false);
        assert!(!p.is_open() && m.auto_hidden && m.saved_open(&p));
        // A later thread-list update for the same entry changes nothing.
        m.toggled(&mut p);
        assert!(p.is_open());
        m.entered(&mut p, 1, false);
        assert!(p.is_open(), "opened by hand: stays open");
        m.toggled(&mut p);
        assert!(m.closed_by_hand);
        m.first_thread(&mut p);
        assert!(!p.is_open(), "closed by hand: the first thread does not open it");

        let mut p = rail_pane();
        let mut m = RailMemory::default();
        m.entered(&mut p, 1, false);
        m.first_thread(&mut p);
        assert!(p.is_open() && !m.auto_hidden);
    }

    #[test]
    fn leaving_an_empty_project_restores_the_rail_it_hid() {
        let mut p = rail_pane();
        let mut m = RailMemory::default();
        m.entered(&mut p, 1, false);
        m.entered(&mut p, 2, true);
        assert!(p.is_open());
        // A rail the user had closed stays closed in both.
        let mut p = rail_pane();
        p.set_open(false);
        let mut m = RailMemory::default();
        m.entered(&mut p, 1, false);
        assert!(!m.auto_hidden && !m.saved_open(&p));
        m.entered(&mut p, 2, true);
        assert!(!p.is_open());
    }
}
