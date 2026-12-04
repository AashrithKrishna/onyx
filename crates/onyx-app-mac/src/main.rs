//! Onyx for macOS.

mod app;
mod favicons;
mod pages;
mod preview;
mod sidebar;
mod single_instance;
mod window;

use std::path::PathBuf;

use objc2::MainThreadMarker;
use single_instance::Acquire;

fn data_dir() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Library/Application Support/Onyx")
}

fn main() {
    let mtm = MainThreadMarker::new().expect("Onyx must start on the main thread");
    let mode = match single_instance::acquire(&data_dir()) {
        Ok(Acquire::Primary(listener)) => app::Mode::Primary(Some(listener)),
        Ok(Acquire::Secondary(forwarder)) => app::Mode::Secondary(forwarder),
        Err(e) => {
            // Still usable, just without forwarding from later launches.
            eprintln!("onyx: single-instance lock unavailable: {e}");
            app::Mode::Primary(None)
        }
    };
    app::run(mtm, mode);
}
