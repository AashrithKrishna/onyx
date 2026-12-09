//! The app's Dock tile while downloads run: the icon with a thin progress bar over its bottom
//! and the number of running downloads as the badge. Both go when the last one ends.

use std::cell::RefCell;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSImageView, NSProgressIndicator, NSProgressIndicatorStyle, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

struct Tile {
    view: Retained<NSImageView>,
    bar: Retained<NSProgressIndicator>,
    /// What is shown: (running, percent or -1 for unknown).
    shown: (usize, i64),
}

thread_local! {
    static TILE: RefCell<Option<Tile>> = const { RefCell::new(None) };
}

/// The badge text: the number running, nothing at zero.
pub fn badge_text(running: usize) -> Option<String> {
    (running > 0).then(|| running.to_string())
}

/// Brings the Dock tile up to date with the running downloads.
pub fn update() {
    if crate::features::self_test::instant() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let (running, fraction) = super::indicator::combined(&super::store_io::items());
    let tile = NSApplication::sharedApplication(mtm).dockTile();
    TILE.with(|t| {
        let mut t = t.borrow_mut();
        if running == 0 {
            if t.take().is_some() {
                tile.setContentView(None::<&NSView>);
                tile.setBadgeLabel(None);
                tile.display();
            }
            return;
        }
        let shown = (running, fraction.map_or(-1, |f| (f * 100.0).round() as i64));
        let size = tile.size();
        let state = t.get_or_insert_with(|| {
            let icon = NSApplication::sharedApplication(mtm).applicationIconImage();
            let view = match icon {
                Some(i) => NSImageView::imageViewWithImage(&i, mtm),
                None => NSImageView::new(mtm),
            };
            view.setFrame(NSRect::new(NSPoint::ZERO, size));
            let bar = NSProgressIndicator::new(mtm);
            bar.setStyle(NSProgressIndicatorStyle::Bar);
            bar.setMinValue(0.0);
            bar.setMaxValue(100.0);
            bar.setFrame(NSRect::new(
                NSPoint::new(size.width * 0.1, size.height * 0.06),
                NSSize::new(size.width * 0.8, 12.0),
            ));
            view.addSubview(&bar);
            tile.setContentView(Some(&view));
            Tile { view, bar, shown: (0, -2) }
        });
        if state.shown == shown {
            return;
        }
        state.shown = shown;
        match fraction {
            Some(f) => {
                state.bar.setIndeterminate(false);
                state.bar.setDoubleValue(f * 100.0);
            }
            None => {
                state.bar.setIndeterminate(true);
                // SAFETY: starting a bar on the main thread.
                unsafe { state.bar.startAnimation(None) };
            }
        }
        tile.setBadgeLabel(badge_text(running).as_deref().map(NSString::from_str).as_deref());
        let _ = &state.view;
        tile.display();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_badge_counts_running_downloads_and_clears_at_zero() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(3).as_deref(), Some("3"));
    }
}
