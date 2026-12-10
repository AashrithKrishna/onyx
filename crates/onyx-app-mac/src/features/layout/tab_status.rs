//! What a tab row shows about its page: a spinner in place of the favicon while the page loads,
//! and a speaker mark (click to mute) while it plays sound or is muted by the user.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility as _, NSButton, NSImage, NSImageView, NSProgressIndicator,
    NSProgressIndicatorStyle, NSControlSize, NSView,
    NSUserInterfaceItemIdentification as _,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_engine::PageEvent;
use uuid::Uuid;

use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

/// An opaque `CGColorRef`, so `-[NSColor CGColor]` type-checks.
#[repr(C)]
struct CgColor {
    _p: [u8; 0],
}
// SAFETY: matches the encoding `{CGColor=}` the runtime reports.
unsafe impl objc2::Encode for CgColor {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct("CGColor", &[]);
}
// SAFETY: as above, a pointer to that struct.
unsafe impl objc2::RefEncode for CgColor {
    const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&<Self as objc2::Encode>::ENCODING);
}

/// What a row shows for its tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowState {
    pub loading: bool,
    /// `Some(muted)` while the tab plays sound or the user muted it.
    pub audio: Option<bool>,
}

thread_local! {
    static STATE: RefCell<HashMap<Uuid, RowState>> = RefCell::default();
    static POLLING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn row(tab: Uuid) -> RowState {
    STATE.with(|s| s.borrow().get(&tab).copied().unwrap_or_default())
}

fn update(tab: Uuid, f: impl FnOnce(&mut RowState)) -> bool {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.entry(tab).or_default();
        let before = *e;
        f(e);
        let changed = *e != before;
        if *e == RowState::default() {
            s.remove(&tab);
        }
        changed
    })
}

/// The tab's page started or stopped loading.
pub(crate) fn page_event(tab: Uuid, event: &PageEvent) {
    let loading = match event {
        PageEvent::LoadStarted => true,
        PageEvent::LoadFinished | PageEvent::LoadFailed { .. } => false,
        _ => return,
    };
    // A page waking behind its picture shows no loading sign: only loads the user started do.
    if loading
        && crate::features::window::windows()
            .iter()
            .any(|b| b.covering.get() == Some(tab))
    {
        return;
    }
    if update(tab, |s| s.loading = loading) {
        crate::features::sidebar::reload_soon();
    }
}

pub(crate) fn tab_closed(tab: Uuid) {
    STATE.with(|s| s.borrow_mut().remove(&tab));
}

/// Test hook: sets what the row shows without a page.
pub(crate) fn test_set(tab: Uuid, loading: bool, audio: Option<bool>) {
    update(tab, |s| {
        s.loading = loading;
        s.audio = audio;
    });
}

/// The audio mark a page earns: playing sound, or muted by the user.
pub(crate) fn audio_mark(playing: bool, muted: bool, user_muted: bool) -> Option<bool> {
    (playing || (muted && user_muted)).then_some(muted)
}

/// Asks every awake page whether it makes sound; redraws the sidebars when a mark changed.
pub(crate) fn poll() {
    let mut changed = false;
    for b in crate::features::window::windows() {
        // A menu or dialog running its own loop may hold the pages: the next poll catches up.
        let Ok(pages) = b.pages.try_borrow() else { continue };
        for tab in pages.ids() {
            let Some(page) = pages.get(tab) else { continue };
            let view = page.web_view();
            let playing = onyx_engine_webkit::private::is_playing_audio(view).unwrap_or(false);
            let muted = crate::features::options::tab_muted(tab, Some(view));
            let user = crate::features::options::remembered_muted(tab);
            let mark = audio_mark(playing, muted, user);
            changed |= update(tab, |s| s.audio = mark);
        }
    }
    if changed {
        crate::features::sidebar::reload_soon();
    }
}

/// Starts the every-1.5-seconds check once for the whole app.
pub(crate) fn start_polling() {
    if POLLING.replace(true) {
        return;
    }
    fn tick() {
        poll();
        let when = dispatch2::DispatchTime::try_from(Duration::from_millis(1500))
            .unwrap_or(dispatch2::DispatchTime::NOW);
        let _ = dispatch2::DispatchQueue::main().after(when, tick);
    }
    tick();
}

/// Adds the spinner and speaker to a row's cell. `target` takes the speaker's `muteTab:`.
pub(crate) fn decorate(
    mtm: MainThreadMarker,
    cell: &NSView,
    id: Uuid,
    image: &NSImageView,
    target: &AnyObject,
    y: f64,
) {
    let st = row(id);
    if st.loading {
        let spin = NSProgressIndicator::new(mtm);
        spin.setStyle(NSProgressIndicatorStyle::Spinning);
        spin.setControlSize(NSControlSize::Small);
        spin.setIndeterminate(true);
        spin.setDisplayedWhenStopped(false);
        spin.setFrame(NSRect::new(NSPoint::new(5.0, y + 1.0), NSSize::new(14.0, 14.0)));
        spin.setAccessibilityLabel(Some(&NSString::from_str("Loading")));
        spin.setIdentifier(Some(&NSString::from_str("tab-loading")));
        // SAFETY: a nil sender is valid.
        unsafe { spin.startAnimation(None) };
        image.setAlphaValue(0.0);
        cell.addSubview(&spin);
    }
    if let Some(muted) = st.audio {
        let name = if muted { "speaker.slash.fill" } else { "speaker.wave.2.fill" };
        let label = if muted { "Unmute tab" } else { "Mute tab" };
        let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            Some(&NSString::from_str(label)),
        );
        // SAFETY: `target` implements `muteTab:`; the sidebar's source lives as long as the rows.
        let b = unsafe {
            match &icon {
                Some(i) => NSButton::buttonWithImage_target_action(i, Some(target), Some(sel!(muteTab:)), mtm),
                None => NSButton::buttonWithTitle_target_action(&NSString::from_str(label), Some(target), Some(sel!(muteTab:)), mtm),
            }
        };
        b.setBordered(false);
        b.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyDown);
        b.setContentTintColor(Some(&color(Tone::Ink)));
        b.setIdentifier(Some(&NSString::from_str(&format!("mute:{id}"))));
        b.setToolTip(Some(&NSString::from_str(label)));
        b.setAccessibilityLabel(Some(&NSString::from_str(label)));
        b.setFrame(NSRect::new(NSPoint::new(11.0, y - 1.0), NSSize::new(13.0, 13.0)));
        b.setWantsLayer(true);
        // A small glass disc under the symbol, so it reads over any favicon.
        let fill = color(Tone::Glass);
        // SAFETY: a layer-backed view's layer is a CALayer; `CGColor` returns a colour the
        // layer copies.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![&*b, layer];
            if let Some(layer) = layer {
                let cg: *const CgColor = msg_send![&*fill, CGColor];
                let () = msg_send![&*layer, setBackgroundColor: cg];
                let () = msg_send![&*layer, setCornerRadius: 6.5f64];
            }
        }
        cell.addSubview(&b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_shows_for_sound_or_a_user_mute_only() {
        assert_eq!(audio_mark(true, false, false), Some(false));
        assert_eq!(audio_mark(true, true, false), Some(true));
        assert_eq!(audio_mark(false, true, true), Some(true));
        assert_eq!(audio_mark(false, true, false), None, "muted by a test harness or site: no mark");
        assert_eq!(audio_mark(false, false, false), None);
    }

    #[test]
    fn state_is_dropped_when_nothing_to_show() {
        let t = Uuid::new_v4();
        test_set(t, true, None);
        assert!(row(t).loading);
        test_set(t, false, None);
        assert_eq!(row(t), RowState::default());
        tab_closed(t);
    }
}
