//! Full Disk Access, which Safari's files need. The probe opens one file read-only and closes
//! it at once; macOS never shows a prompt for this (it only grants or denies).

use std::io::ErrorKind;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdaState {
    Granted,
    Denied,
    NoSafariData,
}

/// The Full Disk Access pane of System Settings.
pub const PANE_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

pub const GUIDE_STEPS: [&str; 4] = [
    "Open System Settings → Privacy & Security → Full Disk Access.",
    "Turn on Onyx. If it isn't in the list, click + and choose Onyx.",
    "macOS may ask to quit and reopen Onyx. Say yes, and the tour comes back here.",
    "Onyx only reads Safari's bookmarks and history, once, and keeps nothing else.",
];

/// Opens `~/Library/Safari/Bookmarks.plist` for reading and drops the handle.
pub fn probe(home: &Path) -> FdaState {
    match std::fs::File::open(home.join("Library/Safari/Bookmarks.plist")) {
        Ok(_) => FdaState::Granted,
        Err(e) if e.kind() == ErrorKind::NotFound => FdaState::NoSafariData,
        Err(_) => FdaState::Denied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn probe_granted_denied_and_missing() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        assert_eq!(probe(home.path()), FdaState::NoSafariData);
        let safari = home.path().join("Library/Safari");
        std::fs::create_dir_all(&safari).unwrap();
        let file = safari.join("Bookmarks.plist");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(probe(home.path()), FdaState::Granted);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads anything; the check only means something for a normal user.
        if std::fs::File::open(&file).is_err() {
            assert_eq!(probe(home.path()), FdaState::Denied);
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn guide_copy_has_four_steps_and_no_title_case() {
        assert_eq!(GUIDE_STEPS.len(), 4);
        for s in GUIDE_STEPS {
            assert!(s.ends_with('.'));
            // Sentence case: after the first word, capitals only for names and UI labels.
            let allowed = [
                "Open", "System", "Settings", "Privacy", "Security", "Full", "Disk", "Access.",
                "Turn", "Onyx.", "Onyx", "If", "Onyx.", "Say", "Onyx,", "Safari's", "macOS",
            ];
            for w in s.split_whitespace().skip(1) {
                if w.starts_with(|c: char| c.is_uppercase()) {
                    assert!(allowed.contains(&w), "{w} in {s}");
                }
            }
        }
        assert!(PANE_URL.starts_with("x-apple.systempreferences:"));
    }
}
