//! Moving a live page from one window to another (window sync), and showing a tab as its
//! snapshot while another window holds its page. `Pages::insert` and `Pages::take` do the
//! bookkeeping; this keeps the window's cover, shown mark and page events right around them.

use std::rc::Rc;

use objc2::AnyThread;
use objc2_app_kit::NSImage;
use objc2_foundation::NSData;
use onyx_engine::PageView;
use onyx_engine_webkit::WebKitPage;
use url::Url;
use uuid::Uuid;

use super::{Browser, find};
use crate::features::page_area::SNAPSHOT_PIXELS;
use crate::features::{FEATURES, PageGate};

impl Browser {
    /// Shows the selected tab unless a feature says this window may only show its snapshot
    /// (another window holds the live page). A window with nothing on screen then shows the
    /// snapshot; one that already shows something keeps it until it becomes key.
    pub(crate) fn show_selected_gated(&self, defer: bool) {
        let Some(tab) = self.controller.borrow().selected() else {
            return self.show_selected(defer);
        };
        let gate = PageGate::combine(FEATURES.iter().map(|f| f.page_gate(&self.cx, tab)));
        if gate == PageGate::Allow {
            return self.show_selected(defer);
        }
        if self.shown().is_none() {
            self.show_snapshot(tab);
        }
    }

    /// Covers the page area with `tab`'s last snapshot, if it has one.
    pub(crate) fn show_snapshot(&self, tab: Uuid) {
        let jpeg = self.pages.borrow().cache().snapshot(tab);
        let image =
            jpeg.and_then(|j| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&j)));
        if let Some(image) = image {
            self.cover.set_picture(Some(&image));
            self.cover.setHidden(false);
            self.covering.set(Some(tab));
        }
    }

    /// Takes `tab`'s live page out of this window for another to adopt. A shown page is
    /// snapshotted first and the window shows that snapshot from then on. `None` if the tab
    /// has no page here.
    pub(crate) fn release_page(&self, tab: Uuid) -> Option<Rc<WebKitPage>> {
        let page = self.pages.borrow().get(tab)?;
        let was_shown = self.shown() == Some(tab);
        let me = self.id;
        let cache = self.pages.borrow().cache().clone();
        page.snapshot_jpeg(
            SNAPSHOT_PIXELS,
            Box::new(move |jpeg| {
                let Some(jpeg) = jpeg else { return };
                if let Err(e) = cache.put_snapshot(tab, &jpeg) {
                    eprintln!("onyx: couldn't save a tab snapshot: {e}");
                    return;
                }
                if let Some(b) = find(me)
                    && b.shown().is_none()
                    && b.controller.borrow().selected() == Some(tab)
                {
                    b.show_snapshot(tab);
                }
            }),
        );
        {
            let mut pages = self.pages.borrow_mut();
            if was_shown {
                pages.set_shown(None);
            }
            pages.take(tab)?;
        }
        page.ns_view().removeFromSuperview();
        if was_shown {
            self.show_snapshot(tab);
            self.back.setEnabled(false);
            self.forward.setEnabled(false);
        }
        Some(page)
    }

    /// Takes over a live page from another window. Its events come to this window from now
    /// on. It is shown by the next `show_selected`, which finds it in the page list.
    pub(crate) fn adopt_moved_page(&self, tab: Uuid, page: Rc<WebKitPage>, url: Url) {
        let me = self.id;
        page.set_event_sink(Box::new(move |event| {
            if let Some(b) = find(me) {
                b.handle(tab, event);
            }
        }));
        self.pages.borrow_mut().insert(tab, page, url);
    }

    /// The address a live page of this window is at (for handing it on).
    pub(crate) fn page_url(&self, tab: Uuid) -> Option<Url> {
        let pages = self.pages.borrow();
        pages
            .page_info(tab)
            .and_then(|(url, _)| url)
            .or_else(|| pages.get(tab)?.current_url())
    }
}
