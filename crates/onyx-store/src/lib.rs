//! onyx-store: crash-safe files for the tab tree and device state.
pub mod atomic;
pub mod backups;
pub mod favicons;
pub mod pages;
pub mod tabs;

use std::path::{Path, PathBuf};

/// Where the persisted settings live inside the data directory.
pub fn settings_file(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}
