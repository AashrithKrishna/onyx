//! Screenshot of a region or an element, copied to the clipboard. A crosshair layer in the page
//! (`region/pick.js`) lets the person drag a region or click an element; the page's own
//! rectangle is then photographed through WebKit and put on the pasteboard.

use std::cell::RefCell;
use std::rc::Rc;

use onyx_engine::caps::PageZoom;
use serde::Deserialize;

use crate::features::window::Browser;

pub const REGION: &str = "privacy.screenshot_region";
const PICK: &str = include_str!("region/pick.js");

/// The rectangle picked, in the page's viewport pixels.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The rectangle in the web view's own points, for a page zoomed to `zoom`.
pub fn view_rect(r: Rect, zoom: f64) -> (f64, f64, f64, f64) {
    (r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom)
}

thread_local! {
    /// Under the self-test the clipboard is left alone and the picture is kept here.
    static LAST: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

#[allow(dead_code, reason = "read by the self-test")]
pub fn last_png() -> Option<Vec<u8>> {
    LAST.with(|l| l.borrow_mut().take())
}

/// Pixel size of a PNG, from its header.
#[allow(dead_code, reason = "read by the self-test")]
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let head = png.get(..24).filter(|h| h.starts_with(b"\x89PNG\r\n\x1a\n"))?;
    let n = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    Some((n(16), n(20)))
}

pub fn start(b: &Rc<Browser>) {
    let Some(page) = b.shown_page() else { return };
    if !b.current.borrow().as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https" | "file")) {
        return b.toast("Open a web page first.");
    }
    // The rectangle is measured in page pixels, so a pinched page goes back to normal first.
    page.reset_pinch();
    let id = b.id;
    let me = page.clone();
    page.run_async_script(
        PICK,
        Box::new(move |json| {
            let Some(rect) = json.and_then(|j| serde_json::from_str::<Option<Rect>>(&j).ok()).flatten() else { return };
            let Some(b) = crate::features::window::find(id) else { return };
            let wanted = view_rect(rect, me.zoom());
            me.snapshot_rect(
                wanted,
                Box::new(move |png| {
                    let Some(b) = crate::features::window::find(id) else { return };
                    let Some(png) = png else { return b.toast(super::capture::CAPTURE_FAILED) };
                    if crate::features::self_test::instant() {
                        LAST.with(|l| *l.borrow_mut() = Some(png));
                    } else {
                        super::capture::copy_png(&png);
                    }
                    b.toast("Copied the screenshot to the clipboard.");
                }),
            );
            let _ = b;
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rectangle_follows_the_page_zoom() {
        let r = Rect { x: 10.0, y: 20.0, w: 100.0, h: 50.0 };
        assert_eq!(view_rect(r, 1.0), (10.0, 20.0, 100.0, 50.0));
        assert_eq!(view_rect(r, 1.5), (15.0, 30.0, 150.0, 75.0));
    }

    #[test]
    fn a_png_header_gives_its_size() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&200u32.to_be_bytes());
        png.extend_from_slice(&100u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((200, 100)));
        assert_eq!(png_size(b"nope"), None);
    }

    #[test]
    fn the_pick_script_cancels_with_escape_and_resolves_a_rectangle() {
        assert!(PICK.contains("Escape") && PICK.contains("resolve("));
    }
}
