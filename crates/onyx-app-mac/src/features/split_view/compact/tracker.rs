//! When to install the past-the-edge pointer monitor, and coalescing its events (Zen's
//! `ZenMouseTrackerCocoa.mm` pending-evaluation flag). No AppKit here.

use onyx_browser::compact::Output;

/// Installs the global monitor while the pointer is tracked past the window edge, and never
/// while compact mode is off.
#[derive(Default)]
pub(crate) struct MonitorPlan {
    installed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Install,
    Remove,
}

impl MonitorPlan {
    pub(crate) fn feed(&mut self, enabled: bool, out: Output) -> Option<Change> {
        let want = enabled
            && match out {
                Output::Show { tracking_outside } => tracking_outside,
                Output::Hide => false,
                Output::Nothing => self.installed,
            };
        if want == self.installed {
            return None;
        }
        self.installed = want;
        Some(if want { Change::Install } else { Change::Remove })
    }
}

/// One evaluation per burst of monitor events.
#[derive(Default)]
pub(crate) struct Coalescer {
    pending: bool,
}

impl Coalescer {
    /// True when the caller should schedule an evaluation.
    pub(crate) fn request(&mut self) -> bool {
        !std::mem::replace(&mut self.pending, true)
    }

    pub(crate) fn ran(&mut self) {
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: Output = Output::Show {
        tracking_outside: true,
    };
    const IN: Output = Output::Show {
        tracking_outside: false,
    };

    #[test]
    fn monitors_installed_only_while_tracking_outside() {
        let mut p = MonitorPlan::default();
        assert_eq!(p.feed(true, IN), None);
        assert_eq!(p.feed(true, OUT), Some(Change::Install));
        assert_eq!(p.feed(true, Output::Nothing), None);
        assert_eq!(p.feed(true, IN), Some(Change::Remove));
        assert_eq!(p.feed(true, OUT), Some(Change::Install));
        assert_eq!(p.feed(true, Output::Hide), Some(Change::Remove));
        // Compact mode off: never installed, and an installed monitor goes.
        assert_eq!(p.feed(false, OUT), None);
        p.feed(true, OUT);
        assert_eq!(p.feed(false, Output::Nothing), Some(Change::Remove));
    }

    #[test]
    fn coalescer_runs_once_per_burst() {
        let mut c = Coalescer::default();
        assert!(c.request());
        assert!(!c.request());
        assert!(!c.request());
        c.ran();
        assert!(c.request());
    }
}
