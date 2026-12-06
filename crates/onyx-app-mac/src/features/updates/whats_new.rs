//! After an update: a "Onyx x.y.z is installed" toast and a tab with that version's release
//! notes. The last version seen is kept in `<data dir>/last-version`.

use std::cell::Cell;
use std::path::Path;

use crate::context::AppContext;

const FILE: &str = "last-version";

thread_local! {
    static EXISTING_USER: Cell<bool> = const { Cell::new(false) };
}

/// Called at install, before the welcome tour can write its state on a fresh install.
pub fn note_existing_user(data_dir: &Path) {
    // The welcome tour's state file only exists once Onyx has been used.
    EXISTING_USER.with(|e| e.set(data_dir.join("onboarding.json").is_file()));
}

/// What to do on this launch.
#[derive(Debug, PartialEq, Eq)]
pub enum Show {
    Nothing,
    /// Updated to the current version: toast and release notes.
    Updated,
}

/// `seen` is the stored version (None: no file). `existing_user` says the data folder was in
/// use before this launch, so a missing file means an update from 1.0.x, not a fresh install.
pub fn decide(seen: Option<&str>, current: &str, existing_user: bool) -> Show {
    match seen {
        Some(v) if v.trim() == current => Show::Nothing,
        Some(_) => Show::Updated,
        None if existing_user => Show::Updated,
        None => Show::Nothing,
    }
}

fn notes_url(version: &str) -> String {
    format!("https://github.com/AashrithKrishna/onyx/releases/tag/v{version}")
}

/// Runs once, when the first main window becomes key.
pub fn after_launch(cx: &AppContext) {
    // Test and bench runs use a scratch data folder: no toast, no tab.
    if crate::data_dir_overridden() {
        return;
    }
    let current = env!("CARGO_PKG_VERSION");
    let dir: &Path = &cx.data_dir;
    let path = dir.join(FILE);
    let seen = std::fs::read_to_string(&path).ok();
    let existing_user = EXISTING_USER.with(Cell::get);
    let show = decide(seen.as_deref(), current, existing_user);
    if let Err(e) = onyx_store::atomic::write(&path, current.as_bytes()) {
        eprintln!("onyx: couldn't record the version: {e}");
    }
    if show == Show::Updated
        && let Some(b) = crate::features::window::normal()
        && let Ok(url) = url::Url::parse(&notes_url(current))
    {
        b.open_tab(url);
        b.toast(&format!("Onyx {current} is installed. Here's what's new."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_after_an_update() {
        assert_eq!(decide(Some("1.1.0"), "1.1.0", true), Show::Nothing);
        assert_eq!(decide(Some("1.1.0\n"), "1.1.0", true), Show::Nothing);
        assert_eq!(decide(Some("1.0.1"), "1.1.0", true), Show::Updated);
        assert_eq!(decide(None, "1.1.0", true), Show::Updated, "from 1.0.x, which kept no file");
        assert_eq!(decide(None, "1.1.0", false), Show::Nothing, "fresh install: the tour shows");
    }

    #[test]
    fn notes_point_at_the_release() {
        assert_eq!(notes_url("1.1.0"), "https://github.com/AashrithKrishna/onyx/releases/tag/v1.1.0");
    }
}
