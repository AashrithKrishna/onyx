//! The tour's web view, laid over the whole window content (title bar, size and Cmd-Q stay).

use std::path::{Path, PathBuf};

use objc2_app_kit::{NSAutoresizingMaskOptions, NSWindow};
use onyx_engine_webkit::local_page::LocalPage;

/// The bundled tour page: `Contents/Resources/welcome` next to the binary, else the source
/// tree's copy (a `cargo run` build).
pub fn welcome_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources/welcome")))
        .filter(|p| p.join("index.html").is_file())
        .unwrap_or_else(|| {
            // Release binaries carry no build-machine path, so the fallback is relative there.
            let manifest = if cfg!(debug_assertions) {
                env!("CARGO_MANIFEST_DIR")
            } else {
                "crates/onyx-app-mac"
            };
            Path::new(manifest).join("resources/welcome")
        })
}

/// Puts the page over `window`'s content and gives it the keyboard.
pub fn attach(page: &LocalPage, window: &NSWindow) {
    let Some(content) = window.contentView() else {
        return;
    };
    let view = page.view();
    view.setFrame(content.bounds());
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview(&view);
    window.makeFirstResponder(Some(&view));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn welcome_page_ships_with_the_source() {
        let dir = welcome_dir();
        for f in ["index.html", "welcome.css", "welcome.js", "onyx.png"] {
            assert!(dir.join(f).is_file(), "{f}");
        }
    }
}
