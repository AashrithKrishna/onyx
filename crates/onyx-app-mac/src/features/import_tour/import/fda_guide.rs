//! The Full Disk Access guide: a sheet with the four steps. "Open System Settings" opens the
//! pane (only when clicked) and then re-checks every 1.5 s, so a grant reads Safari at once.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSWindow, NSWorkspace,
};
use objc2_foundation::{NSString, NSURL};
use onyx_onboarding::fda::{self, FdaState, GUIDE_STEPS, PANE_URL};

use super::{FdaOutcome, ImportUi};

/// How long the re-check keeps going after the pane opens.
const WATCH: Duration = Duration::from_secs(300);
const EVERY: Duration = Duration::from_millis(1500);

pub struct FdaGuide {
    pub window: Retained<NSWindow>,
    pub home: PathBuf,
}

thread_local! {
    /// Bumped by each guide, so only the newest re-check runs.
    static WATCHING: Cell<u64> = const { Cell::new(0) };
}

/// The guide's text: the four steps, numbered.
pub fn guide_text() -> String {
    GUIDE_STEPS
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}", i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

impl ImportUi for FdaGuide {
    fn ask_full_disk_access(&self, done: Box<dyn FnOnce(FdaOutcome)>) {
        let mtm = self.window.mtm();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Let Onyx read Safari"));
        alert.setInformativeText(&NSString::from_str(&guide_text()));
        for title in ["Open System Settings", "Restart Onyx", "Skip Safari"] {
            let b = alert.addButtonWithTitle(&NSString::from_str(title));
            b.setAccessibilityLabel(Some(&NSString::from_str(title)));
        }
        let home = self.home.clone();
        let done = Cell::new(Some(done));
        let handler = RcBlock::new(move |response: isize| {
            let Some(done) = done.take() else { return };
            if response == NSAlertFirstButtonReturn {
                if let Some(url) = NSURL::URLWithString(&NSString::from_str(PANE_URL)) {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                }
                let generation = WATCHING.with(|w| {
                    w.set(w.get() + 1);
                    w.get()
                });
                watch(home.clone(), generation, WATCH.as_millis() as u64, done);
            } else if response == NSAlertSecondButtonReturn {
                done(FdaOutcome::RestartRequested);
            } else {
                done(FdaOutcome::Skipped);
            }
        });
        alert.beginSheetModalForWindow_completionHandler(&self.window, Some(&handler));
    }
}

/// Re-checks access until it is granted or `left_ms` runs out (then Safari is skipped).
fn watch(home: PathBuf, generation: u64, left_ms: u64, done: Box<dyn FnOnce(FdaOutcome)>) {
    if WATCHING.with(Cell::get) != generation {
        return done(FdaOutcome::Skipped);
    }
    if fda::probe(&home) == FdaState::Granted {
        return done(FdaOutcome::Granted);
    }
    if left_ms == 0 {
        return done(FdaOutcome::Skipped);
    }
    let step = EVERY.as_millis() as u64;
    let when = DispatchTime::try_from(EVERY).unwrap_or(DispatchTime::NOW);
    let cell = super::MainOnly::new((home, done));
    let _ = DispatchQueue::main().after(when, move || {
        let (home, done) = cell.take();
        watch(home, generation, left_ms.saturating_sub(step), done)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_text_numbers_the_four_steps() {
        let t = guide_text();
        assert_eq!(t.lines().count(), 4);
        assert!(t.starts_with("1. Open System Settings"));
        assert!(t.lines().nth(3).unwrap().starts_with("4. "));
    }
}
