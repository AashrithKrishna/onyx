//! The page area: which tab's web view is shown, lazy page creation, snapshot covers, the error
//! panel and page events.

pub(crate) mod external;
mod extras;
pub(crate) use extras::{captures_in_flight, when_all};
pub mod pages;
pub(crate) mod restart;
pub mod sheets;

use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{MainThreadOnly, Message};
use objc2_app_kit::{
    NSAnimationContext, NSAutoresizingMaskOptions, NSImage, NSView, NSWindowOrderingMode,
};
use objc2_foundation::{NSString, ns_string};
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

/// The most spares kept at once: one empty web content process (memory matters more than a
/// reserve for a third place). A neighbour space's first visit has the first claim, else the
/// next wake in the space on screen.
const MAX_SPARES: usize = 1;

/// The longest a waking tab's cover stays up, in milliseconds.
const COVER_MAX_MS: u64 = 4000;

thread_local! {
    /// The tab and scroll place the page had when its cover last began to come off (the
    /// self-test reads it).
    pub(crate) static LAST_REVEAL: std::cell::Cell<Option<(Uuid, f64, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// Timestamps of a wake, from the cover going up to it coming off (the self-test prints them).
    pub(crate) static WAKE_TRACE: std::cell::RefCell<Vec<(String, std::time::Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// The self-test's measuring hook: runs when a woken tab's cover starts to come off.
    #[allow(clippy::type_complexity)]
    pub(crate) static REVEAL_PROBE: std::cell::RefCell<Option<Box<dyn Fn(Uuid)>>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// How many snapshots hides and saves have taken (the self-test checks that an unchanged tab
    /// isn't pictured again).
    pub(crate) static SNAPS_TAKEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Woken pages found idle without having loaded when their cover timed out (loaded again).
    pub(crate) static STUCK_WAKES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A tab's picture older than this is retaken even if nothing the page reported changed (pages
/// that update themselves: an inbox, a feed).
/// What a tab's picture was taken at: its (events, touches) count and when.
pub(crate) type SnapMark = ((u64, i64), std::time::Instant);

const PICTURE_MAX_AGE: Duration = Duration::from_secs(5 * 60);

/// Whether a hidden tab's saved picture is still current: it exists, nothing was reported since
/// (same `mark`), it isn't older than [`PICTURE_MAX_AGE`], and no audio or video is playing now
/// (play events also change the mark).
fn picture_current(
    has: bool,
    mark: (u64, i64),
    old: Option<SnapMark>,
    playing: bool,
    now: std::time::Instant,
) -> bool {
    has && !playing
        && mark.1 >= 0
        && old
            .is_some_and(|(m, at)| m == mark && now.saturating_duration_since(at) < PICTURE_MAX_AGE)
}

thread_local! {
    /// Main-thread pieces of the click's turn that ran before the cover went up (the sidebar,
    /// the old page's snapshot...), moved into the wake trace when it starts.
    static PRE_PIECES: std::cell::RefCell<Vec<(&'static str, f64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Notes how long a piece of a tab switch took, for the wake trace of the cover that follows.
pub(crate) fn pre_piece(name: &'static str, started: std::time::Instant) {
    PRE_PIECES.with(|p| {
        p.borrow_mut()
            .push((name, started.elapsed().as_secs_f64() * 1000.0))
    });
}

/// Forgets the pieces noted so far (a new switch begins).
pub(crate) fn pre_pieces_clear() {
    PRE_PIECES.with(|p| p.borrow_mut().clear());
}

/// Whether a woken page is scrolled to the place its picture shows (within a few pixels). The
/// page's height does not matter: the same top of the viewport is on screen either way.
fn geometry_matches(saved: (f64, f64), live: (f64, f64)) -> bool {
    (live.0 - saved.0).abs() <= 4.0
}

/// Notes a phase of the wake in progress (nothing is kept unless a cover is up).
pub(crate) fn trace(label: impl Into<String>) {
    WAKE_TRACE.with(|t| {
        let mut t = t.borrow_mut();
        if !t.is_empty() {
            t.push((label.into(), std::time::Instant::now()));
        }
    });
}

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
        let t = std::time::Instant::now();
        self.note_selection(previous, selected);
        pre_piece("note_selection", t);
        let t = std::time::Instant::now();
        self.sync_reload();
        pre_piece("sync_reload", t);
        if let Some((id, page)) = old {
            let t = std::time::Instant::now();
            self.snapshot_then_detach(id, &page);
            pre_piece("snapshot_then_detach", t);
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
                let covered = self.cover_with_snapshot(id);
                if !defer && crate::features::pager::is_moving() && !self.has_spare_for(id) {
                    // A swipe's switch with no spare web view: the snapshot (or the strip's
                    // stand-in) stays up and the page is made when the swipe has landed and all
                    // is still, never inside the landing frame.
                    self.create_when_quiet(id, url, 80);
                } else if defer || (covered && !crate::features::pager::is_moving()) {
                    // The click's turn ends with the picture up; the web view is made (and its
                    // history restored, 20 to 30 ms) in the next turn.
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
        let t = std::time::Instant::now();
        self.run_sleeper();
        trace(format!(
            "run_sleeper {:.1} ms",
            t.elapsed().as_secs_f64() * 1000.0
        ));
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
        let started = std::time::Instant::now();
        let page = self.make_page(id, url);
        trace(format!(
            "page made and restore called (main thread {:.1} ms)",
            started.elapsed().as_secs_f64() * 1000.0
        ));
        self.attach(&page);
        if self.covering.get() == Some(id) {
            // The click's own timer is void; the page's starts now.
            self.cover_gen.set(self.cover_gen.get() + 1);
            self.arm_cover_timeout(id);
        }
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
        // No neighbour needs one: keep one ready for the next wake in this space (a click, a
        // search result or a hint that finds its tab asleep never builds a web view itself).
        if stores.is_empty() {
            let selected = self.controller.borrow().selected();
            if let Some(tab) = selected {
                stores.push(crate::features::spaces::store_for(self, tab));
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
        let restore_started = std::time::Instant::now();
        let restored = state.is_some_and(|s| page.restore_state(&s));
        trace(format!(
            "restore_state call {:.1} ms (make page {:.1} ms)",
            restore_started.elapsed().as_secs_f64() * 1000.0,
            (restore_started - started).as_secs_f64() * 1000.0
        ));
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

    /// Whether the keyboard is in an editable part of the shown page (any frame or shadow tree):
    /// WebKit offers an input context only then.
    pub(crate) fn typing_in_page(&self) -> bool {
        let (Some(page), Some(fr)) = (self.shown_page(), self.window.firstResponder()) else {
            return false;
        };
        let view = page.ns_view();
        let in_page = fr
            .downcast_ref::<NSView>()
            .is_some_and(|v| v.isDescendantOf(&view));
        // SAFETY: a property getter of NSView, on the main thread; nil or an object.
        let context: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> =
            unsafe { objc2::msg_send![&*view, inputContext] };
        in_page && context.is_some()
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
        if self.field.currentEditor().is_none() && !self.cover.is_blocking() {
            self.window.makeFirstResponder(Some(&view));
        }
    }

    /// Takes the hidden page's snapshot while its view is still in the window (behind the new
    /// one), then detaches it. A page that never answers is detached after 3 s anyway (the check for changes asks the page first, which a busy Mac can delay).
    fn snapshot_then_detach(&self, id: Uuid, page: &Rc<WebKitPage>) {
        // Only the newest hide of a tab may detach it: an older one's callback can land after
        // the tab was shown and hidden again.
        let token = {
            let mut hides = self.hides.borrow_mut();
            let t = hides.entry(id).or_default();
            *t += 1;
            *t
        };
        let (me, me2) = (self.id, self.id);
        self.save_snapshot(
            id,
            page,
            Box::new(move |_| {
                if let Some(b) = crate::features::window::find(me) {
                    b.detach_if_hidden(id, token);
                }
            }),
        );
        let when = DispatchTime::try_from(Duration::from_secs(3)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = crate::features::window::find(me2) {
                b.detach_if_hidden(id, token);
            }
        });
    }

    /// Saves `page`'s picture as tab `id`'s snapshot at the page area's device-pixel width, the
    /// size the cover draws, so it decodes without scaling and is sharp. Skipped when
    /// the tab has a picture and nothing happened to the page since it (no load, address change,
    /// scroll, wheel, key or click). The JPEG is encoded and written on a thread of its own;
    /// `then` runs on the main thread once the bitmap is taken (or when nothing is to be taken).
    /// Take it while the view is in the window: a detached view can draw blank.
    pub(crate) fn save_snapshot(
        &self,
        id: Uuid,
        page: &Rc<WebKitPage>,
        then: Box<dyn FnOnce(bool)>,
    ) {
        let events = self.snap_events.borrow().get(&id).copied().unwrap_or(0);
        let has = self.pages.borrow().cache().has_snapshot(id);
        let (me, held) = (self.id, page.clone());
        page.eval_in_world(
            // The count, then `p` if audio or video is playing now.
            "window.__onyxTouches + '|' + Math.round(window.scrollY) + '|' + Math.round(document.documentElement.scrollHeight) + ([...document.querySelectorAll('video,audio')].some(m => !m.paused && !m.ended) ? 'p' : '')",
            None,
            Box::new(move |answer| {
                let Some(b) = crate::features::window::find(me) else {
                    return then(false);
                };
                let playing = answer.as_deref().is_some_and(|a| a.ends_with('p'));
                let mut parts = answer
                    .as_deref()
                    .map(|a| a.trim_end_matches('p'))
                    .unwrap_or_default()
                    .split('|');
                let touches = parts.next().and_then(|t| t.parse::<i64>().ok()).unwrap_or(-1);
                let geom = parts
                    .next()
                    .and_then(|y| y.parse::<f64>().ok())
                    .zip(parts.next().and_then(|h| h.parse::<f64>().ok()));
                let mark = (events, touches);
                let old = b.snap_marks.borrow().get(&id).copied();
                if picture_current(has, mark, old, playing, std::time::Instant::now()) {
                    return then(true);
                }
                if held.ns_view().window().is_none() {
                    return then(false);
                }
                let cache = b.pages.borrow().cache().clone();
                // Device pixels: the cover draws it at the screen's scale, so 1x would be upscaled.
                held.snapshot_jpeg_off_main(
                    b.content.bounds().size.width.max(1.0) * b.window.backingScaleFactor(),
                    Box::new(move |taken| {
                        if taken && let Some(b) = crate::features::window::find(me) {
                            b.snap_marks.borrow_mut().insert(id, (mark, std::time::Instant::now()));
                            match geom {
                                Some(g) => b.snap_geom.borrow_mut().insert(id, g),
                                None => b.snap_geom.borrow_mut().remove(&id),
                            };
                            SNAPS_TAKEN.with(|n| n.set(n.get() + 1));
                        }
                        then(taken);
                    }),
                    Box::new(move |jpeg| {
                        if let Err(e) = cache.put_snapshot(id, &jpeg) {
                            eprintln!("onyx: couldn't save a tab snapshot: {e}");
                        }
                    }),
                );
            }),
        );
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

    /// The tab's last snapshot decoded by ImageIO straight from its file at the page area's
    /// pixel size (a private tab's RAM copy from its bytes). Nothing else holds the image: it
    /// goes with the cover.
    pub(crate) fn snapshot_picture(&self, id: Uuid) -> Option<objc2::rc::Retained<NSImage>> {
        let ready = self.predecoded.borrow_mut().take();
        if let Some((tab, image)) = ready
            && tab == id
        {
            return Some(image);
        }
        self.decode_snapshot(id)
    }

    /// Decodes tab `id`'s picture ahead of its click (the pointer is on its row), so the click's
    /// turn only shows it. Held for 5 s at most.
    pub(crate) fn predecode_snapshot(&self, id: Uuid) {
        let held = self
            .predecoded
            .borrow()
            .as_ref()
            .is_some_and(|(t, _)| *t == id);
        if !held {
            let Some(image) = self.decode_snapshot(id) else {
                return;
            };
            *self.predecoded.borrow_mut() = Some((id, image));
        }
        // Held 5 s from the latest rest on the row.
        self.predecode_gen.set(self.predecode_gen.get() + 1);
        let (me, generation) = (self.id, self.predecode_gen.get());
        crate::later(5000, move || {
            if let Some(b) = crate::features::window::find(me)
                && b.predecode_gen.get() == generation
            {
                *b.predecoded.borrow_mut() = None;
            }
        });
    }

    fn decode_snapshot(&self, id: Uuid) -> Option<objc2::rc::Retained<NSImage>> {
        use crate::features::spaces::icons::{thumbnail, thumbnail_path};
        let size = self.content.bounds().size;
        let max_px = size.width.max(size.height).max(1.0) * self.window.backingScaleFactor();
        let cache = self.pages.borrow().cache().clone();
        match cache.snapshot_path(id) {
            Some(path) => thumbnail_path(&path, max_px, 1.0),
            None => thumbnail(&cache.snapshot(id)?, max_px, 1.0),
        }
    }

    /// Puts tab `id`'s snapshot over the page area, if it has one.
    pub(crate) fn show_cover_picture(&self, id: Uuid) -> bool {
        let Some(image) = self.snapshot_picture(id) else {
            return false;
        };
        self.cover_gen.set(self.cover_gen.get() + 1);
        self.cover.arm_forward(None, Rc::new(|| {}), false);
        self.cover.set_picture(Some(&image));
        self.cover.setAlphaValue(1.0);
        self.cover.setHidden(false);
        self.cover.set_blocking(false, false);
        self.covering.set(Some(id));
        true
    }

    /// The cover of a waking tab: it takes clicks and keys (dropped, not queued), shows no
    /// loading sign at all, and comes off by itself after 4 s even if the page never settles.
    fn cover_with_snapshot(&self, id: Uuid) -> bool {
        let started = std::time::Instant::now();
        if !self.show_cover_picture(id) {
            return false;
        }
        self.cover.set_blocking(true, false);
        let pre: String = PRE_PIECES.with(|p| {
            p.borrow()
                .iter()
                .map(|(n, ms)| format!(" {n} {ms:.1};"))
                .collect()
        });
        WAKE_TRACE.with(|t| {
            *t.borrow_mut() = vec![(
                format!(
                    "cover shown (decode+show took {:.1} ms; before it:{pre})",
                    started.elapsed().as_secs_f64() * 1000.0
                ),
                std::time::Instant::now(),
            )]
        });
        self.window.makeFirstResponder(Some(&self.cover));
        self.arm_cover_timeout(id);
        true
    }

    /// The cover comes off by itself `COVER_MAX_MS` after the page exists (not after the click:
    /// a page made late, behind a swipe, still gets its time to load behind the picture).
    fn arm_cover_timeout(&self, id: Uuid) {
        let (me, generation) = (self.id, self.cover_gen.get());
        crate::later(COVER_MAX_MS, move || {
            let Some(b) = crate::features::window::find(me) else {
                return;
            };
            if b.cover_gen.get() != generation || b.covering.get() != Some(id) {
                return;
            }
            let Some(page) = b.pages.borrow().get(id) else {
                // Not made yet (create_when_quiet): `create_page` arms the timer when it is.
                return;
            };
            // A woken page that is idle without having loaded (its restore went nowhere) is
            // loaded again, so the owner never has to reload it by hand.
            // SAFETY: property getters on the main thread.
            let stuck = unsafe {
                let v = page.web_view();
                !v.isLoading() && (v.URL().is_none() || v.estimatedProgress() < 1.0)
            };
            if stuck {
                trace("woken page idle without loading: loading it again");
                STUCK_WAKES.with(|n| n.set(n.get() + 1));
                onyx_engine::PageView::load(&*page, &b.tab_url(id));
            }
            b.cover_off_fade(Some(id));
        });
    }

    /// Removes the snapshot cover at once, if it covers `id` (or anything, for `None`), and
    /// frees its picture.
    pub(crate) fn cover_off(&self, id: Option<Uuid>) {
        if id.is_none() || self.covering.get() == id {
            trace("cover removed");
            self.cover.arm_forward(None, Rc::new(|| {}), false);
            self.cover_gen.set(self.cover_gen.get() + 1);
            self.cover.setHidden(true);
            self.cover.setAlphaValue(1.0);
            self.cover.set_picture(None);
            self.cover.set_blocking(false, false);
            self.covering.set(None);
            self.cover_gives_focus_back();
        }
    }

    /// The keyboard goes back to the page when the cover held it.
    fn cover_gives_focus_back(&self) {
        let held = self.window.firstResponder().is_some_and(|r| {
            std::ptr::eq(
                &*r as *const _ as *const u8,
                &*self.cover as *const _ as *const u8,
            )
        });
        if held {
            self.window.makeFirstResponder(None);
            self.focus_page();
        }
    }

    /// [`Browser::cover_off`] with a 150 ms crossfade (none with Reduce Motion).
    pub(crate) fn cover_off_fade(&self, id: Option<Uuid>) {
        if id.is_some() && self.covering.get() != id || self.covering.get().is_none() {
            return;
        }
        let reduce =
            objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if reduce || crate::features::self_test::instant() {
            return self.cover_off(id);
        }
        self.cover_gen.set(self.cover_gen.get() + 1);
        let (me, generation, covered) = (self.id, self.cover_gen.get(), self.covering.get());
        // The page is live under it: keys and clicks go to the page from now on.
        self.cover.leave();
        self.cover.set_blocking(false, false);
        self.cover_gives_focus_back();
        let cover = self.cover.clone();
        let changes = RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
            // SAFETY: the context is valid for the duration of the block.
            unsafe { ctx.as_ref() }.setDuration(0.15);
            use objc2_app_kit::NSAnimatablePropertyContainer;
            cover.animator().setAlphaValue(0.0);
        });
        let done = RcBlock::new(move || {
            if let Some(b) = crate::features::window::find(me)
                && b.cover_gen.get() == generation
            {
                b.cover_off(covered);
            }
        });
        NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&done));
    }

    /// The woken page may be ready: wait for two animation frames (it has painted), then, if
    /// the live page has the saved scroll place (else
    /// the cover and the page would jump at the swap; looked at again every 100 ms, and the
    /// cover's own 4 s limit ends it), fade the cover. `early` is the first paint: only tabs
    /// whose picture's place is known may come off then, the rest wait for the load to finish.
    /// A hidden page (an occluded window draws no frames) is not waited for; a stalled one is,
    /// 300 ms at most.
    fn reveal_when_settled(&self, id: Uuid, early: bool) {
        if self.covering.get() != Some(id) {
            return;
        }
        let saved = self.snap_geom.borrow().get(&id).copied();
        if early && saved.is_none() {
            return;
        }
        let Some(page) = self.pages.borrow().get(id) else {
            return;
        };
        let (me, generation) = (self.id, self.cover_gen.get());
        trace(if early {
            "first paint, asking for 2 frames"
        } else {
            "load finished, asking for 2 frames"
        });
        // A page that laid out late could not hold the saved place when WebKit restored it:
        // once it is tall enough, put it there (nothing has been typed or clicked: input would
        // have taken the picture off).
        let want = saved.map_or(-1.0, |s| s.0);
        let script = format!(
            "const h = () => Math.round(document.documentElement.scrollHeight); const t0 = performance.now(); \
             if ({want} > 0 && Math.abs(window.scrollY - {want}) > 4 && h() >= {want} + innerHeight) scrollTo(0, {want}); \
             if (document.hidden) return [window.scrollY, 0, 0, h()]; \
             return await new Promise(r => {{ let n = 0; \
             const f = () => ++n >= 2 ? r([window.scrollY, n, performance.now() - t0, h()]) : requestAnimationFrame(f); \
             requestAnimationFrame(f); setTimeout(() => r([window.scrollY, n, performance.now() - t0, h()]), 300); }});"
        );
        page.run_async_script(
            &script,
            Box::new(move |answer| {
                let Some(b) = crate::features::window::find(me) else {
                    return;
                };
                if b.cover_gen.get() != generation || b.covering.get() != Some(id) {
                    return;
                }
                let v: Vec<f64> = answer
                    .and_then(|a| serde_json::from_str(&a).ok())
                    .unwrap_or_default();
                let scroll = v.first().copied();
                if let [y, frames, ms, height] = v[..] {
                    trace(format!(
                        "script answered: scrollY {y}, height {height}, {frames} frames, {ms:.0} ms in page"
                    ));
                    if let Some(saved) = saved
                        && !geometry_matches(saved, (y, height))
                    {
                        trace(format!(
                            "page is not at the picture's place yet (picture: scrollY {}, height {})",
                            saved.0, saved.1
                        ));
                        crate::later(100, move || {
                            if let Some(b) = crate::features::window::find(me)
                                && b.cover_gen.get() == generation
                            {
                                b.reveal_when_settled(id, early);
                            }
                        });
                        return;
                    }
                }
                b.cover.allow_clicks();
                LAST_REVEAL.with(|l| {
                    l.set(Some((
                        id,
                        scroll.unwrap_or(-1.0),
                        std::time::Instant::now(),
                    )))
                });
                REVEAL_PROBE.with(|p| {
                    if let Some(f) = &*p.borrow() {
                        f(id)
                    }
                });
                b.cover_off_fade(Some(id));
            }),
        );
    }

    /// The woken page has painted (or finished loading): scrolling on its picture now goes to the
    /// page and takes the picture off at once, so a wake never swallows input (before the
    /// first paint the page is blank). A click or key goes to the page only when `clicks`, which
    /// is once the page shows what the picture shows; before that it takes the picture off and
    /// is dropped, so nothing lands on a page the owner has not seen.
    fn let_input_through(&self, id: Uuid, clicks: bool) {
        if self.covering.get() != Some(id) {
            return;
        }
        let Some(page) = self.pages.borrow().get(id) else {
            return;
        };
        let me = self.id;
        trace("input goes to the page");
        // Scrolling done on the picture meanwhile: the place the picture shows moves by that
        // much (the reveal then looks for, and puts the page at, that place, not the old one),
        // the page is taken there, and the picture comes off (the owner is reading from there).
        let wheel = self.cover.take_wheel();
        if wheel != 0.0 {
            let moved = self
                .snap_geom
                .borrow()
                .get(&id)
                .map(|g| (g.0 - wheel).max(0.0));
            if let Some(y) = moved {
                self.snap_geom
                    .borrow_mut()
                    .entry(id)
                    .and_modify(|g| g.0 = y);
            }
            let js = match moved {
                Some(y) => format!("scrollTo(0, {y})"),
                None => format!("scrollBy(0, {})", -wheel),
            };
            trace(format!(
                "scrolling done on the picture ({wheel:.0} pt) applied"
            ));
            page.run_async_script(
                &js,
                Box::new(move |_| {
                    if let Some(b) = crate::features::window::find(me) {
                        b.cover_off_fade(Some(id));
                    }
                }),
            );
        }
        self.cover.arm_forward(
            Some(&page.ns_view()),
            Rc::new(move || {
                if let Some(b) = crate::features::window::find(me) {
                    trace("input on the picture: cover off");
                    b.cover_off(Some(id));
                }
            }),
            clicks,
        );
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
            self.snap_events.borrow_mut().remove(&id);
            self.snap_marks.borrow_mut().remove(&id);
            self.snap_geom.borrow_mut().remove(&id);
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
                trace("url committed");
                *self.snap_events.borrow_mut().entry(id).or_default() += 1;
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
                trace("load started");
                self.pages.borrow_mut().set_failure(id, None);
                if let Some(page) = self.shown_page().filter(|_| shown) {
                    self.notice.setHidden(true);
                    self.show_failure(None, &page);
                }
            }
            PageEvent::LoadFinished => {
                crate::features::sleeper::load_finished(id);
                *self.snap_events.borrow_mut().entry(id).or_default() += 1;
                self.let_input_through(id, false);
                self.reveal_when_settled(id, false);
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
            // The cover waits for the saved place too (see `reveal_when_settled`).
            PageEvent::FirstPaint => {
                self.let_input_through(id, false);
                self.reveal_when_settled(id, true)
            }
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
            // The link status bar (`features/layout`) shows it; the command bar records reading.
            PageEvent::LinkHover(_)
            | PageEvent::ReadPassages { .. }
            | PageEvent::CanGoBackChanged(_)
            | PageEvent::CanGoForwardChanged(_) => {}
            // Pages may only open ordinary web links in new tabs, never file:, data:, javascript: or app schemes.
            PageEvent::OpenRequested { url } if matches!(url.scheme(), "http" | "https") => {
                if crate::features::new_tab_request(&self.cx, &url) {
                    return;
                }
                let open = crate::features::spaces::duplicates::already_open(self, &url);
                let opened = self.controller.borrow_mut().open_from_link(id, url);
                match opened {
                    Ok(new) => {
                        if !self.controller.borrow().prefs().open_links_in_background {
                            let _ = self.controller.borrow_mut().select(new);
                        }
                        crate::features::spaces::duplicates::announce(self, open);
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

#[cfg(test)]
mod picture_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_picture_is_kept_only_while_unchanged_young_and_silent() {
        let t0 = Instant::now();
        let m = (3, 5);
        let old = Some((m, t0));
        let soon = t0 + Duration::from_secs(60);
        assert!(picture_current(true, m, old, false, soon));
        assert!(
            !picture_current(false, m, old, false, soon),
            "no picture yet"
        );
        assert!(
            !picture_current(true, (3, 6), old, false, soon),
            "the page was touched"
        );
        assert!(
            !picture_current(true, (4, 5), old, false, soon),
            "it loaded again"
        );
        assert!(
            !picture_current(true, m, old, true, soon),
            "media is playing"
        );
        assert!(!picture_current(true, m, None, false, soon), "no mark");
        assert!(
            !picture_current(true, (3, -1), Some(((3, -1), t0)), false, soon),
            "unreadable count"
        );
        let late = t0 + PICTURE_MAX_AGE + Duration::from_secs(1);
        assert!(
            !picture_current(true, m, old, false, late),
            "older than 5 minutes"
        );
    }

    #[test]
    fn a_woken_page_matches_its_picture_only_at_the_same_scroll_place() {
        // YouTube: the live page was short and at scroll 0, the picture at 427.
        assert!(!geometry_matches((427.0, 1290.0), (0.0, 786.0)));
        assert!(geometry_matches((427.0, 1290.0), (427.0, 786.0)));
        assert!(geometry_matches((0.0, 1139.0), (0.0, 784.0)));
        assert!(geometry_matches((1200.0, 5000.0), (1198.0, 5400.0)));
        assert!(!geometry_matches((1200.0, 5000.0), (1190.0, 5000.0)));
    }
}
