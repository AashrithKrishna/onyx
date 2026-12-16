//! The loading cue, as in Safari and Chrome: while the shown page loads, the reload button shows
//! a stop mark (click to stop) and a slim line in the accent fills along the top of the page area
//! with the page's estimated progress. When loading ends the arrow returns and the line fades
//! (with Reduce Motion on, it simply goes).

use objc2::rc::Retained;
use objc2::{MainThreadOnly as _, Message as _, msg_send};
use objc2_app_kit::{
    NSAccessibility as _, NSAnimatablePropertyContainer as _, NSAnimationContext, NSImage,
    NSImageSymbolConfiguration, NSUserInterfaceItemIdentification as _, NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_engine::{PageEvent, PageView as _};

use crate::features::window::{Browser, look, windows};

const LINE_ID: &str = "onyx.progress";
const LINE_H: f64 = 2.0;
const STOP: &str = "Stop loading";
/// What the line shows at the start, so a load that has not reported yet is still seen.
const MIN_PROGRESS: f64 = 0.08;
const TICK_MS: u64 = 100;
const FADE_S: f64 = 0.3;

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(label)),
    )?;
    image.imageWithSymbolConfiguration(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(
            crate::features::sidebar::hover_box::SYMBOL,
            // SAFETY: an immutable extern static.
            unsafe { objc2_app_kit::NSFontWeightRegular },
        ),
    )
}

/// Whether the reload button is a stop button now (for the self-test).
pub(crate) fn stopping(b: &Browser) -> bool {
    b.reload
        .accessibilityLabel()
        .is_some_and(|l| l.to_string() == STOP)
}

/// The progress line's width as a share of the page area and its opacity (for the self-test).
pub(crate) fn line_state(b: &Browser) -> Option<(f64, f64)> {
    let v = b.line()?;
    Some((
        v.frame().size.width / b.content.bounds().size.width,
        v.alphaValue(),
    ))
}

/// Fades `v` to `alpha`; at once with Reduce Motion on.
fn fade(v: &NSView, alpha: f64) {
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let v = v.retain();
    NSAnimationContext::runAnimationGroup(&block2::RcBlock::new(
        move |ctx: std::ptr::NonNull<NSAnimationContext>| {
            // SAFETY: AppKit passes a live context for the group.
            unsafe { ctx.as_ref() }.setDuration(if reduce { 0.0 } else { FADE_S });
            v.animator().setAlphaValue(alpha);
        },
    ));
}

impl Browser {
    fn line(&self) -> Option<Retained<NSView>> {
        self.content
            .subviews()
            .iter()
            .find(|v| v.identifier().is_some_and(|i| i.to_string() == LINE_ID))
    }

    fn loading(&self) -> bool {
        self.shown()
            .is_some_and(|t| crate::features::layout::tab_status::row(t).loading)
    }

    fn place_line(&self, v: &NSView, progress: f64) {
        let b = self.content.bounds();
        let y = if self.content.isFlipped() {
            0.0
        } else {
            b.size.height - LINE_H
        };
        v.setFrame(NSRect::new(
            NSPoint::new(0.0, y),
            NSSize::new(b.size.width * progress, LINE_H),
        ));
    }

    /// Makes the reload button and the progress line match the shown tab's loading state.
    pub(crate) fn sync_reload(&self) {
        let loading = self.loading();
        if loading == stopping(self) {
            return;
        }
        let (name, label) = if loading {
            ("xmark", STOP)
        } else {
            ("arrow.clockwise", "Reload")
        };
        if let Some(image) = symbol(name, label) {
            self.reload.setImage(Some(&image));
        }
        self.reload
            .setAccessibilityLabel(Some(&NSString::from_str(label)));
        if loading {
            let v = self.line().unwrap_or_else(|| {
                let v = NSView::initWithFrame(NSView::alloc(self.cx.mtm), NSRect::ZERO);
                v.setIdentifier(Some(ns_string!("onyx.progress")));
                v.setWantsLayer(true);
                v
            });
            if let Some(layer) = v.layer() {
                layer.setBackgroundColor(Some(&look::accent().CGColor()));
            }
            self.place_line(&v, MIN_PROGRESS);
            // Added again so it sits above a page attached since.
            self.content.addSubview(&v);
            fade(&v, 1.0);
            tick(self.id);
        } else if let Some(v) = self.line() {
            self.place_line(&v, 1.0);
            fade(&v, 0.0);
        }
    }

    /// Stops the shown page's load and puts the arrow back (WebKit reports no event for it).
    pub(crate) fn stop_loading(&self) -> bool {
        let (Some(page), Some(id)) = (self.shown_page(), self.shown()) else {
            return false;
        };
        // SAFETY: -[WKWebView stopLoading] is public API, called on the main thread.
        let _: () = unsafe { msg_send![page.web_view(), stopLoading] };
        self.handle(id, PageEvent::LoadFinished);
        true
    }

    /// The reload button: stops while the page loads, reloads otherwise.
    pub(crate) fn reload_or_stop(&self) {
        if self.loading() {
            self.stop_loading();
        } else if let Some(page) = self.shown_page() {
            if let Some(tab) = self.shown() {
                // A reload right after a wake: the owner was waiting.
                crate::features::impatience::reloaded(&self.cx, tab);
            }
            page.reload();
        }
    }
}

/// Moves the line with the page's `estimatedProgress` until loading ends.
fn tick(id: u64) {
    let Some(b) = windows().into_iter().find(|b| b.id == id) else {
        return;
    };
    if !b.loading() {
        return;
    }
    if let (Some(page), Some(v)) = (b.shown_page(), b.line()) {
        // SAFETY: -[WKWebView estimatedProgress] is public API (a double), main thread.
        let p: f64 = unsafe { msg_send![page.web_view(), estimatedProgress] };
        b.place_line(&v, p.clamp(MIN_PROGRESS, 1.0));
    }
    crate::later(TICK_MS, move || tick(id));
}
