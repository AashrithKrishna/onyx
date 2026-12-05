//! The pure parts of the options this feature applies: what a setting's text means, and the
//! sentences the quit warning uses. No AppKit.

use std::path::{Path, PathBuf};

use url::Url;

/// `session.startup`: what is in front when Onyx starts. Tabs always come back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Restore,
    NewTab,
    Homepage,
}

impl Startup {
    pub fn parse(s: &str) -> Startup {
        match s {
            "new_tab" => Startup::NewTab,
            "homepage" => Startup::Homepage,
            _ => Startup::Restore,
        }
    }
}

/// `general.new_tab_page`: what a new tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewTabPage {
    CommandBar,
    Homepage,
    Blank,
}

impl NewTabPage {
    pub fn parse(s: &str) -> NewTabPage {
        match s {
            "homepage" => NewTabPage::Homepage,
            "blank" => NewTabPage::Blank,
            _ => NewTabPage::CommandBar,
        }
    }
}

/// The homepage as a web address; `None` for empty text or anything that isn't http(s).
/// A bare "example.com" gets `https://`.
pub fn homepage_url(setting: &str) -> Option<Url> {
    let s = setting.trim();
    if s.is_empty() {
        return None;
    }
    let with_scheme = if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    };
    Url::parse(&with_scheme)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

/// `~/Downloads`, else `fallback`. With `ONYX_DATA_DIR` set, `<fallback>/Downloads`: a
/// sandboxed run never touches the real folder.
pub fn default_downloads(fallback: &Path) -> PathBuf {
    let dir = downloads_default(std::env::home_dir(), fallback, crate::data_dir_overridden());
    if crate::data_dir_overridden() {
        let _ = std::fs::create_dir_all(&dir);
    }
    dir
}

fn downloads_default(home: Option<PathBuf>, fallback: &Path, sandboxed: bool) -> PathBuf {
    if sandboxed {
        return fallback.join("Downloads");
    }
    home.map(|h| h.join("Downloads"))
        .unwrap_or_else(|| fallback.to_path_buf())
}

/// The folder downloads go to: `downloads.folder` when it names a folder that exists, else
/// the default. A folder that was deleted or unplugged never loses a download.
pub fn downloads_folder(setting: &str, fallback: &Path) -> PathBuf {
    let chosen = Path::new(setting.trim());
    if !setting.trim().is_empty() && chosen.is_absolute() && chosen.is_dir() {
        chosen.to_path_buf()
    } else {
        default_downloads(fallback)
    }
}

/// Whether the quit Apple Event's reason (`kAEQuitReason`, attribute `'why?'`) says macOS is
/// logging out, restarting or shutting down, which Onyx must never hold up with a question:
/// `kAEShutDown`, `kAERestart`, `kAEReallyLogOut`, `kAELogOut`, `kAEShowRestartDialog` and
/// `kAEShowShutdownDialog`.
pub fn is_system_quit_reason(code: u32) -> bool {
    const fn four(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }
    [b"shut", b"rest", b"rlgo", b"logo", b"rrst", b"rsdn"]
        .iter()
        .any(|c| four(c) == code)
}

/// The sentence the quit warning shows, or `None` when quitting needs no warning: more than one
/// window, or more tabs with a live page than `limit`.
pub fn quit_warning(windows: usize, loaded_tabs: usize, limit: usize) -> Option<String> {
    let many_windows = windows > 1;
    let many_tabs = loaded_tabs > limit;
    let plural = |n: usize, one: &str| {
        if n == 1 {
            format!("{n} {one}")
        } else {
            format!("{n} {one}s")
        }
    };
    match (many_windows, many_tabs) {
        (false, false) => None,
        (true, false) => Some(format!("You have {} open.", plural(windows, "window"))),
        (false, true) => Some(format!(
            "You have {} loaded.",
            plural(loaded_tabs, "tab")
        )),
        (true, true) => Some(format!(
            "You have {} open, with {} loaded.",
            plural(windows, "window"),
            plural(loaded_tabs, "tab")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_and_new_tab_values_parse_with_safe_defaults() {
        assert_eq!(Startup::parse("restore"), Startup::Restore);
        assert_eq!(Startup::parse("new_tab"), Startup::NewTab);
        assert_eq!(Startup::parse("homepage"), Startup::Homepage);
        assert_eq!(Startup::parse("favoritesAndSpace"), Startup::Restore);
        assert_eq!(NewTabPage::parse("command_bar"), NewTabPage::CommandBar);
        assert_eq!(NewTabPage::parse("homepage"), NewTabPage::Homepage);
        assert_eq!(NewTabPage::parse("blank"), NewTabPage::Blank);
        assert_eq!(NewTabPage::parse("junk"), NewTabPage::CommandBar);
    }

    #[test]
    fn homepage_accepts_web_addresses_only() {
        assert_eq!(
            homepage_url("https://example.com/a").unwrap().as_str(),
            "https://example.com/a"
        );
        assert_eq!(
            homepage_url(" example.com ").unwrap().as_str(),
            "https://example.com/"
        );
        for bad in ["", "   ", "javascript:alert(1)", "file:///etc/passwd", "ftp://x.test"] {
            assert!(homepage_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_sandboxed_run_never_defaults_to_the_real_downloads() {
        let (home, data) = (Some(PathBuf::from("/Users/x")), Path::new("/tmp/o"));
        assert_eq!(downloads_default(home.clone(), data, false), PathBuf::from("/Users/x/Downloads"));
        assert_eq!(downloads_default(home, data, true), PathBuf::from("/tmp/o/Downloads"));
    }

    #[test]
    fn downloads_folder_uses_an_existing_folder_else_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = Path::new("/nonexistent-fallback");
        let chosen = dir.path().to_string_lossy().to_string();
        assert_eq!(downloads_folder(&chosen, fallback), dir.path());
        let gone = dir.path().join("gone").to_string_lossy().to_string();
        assert_eq!(downloads_folder(&gone, fallback), default_downloads(fallback));
        assert_eq!(downloads_folder("", fallback), default_downloads(fallback));
        assert_eq!(downloads_folder("relative", fallback), default_downloads(fallback));
    }

    #[test]
    fn logout_restart_and_shutdown_are_system_quits() {
        for c in [b"shut", b"rest", b"rlgo", b"logo", b"rrst", b"rsdn"] {
            assert!(is_system_quit_reason(u32::from_be_bytes(*c)));
        }
        // An ordinary quit has no reason at all (0) or an unrelated one.
        assert!(!is_system_quit_reason(0));
        assert!(!is_system_quit_reason(u32::from_be_bytes(*b"quit")));
    }

    #[test]
    fn quit_warning_needs_two_windows_or_more_tabs_than_the_limit() {
        assert_eq!(quit_warning(1, 5, 5), None);
        assert_eq!(
            quit_warning(2, 1, 5).as_deref(),
            Some("You have 2 windows open.")
        );
        assert_eq!(
            quit_warning(1, 6, 5).as_deref(),
            Some("You have 6 tabs loaded.")
        );
        assert_eq!(
            quit_warning(3, 9, 5).as_deref(),
            Some("You have 3 windows open, with 9 tabs loaded.")
        );
        assert_eq!(quit_warning(1, 1, 0).as_deref(), Some("You have 1 tab loaded."));
    }
}
