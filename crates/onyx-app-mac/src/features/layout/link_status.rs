//! The link status bar: a small pill at the page's bottom-left that shows the address of the
//! link under the pointer (`layout.link_status_bar`).

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBox, NSBoxType, NSLineBreakMode, NSTextField, NSTitlePosition,
    NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_engine::PageEvent;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;
use crate::features::window::for_context;

define_class!(
    /// The layer over the page that lets every click through to it.
    // SAFETY: NSView may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPassthroughLayer"]
    pub struct Layer;

    impl Layer {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

struct Pill {
    pill: Retained<NSBox>,
    label: Retained<NSTextField>,
    /// The tab whose link is shown.
    tab: Option<Uuid>,
}

thread_local! {
    static PILLS: RefCell<HashMap<u64, Pill>> = RefCell::default();
}

const H: f64 = 22.0;
const MARGIN: f64 = 8.0;

/// A link address as the bar shows it: the scheme-less `host/path…`, cut in the middle past
/// `max` characters so both ends stay readable.
pub(crate) fn display(url: &str, max: usize) -> String {
    let s = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let s = s.strip_suffix('/').unwrap_or(s);
    let n = s.chars().count();
    if n <= max || max < 8 {
        return s.to_string();
    }
    let keep = max - 1;
    let (head, tail) = (keep * 2 / 3, keep - keep * 2 / 3);
    let a: String = s.chars().take(head).collect();
    let b: String = s.chars().skip(n - tail).collect();
    format!("{a}…{b}")
}

/// An empty view whose contents take no clicks or scrolling.
pub(crate) fn see_through(mtm: MainThreadMarker) -> Retained<Layer> {
    let this = Layer::alloc(mtm);
    // SAFETY: NSView's designated initialiser.
    unsafe { msg_send![this, initWithFrame: NSRect::ZERO] }
}

pub(crate) fn overlay(cx: &AppContext) -> Option<Retained<NSView>> {
    let b = for_context(cx)?;
    let mtm: MainThreadMarker = cx.mtm;
    let layer = see_through(mtm);
    layer.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let pill = NSBox::new(mtm);
    pill.setBoxType(NSBoxType::Custom);
    pill.setTitlePosition(NSTitlePosition::NoTitle);
    pill.setBorderWidth(0.0);
    pill.setCornerRadius(7.0);
    pill.setFillColor(&color(Tone::Glass));
    pill.setHidden(true);
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setFont(Some(&cx.typography.font(Text::Caption, Weight::Regular)));
    label.setTextColor(Some(&color(Tone::Ink)));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    pill.addSubview(&label);
    layer.addSubview(&pill);
    PILLS.with(|p| p.borrow_mut().insert(b.id, Pill { pill, label, tab: None }));
    Some(Retained::into_super(layer))
}

fn enabled(cx: &AppContext) -> bool {
    cx.settings
        .borrow()
        .value_json("layout.link_status_bar")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Shows `link` (or hides the bar) for window `window`.
fn show(window: u64, content_width: f64, link: Option<&str>, tab: Option<Uuid>) {
    PILLS.with(|p| {
        let mut p = p.borrow_mut();
        let Some(p) = p.get_mut(&window) else { return };
        let Some(link) = link else {
            p.pill.setHidden(true);
            p.tab = None;
            return;
        };
        let max = ((content_width * 0.6) / 6.0) as usize;
        p.label.setStringValue(&NSString::from_str(&display(link, max.max(20))));
        p.label.sizeToFit();
        let w = (p.label.frame().size.width + 16.0).min(content_width * 0.6 + 16.0);
        p.pill.setFrame(NSRect::new(NSPoint::new(MARGIN, MARGIN), NSSize::new(w, H)));
        let lh = p.label.frame().size.height;
        p.label.setFrame(NSRect::new(
            NSPoint::new(8.0, (H - lh) / 2.0),
            NSSize::new(w - 16.0, lh),
        ));
        p.pill.setHidden(false);
        p.tab = tab;
    });
}

pub(crate) fn page_event(cx: &AppContext, tab: Uuid, event: &PageEvent) {
    let Some(b) = for_context(cx) else { return };
    match event {
        PageEvent::LinkHover(link) if b.shown() == Some(tab) => {
            let link = link.as_deref().filter(|_| enabled(cx));
            show(b.id, b.content.frame().size.width, link, Some(tab));
        }
        // A new page or leaving the page: the old link is gone.
        PageEvent::LoadStarted | PageEvent::UrlChanged(_) => hide_for(b.id, tab),
        _ => {}
    }
}

fn hide_for(window: u64, tab: Uuid) {
    if PILLS.with(|p| p.borrow().get(&window).is_some_and(|x| x.tab == Some(tab))) {
        show(window, 0.0, None, None);
    }
}

/// The shown tab changed: no link of the old one stays up.
pub(crate) fn hide(window: u64) {
    show(window, 0.0, None, None);
}

/// Test hook: (shown, text) of window `window`'s bar.
pub(crate) fn state(window: u64) -> Option<(bool, String)> {
    PILLS.with(|p| {
        p.borrow()
            .get(&window)
            .map(|x| (!x.pill.isHidden(), x.label.stringValue().to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_links_lose_scheme_and_trailing_slash() {
        assert_eq!(display("https://example.com/", 60), "example.com");
        assert_eq!(display("http://a.test/x?y=1", 60), "a.test/x?y=1");
        assert_eq!(display("mailto:a@b.c", 60), "mailto:a@b.c");
    }

    #[test]
    fn long_links_are_cut_in_the_middle_and_keep_their_ends() {
        let url = format!("https://example.com/{}end", "a".repeat(200));
        let s = display(&url, 40);
        assert_eq!(s.chars().count(), 40);
        assert!(s.starts_with("example.com/") && s.ends_with("end") && s.contains('…'));
    }
}
