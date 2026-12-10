//! The page area: which tab's web view is shown, lazy page creation, snapshot covers, the error
//! panel and page events.

pub(crate) mod external;
mod extras;
pub(crate) use extras::{captures_in_flight, when_all};
pub mod pages;
pub mod sheets;

use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{AnyThread, MainThreadOnly, Message};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSImage, NSView, NSWindowOrderingMode};
use objc2_foundation::{NSData, NSString, ns_string};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{WebKitPage, private};
use url::Url;
use uuid::Uuid;

use crate::features::FEATURES;
use crate::features::window::Browser;

/// Whether `view` sits directly in the page area.
fn in_content(view: &NSView, content: &NSView) -> bool {
    // SAFETY: a getter on the main thread; the superview is retained for the comparison.
    unsafe { view.superview() }.is_some_and(|s| std::ptr::eq(&*s, content))
}

/// A web view made ahead of time, at idle, for a profile whose next tab has no page yet.
///
/// Making a web view costs about 30 ms on the main thread, almost all of it the first-use
/// start of its web content process (and a synchronous font query), which is what made the
/// first swipe into a space hitch. A spare has paid that already; the switch adopts it and a
/// new one is made later. Memory: at most two empty pages (the previous and next space's
/// profile), only while that space's selected tab has no page yet, each one idle web content
/// process with no document; none at all once the neighbours' tabs are awake.
pub(crate) struct Spare {
    store: objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore>,
    page: Rc<WebKitPage>,
}

/// The most spares kept at once: one empty web content process each (memory matters more than
/// a reserve for a third place).
const MAX_SPARES: usize = 1;

/// Snapshot width in pixels (spec §3: about 700 px).
pub(crate) const SNAPSHOT_PIXELS: f64 = 480.0;

impl Browser {
    /// The URL a tab opens at: its live page for pinned tabs and favourites, else its own.
    fn tab_url(&self, id: Uuid) -> Url {
        let c = self.controller.borrow();
        let open = c.device().open_pages.get(&id).map(|p| p.url.clone());
        open.or_else(|| c.tree().item(id)?.url().cloned())
            .unwrap_or_else(|| Url::parse("about:blank").expect("valid URL"))
    }

    /// Shows the selected tab: the old page is snapshotted while still on screen, then
    /// hidden; the new one is attached, or made (lazily) if it has no page yet. `defer` makes
    /// the web view on the next runloop turn, so the first frame shows only the snapshot.
    pub(crate) fn show_selected(&self, defer: bool) {
        let selected = self.controller.borrow().selected();
        let previous = self.shown();
        if selected == previous && previous.is_some() {
            return;
        }
        let old = previous.and_then(|id| Some((id, self.pages.borrow().get(id)?)));
        self.pages.borrow_mut().set_shown(selected);
        self.note_selection(previous, selected);
        self.sync_reload();
        if let Some((id, page)) = old {
            self.snapshot_then_detach(id, &page);
        }
        self.notice.setHidden(true);
        self.error.setHidden(true);
        self.cover_off(None);
        let Some(id) = selected else {
            *self.current.borrow_mut() = None;
            self.show_display();
            self.window.setTitle(ns_string!("Onyx"));
            self.back.setEnabled(false);
            self.forward.setEnabled(false);
            return;
        };
        let hosted = FEATURES.iter().find_map(|f| f.page_content(&self.cx, id));
        if let Some(view) = hosted {
            self.host(Some(&view));
            let page = self.pages.borrow().get(id);
            match page {
                Some(page) => self.sync_chrome(id, &page),
                None => *self.current.borrow_mut() = Some(self.tab_url(id)),
            }
            self.show_display();
            self.run_sleeper();
            return;
        }
        self.host(None);
        let existing = self.pages.borrow().get(id);
        match existing {
            Some(page) => {
                self.attach(&page);
                self.sync_chrome(id, &page);
            }
            None => {
                let url = self.tab_url(id);
                *self.current.borrow_mut() = Some(url.clone());
                self.show_display();
                self.back.setEnabled(false);
                self.forward.setEnabled(false);
                self.cover_with_snapshot(id);
                if !defer && crate::features::pager::is_moving() && !self.has_spare_for(id) {
                    // A swipe's switch with no spare web view: the snapshot (or the strip's
                    // stand-in) stays up and the page is made when the swipe has landed and all
                    // is still, never inside the landing frame.
                    self.create_when_quiet(id, url, 80);
                } else if defer {
                    let me = self.id;
                    DispatchQueue::main().exec_async(move || {
                        if let Some(b) = crate::features::window::find(me) {
                            b.create_page(id, url);
                        }
                    });
                } else {
                    self.create_page(id, url);
                }
            }
        }
        self.run_sleeper();
    }

    /// Whether a spare is waiting for tab `id`'s profile.
    fn has_spare_for(&self, id: Uuid) -> bool {
        let store = crate::features::spaces::store_for(self, id);
        self.spares
            .borrow()
            .iter()
            .any(|s| std::ptr::eq(&*s.store, &*store))
    }

    /// [`Browser::create_page`] once the pager has been still for 300 ms (looks again every
    /// 60 ms, `tries` times).
    fn create_when_quiet(&self, id: Uuid, url: Url, tries: u32) {
        let me = self.id;
        crate::later(60, move || {
            let Some(b) = crate::features::window::find(me) else {
                return;
            };
            // The same 300 ms of stillness as the spares: a quick second swipe never meets it.
            if !crate::features::pager::is_quiet_for(std::time::Duration::from_millis(300))
                && tries > 0
            {
                return b.create_when_quiet(id, url, tries - 1);
            }
            b.create_page(id, url);
        });
    }

    /// Makes the tab's web view, restoring its saved history, else loading its URL.
    fn create_page(&self, id: Uuid, url: Url) {
        if self.shown() != Some(id) || self.pages.borrow().get(id).is_some() {
            return;
        }
        let page = self.make_page(id, url);
        self.attach(&page);
    }

    /// Tab `id`'s live page, made through the same path as any tab's (profile store, rule
    /// lists, host, extensions) if it has none. Not attached: the caller places its view.
    pub(crate) fn page_for(&self, id: Uuid) -> Rc<WebKitPage> {
        let existing = self.pages.borrow().get(id);
        existing.unwrap_or_else(|| self.make_page(id, self.tab_url(id)))
    }

    /// Makes a live page that was made outside the page area (Peek's) tab `id`'s page: it
    /// reports to this window and gets the tab's host, with no reload.
    pub(crate) fn adopt_page(&self, id: Uuid, page: Rc<WebKitPage>, url: Url) {
        let me = self.id;
        page.set_event_sink(Box::new(move |event| {
            if let Some(b) = crate::features::window::find(me) {
                b.handle(id, event);
            }
        }));
        page.set_real_popups(true);
        for f in FEATURES {
            f.page_created(&self.cx, id, &page);
        }
        self.pages.borrow_mut().insert(id, page, url);
    }

    /// Asks the features' `page_content` again for the shown tab (a split group changed
    /// without the selection changing) and shows their view or the tab's own page.
    pub(crate) fn refresh_content(&self) {
        let Some(id) = self.shown() else {
            return;
        };
        if let Some(view) = FEATURES.iter().find_map(|f| f.page_content(&self.cx, id)) {
            return self.host(Some(&view));
        }
        if self.hosted.borrow().is_none() {
            return;
        }
        self.host(None);
        let page = self.pages.borrow().get(id);
        match page {
            Some(page) => {
                self.attach(&page);
                self.sync_chrome(id, &page);
            }
            None => self.create_page(id, self.tab_url(id)),
        }
    }

    /// Shows `view` in the page area in place of a single web view (a feature's
    /// `page_content`), or, for `None`, takes the one shown before away.
    fn host(&self, view: Option<&NSView>) {
        let old = self.hosted.borrow_mut().take();
        if let Some(old) = old.filter(|o| view.is_none_or(|v| !std::ptr::eq(&**o, v))) {
            old.removeFromSuperview();
        }
        // The first subview is the page's paper. A hosted split shows the theme between its
        // panes, so the paper goes while one is hosted.
        if let Some(paper) = self.content.subviews().iter().next() {
            paper.setHidden(view.is_some());
        }
        let Some(view) = view else {
            return;
        };
        if !in_content(view, &self.content) {
            view.setFrame(self.content.bounds());
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            self.content.addSubview_positioned_relativeTo(
                view,
                NSWindowOrderingMode::Below,
                Some(&self.cover),
            );
        }
        *self.hosted.borrow_mut() = Some(view.retain());
    }

    /// Makes (one at a time, in their own run-loop turns) the spares the next swipe could
    /// use: for the previous and next space whose selected tab has no page, one per profile.
    pub(crate) fn ensure_spares(&self) {
        if !matches!(self.kind, crate::features::window::WindowKind::Normal) {
            return;
        }
        let wanted = self.spare_stores();
        // Drop spares nobody can use any more (the neighbours changed).
        self.spares
            .borrow_mut()
            .retain(|s| wanted.iter().any(|w| std::ptr::eq(&**w, &*s.store)));
        let Some(store) = wanted.into_iter().find(|w| {
            !self
                .spares
                .borrow()
                .iter()
                .any(|s| std::ptr::eq(&*s.store, &**w))
        }) else {
            return;
        };
        let mtm = self.window.mtm();
        let page = Rc::new(WebKitPage::with_store_configured(mtm, &store, |config| {
            for f in FEATURES {
                f.configure_spare(self, config);
            }
        }));
        if crate::frame_test_mode() {
            page.mute();
        }
        page.warm_up();
        self.spares.borrow_mut().push(Spare { store, page });
        // The other neighbour's, a moment later.
        self.schedule_spares(60);
    }

    /// Asks for [`Browser::ensure_spares`] in `ms`, in a turn of its own.
    pub(crate) fn schedule_spares(&self, ms: u64) {
        let me = self.id;
        crate::later(ms, move || {
            let Some(b) = crate::features::window::find(me) else {
                return;
            };
            // Never while the fingers are down or the strip moves: try again soon.
            // A web view is made on the main thread (tens of milliseconds): only once the
            // pager has been still for 300 ms (the settle is over and a frame has passed), so
            // never within 300 ms of a scroll event. Spares are refilled as soon as that is so.
            if !crate::features::pager::is_quiet_for(std::time::Duration::from_millis(300)) {
                return b.schedule_spares(100);
            }
            b.ensure_spares();
        });
    }

    /// The data stores that want a spare, nearest first: those of the previous and next space
    /// whose selected tab has no page yet (the next swipe's first visit), one spare per store.
    /// At most two spares exist, each an empty web content process (see [`Spare`]).
    fn spare_stores(&self) -> Vec<objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore>> {
        let tabs: Vec<Uuid> = {
            let c = self.controller.borrow();
            let order: Vec<Uuid> = c.tree().ordered_spaces().iter().map(|s| s.id).collect();
            let Some(at) = order.iter().position(|&s| s == c.current_space()) else {
                return Vec::new();
            };
            let selected = &c.device().windows[0].selected_item_by_space;
            [at.checked_sub(1), Some(at + 1)]
                .into_iter()
                .flatten()
                .filter_map(|i| order.get(i))
                .filter_map(|s| selected.get(s).copied())
                .collect()
        };
        let mut stores: Vec<objc2::rc::Retained<objc2_web_kit::WKWebsiteDataStore>> = Vec::new();
        for tab in tabs {
            if self.pages.borrow().get(tab).is_some() {
                continue;
            }
            let store = crate::features::spaces::store_for(self, tab);
            if stores.len() < MAX_SPARES && !stores.iter().any(|s| std::ptr::eq(&**s, &*store)) {
                stores.push(store);
            }
        }
        stores
    }

    /// The web content process ids of the spares waiting (for measuring what they cost).
    pub(crate) fn spare_process_ids(&self) -> Vec<i32> {
        self.spares
            .borrow()
            .iter()
            .filter_map(|s| s.page.web_process_id())
            .collect()
    }

    /// The spare made for `store`, if there is one.
    fn take_spare(&self, store: &objc2_web_kit::WKWebsiteDataStore) -> Option<Rc<WebKitPage>> {
        let mut spares = self.spares.borrow_mut();
        let at = spares.iter().position(|s| std::ptr::eq(&*s.store, store))?;
        Some(spares.remove(at).page)
    }

    fn make_page(&self, id: Uuid, url: Url) -> Rc<WebKitPage> {
        let mtm = self.window.mtm();
        let store = crate::features::spaces::store_for(self, id);
        let started = std::time::Instant::now();
        let spare = self.take_spare(&store);
        let adopted = spare.is_some();
        let page = match spare {
            Some(page) => {
                for f in FEATURES {
                    f.spare_adopted(self, id, &store);
                }
                self.schedule_spares(1000);
                page
            }
            None => Rc::new(WebKitPage::with_store_configured(mtm, &store, |config| {
                for f in FEATURES {
                    f.configure_page(self, id, config);
                }
            })),
        };
        if crate::frame_test_mode() {
            page.mute();
        }
        // A weak link back: the page owns the sink, so holding an Rc would leak.
        let me = self.id;
        page.set_event_sink(Box::new(move |event| {
            if let Some(b) = crate::features::window::find(me) {
                b.handle(id, event);
            }
        }));
        page.set_real_popups(true);
        for f in FEATURES {
            f.page_created(&self.cx, id, &page);
        }
        crate::features::pager::page_made(started.elapsed().as_secs_f64() * 1000.0);
        crate::features::pager::note_piece(
            if adopted {
                "make page: spare adopted"
            } else {
                "make page: no spare, made"
            },
            started.elapsed().as_secs_f64() * 1000.0,
        );
        let state = self.pages.borrow().cache().state(id);
        self.pages
            .borrow_mut()
            .insert(id, page.clone(), url.clone());
        if crate::features::window::persists(self.kind) {
            self.pages.borrow_mut().expect_extras(id);
        }
        let restored = state.is_some_and(|s| page.restore_state(&s));
        if !restored {
            page.load(&url);
        }
        page
    }

    /// Gives the shown page the keyboard (F, K, Space, arrows on YouTube) after an overlay closes
    /// or Esc leaves the address field. A text field being typed in keeps it.
    pub(crate) fn focus_page(&self) {
        let typing = self
            .window
            .firstResponder()
            .is_some_and(|r| r.downcast_ref::<objc2_app_kit::NSText>().is_some());
        if self.hosted.borrow().is_some() || typing {
            return;
        }
        if let Some(page) = self.shown_page() {
            let view = page.ns_view();
            if !self
                .window
                .firstResponder()
                .and_then(|r| r.downcast_ref::<NSView>().map(|v| v.isDescendantOf(&view)))
                .unwrap_or(false)
            {
                self.window.makeFirstResponder(Some(&view));
            }
        }
    }

    fn attach(&self, page: &WebKitPage) {
        let view = page.ns_view();
        view.setHidden(false);
        view.setFrame(self.content.bounds());
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        self.content.addSubview_positioned_relativeTo(
            &view,
            NSWindowOrderingMode::Below,
            Some(&self.cover),
        );
        // Typing in the address field (at launch, after Cmd-T) keeps the focus.
        if self.field.currentEditor().is_none() {
            self.window.makeFirstResponder(Some(&view));
        }
    }

    /// Takes the hidden page's snapshot while its view is still in the window (behind the new
    /// one), then detaches it. A page that never answers is detached after a second anyway.
    fn snapshot_then_detach(&self, id: Uuid, page: &WebKitPage) {
        // Only the newest hide of a tab may detach it: an older one's callback can land after
        // the tab was shown and hidden again.
        let token = {
            let mut hides = self.hides.borrow_mut();
            let t = hides.entry(id).or_default();
            *t += 1;
            *t
        };
        let cache = self.pages.borrow().cache().clone();
        let (me, me2) = (self.id, self.id);
        page.snapshot_jpeg(
            0.0, // full size: this is the picture a sleeping tab wakes up behind
            Box::new(move |jpeg| {
                if let Some(jpeg) = jpeg {
                    std::thread::spawn(move || {
                        if let Err(e) = cache.put_snapshot(id, &jpeg) {
                            eprintln!("onyx: couldn't save a tab snapshot: {e}");
                        }
                    });
                }
                if let Some(b) = crate::features::window::find(me) {
                    b.detach_if_hidden(id, token);
                }
            }),
        );
        let when = DispatchTime::try_from(Duration::from_secs(1)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::features::window::find(me2) {
                b.detach_if_hidden(id, token);
            }
        });
    }

    fn detach_if_hidden(&self, id: Uuid, token: u64) {
        if self.shown() == Some(id) || self.hides.borrow().get(&id) != Some(&token) {
            return;
        }
        if let Some(page) = self.pages.borrow().get(id) {
            let view = page.ns_view();
            // A page inside a feature's hosted view (a split pane) stays where it is.
            if in_content(&view, &self.content) {
                view.removeFromSuperview();
            }
        }
    }

    fn cover_with_snapshot(&self, id: Uuid) {
        let jpeg = self.pages.borrow().cache().snapshot(id);
        let image =
            jpeg.and_then(|j| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&j)));
        if let Some(image) = image {
            self.cover.set_picture(Some(&image));
            self.cover.setHidden(false);
            self.covering.set(Some(id));
        }
    }

    /// Removes the snapshot cover, if it covers `id` (or anything, for `None`).
    pub(crate) fn cover_off(&self, id: Option<Uuid>) {
        if id.is_none() || self.covering.get() == id {
            self.cover.setHidden(true);
            self.cover.set_picture(None);
            self.covering.set(None);
        }
    }

    /// Address field, title and buttons for the shown page.
    fn sync_chrome(&self, id: Uuid, page: &WebKitPage) {
        let (url, title) = self.pages.borrow().page_info(id).unwrap_or_default();
        *self.current.borrow_mut() = page.current_url().or(url);
        if self.field.currentEditor().is_none() {
            self.show_display();
        }
        let title = if title.is_empty() { "Onyx" } else { &title };
        self.window.setTitle(&NSString::from_str(title));
        // SAFETY: property getters on the main thread.
        let (back, forward) =
            unsafe { (page.web_view().canGoBack(), page.web_view().canGoForward()) };
        self.back.setEnabled(back);
        self.forward.setEnabled(forward);
        let failure = self.pages.borrow().failure(id);
        self.show_failure(failure, page);
    }

    /// The error panel for the shown page's last failed load, or the page if it has none.
    fn show_failure(&self, failure: Option<(Option<Url>, String)>, page: &WebKitPage) {
        match failure {
            Some((url, reason)) => {
                *self.failed.borrow_mut() = url;
                self.error_reason
                    .setStringValue(&NSString::from_str(&reason));
                page.ns_view().setHidden(true);
                self.error.setHidden(false);
            }
            None => {
                self.failed.borrow_mut().take();
                page.ns_view().setHidden(false);
                self.error.setHidden(true);
            }
        }
    }

    /// Releases pages of tabs that were closed.
    pub(crate) fn drop_closed_pages(&self) {
        let ids = self.pages.borrow().ids();
        let gone: Vec<Uuid> = {
            let c = self.controller.borrow();
            ids.into_iter()
                .filter(|id| c.tree().item(*id).is_none())
                .collect()
        };
        for id in gone {
            let page = self.pages.borrow_mut().drop_closed(id);
            self.pages.borrow_mut().drop_extras(id);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
                private::clear_web_process_cache(page.web_view());
            }
            for f in FEATURES {
                f.on_tab_closed(&self.cx, id);
            }
        }
        self.drop_sleeping_extras();
    }

    /// Records the page a tab committed.
    fn record_page(&self, id: Uuid) {
        let Some((Some(url), title)) = self.pages.borrow().page_info(id) else {
            return;
        };
        if url.scheme() == "about" {
            return;
        }
        let _ = self.controller.borrow_mut().set_page(id, url, &title);
    }

    pub(crate) fn try_again(&self) {
        // Take first: `load` may emit LoadFailed synchronously, which writes `failed` again.
        let failed = self.failed.borrow_mut().take();
        let Some(page) = self.shown_page() else {
            return;
        };
        match failed {
            Some(u) => page.load(&u),
            None => page.reload(),
        }
    }

    /// An event from tab `id`'s page. Only the shown tab drives the toolbar and error view.
    pub(crate) fn handle(&self, id: Uuid, event: PageEvent) {
        for f in FEATURES {
            f.on_page_event(&self.cx, id, &event);
        }
        self.sync_reload();
        let shown = self.shown() == Some(id);
        match event {
            PageEvent::UrlChanged(u) => {
                self.pages.borrow_mut().set_url(id, u.clone());
                if shown {
                    *self.current.borrow_mut() = Some(u);
                    if self.field.currentEditor().is_none() {
                        self.show_display();
                    }
                }
                self.record_page(id);
            }
            PageEvent::TitleChanged(t) => {
                if shown {
                    let title = if t.is_empty() { "Onyx" } else { &t };
                    self.window.setTitle(&NSString::from_str(title));
                }
                self.pages.borrow_mut().set_title(id, t);
                self.record_page(id);
            }
            PageEvent::LoadStarted => {
                crate::features::sleeper::load_started(id);
                self.pages.borrow_mut().set_failure(id, None);
                if let Some(page) = self.shown_page().filter(|_| shown) {
                    self.notice.setHidden(true);
                    self.show_failure(None, &page);
                }
            }
            PageEvent::LoadFinished => {
                crate::features::sleeper::load_finished(id);
                self.cover_off(Some(id));
                self.restore_extras(id);
                if !self.warmed.replace(true)
                    && let Some(page) = self.pages.borrow().get(id)
                {
                    private::warm_initial_process(page.web_view());
                }
            }
            // The security feature lays its interstitial over the page.
            PageEvent::CertificateError { .. } => self.cover_off(Some(id)),
            PageEvent::LoadFailed { url, reason } => {
                let failure = Some((url, reason));
                self.pages.borrow_mut().set_failure(id, failure.clone());
                if let Some(page) = self.shown_page().filter(|_| shown) {
                    self.cover_off(Some(id));
                    self.show_failure(failure, &page);
                }
            }
            PageEvent::CanGoBackChanged(b) if shown => self.back.setEnabled(b),
            PageEvent::CanGoForwardChanged(b) if shown => self.forward.setEnabled(b),
            PageEvent::FirstPaint => self.cover_off(Some(id)),
            // The pdf feature takes the tab over (its `on_page_event` ran first).
            PageEvent::OpenPdf { .. } => {}
            // The docs feature opens it (its `on_page_event` ran first).
            PageEvent::OpenWord { .. } => {}
            PageEvent::FormDirty(dirty) => self.pages.borrow_mut().set_dirty(id, dirty),
            PageEvent::IconLinks(json) => {
                let url = self.pages.borrow().page_info(id).and_then(|(u, _)| u);
                if let Some(url) = url {
                    self.favicons.refresh(&url, &json, || {
                        for b in crate::features::window::windows() {
                            b.sidebar.reload();
                        }
                    });
                }
            }
            // The link status bar (`features/layout`) shows it.
            PageEvent::LinkHover(_)
            | PageEvent::CanGoBackChanged(_)
            | PageEvent::CanGoForwardChanged(_) => {}
            // Pages may only open ordinary web links in new tabs, never file:, data:, javascript: or app schemes.
            PageEvent::OpenRequested { url } if matches!(url.scheme(), "http" | "https") => {
                if crate::features::new_tab_request(&self.cx, &url) {
                    return;
                }
                let opened = self.controller.borrow_mut().open_from_link(id, url);
                match opened {
                    Ok(new) => {
                        if !self.controller.borrow().prefs().open_links_in_background {
                            let _ = self.controller.borrow_mut().select(new);
                        }
                    }
                    Err(e) => eprintln!("onyx: couldn't open the link: {e}"),
                }
            }
            PageEvent::OpenRequested { url } => {
                eprintln!("onyx: refused page request to open {}", url.scheme())
            }
            // A real new page from `window.open` or `target=_blank`: a small window when the
            // page asked for a size, else a tab that adopts it (so `window.opener` works).
            PageEvent::PopupOpened { token } => {
                let Some(popup) = onyx_engine_webkit::take_popup(token) else {
                    return;
                };
                // shortcut: sized pop-ups (sign-in, payment) open as a tab too, keeping
                // `window.opener`; a small window of their own is planned for 1.2.8.
                let url = url::Url::parse("about:blank").expect("a valid url");
                let opened = self.controller.borrow_mut().open_from_link(id, url.clone());
                match opened {
                    Ok(new) => {
                        self.adopt_page(new, popup.page, url);
                        self.pages.borrow_mut().note_opener(id, new);
                        if !self.controller.borrow().prefs().open_links_in_background {
                            let _ = self.controller.borrow_mut().select(new);
                        }
                    }
                    Err(e) => eprintln!("onyx: couldn't open the page: {e}"),
                }
            }
            // `window.close()`: the page's tab closes (popup windows close themselves).
            PageEvent::CloseRequested => {
                let _ = self.controller.borrow_mut().close(id);
            }
            // Only the tab in front may open another app; a hidden tab can't pop up a question.
            PageEvent::OpenExternal { url, clicked } if shown => {
                external::open(self.window.mtm(), &url, clicked)
            }
            PageEvent::OpenExternal { .. } => {}
        }
    }
}
