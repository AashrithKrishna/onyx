//! Sleeping the tab on screen while the owner is truly away (the screen is locked or the display
//! asleep), when it has grown to over twice its fresh footprint: its state and typed text are
//! saved as for any sleep, its picture stays up, and the page is released. Unlocking (or the
//! display waking) wakes it at once through the normal wake, so it is back before the owner
//! looks. There is never a second live page.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use onyx_engine::PageView;
use onyx_engine_webkit::{Capture, WebKitPage, private};
use uuid::Uuid;

use super::Browser;
use crate::features::window::persists;

/// How long a page gets to answer the "is anything going on in it" question; one that does not
/// answer (a script stuck in a loop, a dialog open) is left alone.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Times the new picture's file is looked for, 100 ms apart: a busy Mac writes it late, and
/// nobody is waiting (every check is made again each time).
const PICTURE_TRIES: u32 = 50;

/// Anything the owner would lose or notice: a video playing (even muted), picture in picture,
/// element fullscreen, an open `<dialog>`, a file chosen for upload.
const PROBE: &str = "return !![...document.querySelectorAll('video,audio')].some(m => !m.paused && !m.ended) \
    || !!document.pictureInPictureElement || !!document.fullscreenElement \
    || !!document.querySelector('dialog[open]') \
    || [...document.querySelectorAll('input[type=file]')].some(i => i.files && i.files.length > 0)";

type Probes = HashMap<u64, Box<dyn FnOnce(bool)>>;

thread_local! {
    /// Tabs put to sleep while on screen, by window: woken when the owner is back.
    static SLEPT: RefCell<Vec<(u64, Uuid)>> = const { RefCell::new(Vec::new()) };
    /// Probes waiting for an answer or a timeout (whichever is first takes it).
    static PROBES: RefCell<Probes> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// (slept, woken), for the self-test.
    static COUNTS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    /// What the last sleep measured in MB, for the self-test.
    static LAST_MB: Cell<f64> = const { Cell::new(0.0) };
}

pub(crate) fn counts() -> (u32, u32) {
    COUNTS.with(Cell::get)
}

pub(crate) fn last_mb() -> f64 {
    LAST_MB.with(Cell::get)
}

fn mb(page: &WebKitPage) -> f64 {
    page.web_process_id()
        .and_then(onyx_engine_webkit::memory::footprint)
        .map_or(0.0, |b| b as f64 / 1_048_576.0)
}

impl Browser {
    /// Starts putting tab `id`, the one on screen, to sleep. It happens only if every check
    /// passes: a normal window, a live loaded page that is not a POST result, with no sound,
    /// camera, unsent typing, pop-up child, split, dialog, playing video, picture in picture,
    /// fullscreen or chosen upload, whose state and typed text are saved. `false` when it
    /// did not start; the sleep itself lands later.
    pub(crate) fn sleep_active(&self, id: Uuid) -> bool {
        if !persists(self.kind)
            || self.shown() != Some(id)
            || self.covering.get().is_some()
            || crate::features::pager::is_moving()
            || crate::features::FEATURES
                .iter()
                .any(|f| f.page_content(&self.cx, id).is_some())
        {
            return false;
        }
        let page = self.pages.borrow().get(id);
        let Some(page) = page else { return false };
        // SAFETY: property getter on the main thread.
        let loading = unsafe { page.web_view().isLoading() };
        let web = page
            .current_url()
            .is_some_and(|u| matches!(u.scheme(), "http" | "https"));
        if loading || !web || !self.pages.borrow().sleepable_if_hidden(id) {
            return false;
        }
        let key = NEXT.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        let me = self.id;
        PROBES.with(|p| {
            p.borrow_mut().insert(
                key,
                Box::new(move |busy| {
                    if let Some(b) = crate::features::window::find(me) {
                        b.sleep_active_saving(id, busy);
                    }
                }),
            )
        });
        let held = page.clone();
        page.run_async_script(
            PROBE,
            Box::new(move |answer| {
                let _keep = &held;
                let busy = answer.as_deref() != Some("false");
                if let Some(done) = PROBES.with(|p| p.borrow_mut().remove(&key)) {
                    done(busy);
                }
            }),
        );
        crate::later(PROBE_TIMEOUT.as_millis() as u64, move || {
            if let Some(done) = PROBES.with(|p| p.borrow_mut().remove(&key)) {
                done(true);
            }
        });
        true
    }

    /// The probe answered: save the typed text, the history state and a fresh picture.
    fn sleep_active_saving(&self, id: Uuid, busy: bool) {
        if busy || !crate::features::active_restart::away() {
            return;
        }
        let page = self.pages.borrow().get(id);
        let Some(page) = page.filter(|_| self.shown() == Some(id)) else {
            return;
        };
        let me = self.id;
        let held = page.clone();
        page.capture_extras(Box::new(move |cap| {
            let Some(b) = crate::features::window::find(me) else {
                return;
            };
            // A failed capture means typed text may be lost: the tab stays as it is.
            let saved = match cap {
                Capture::Failed => false,
                Capture::Record(r) => {
                    b.pages.borrow_mut().write_extras(id, r);
                    true
                }
                Capture::Nothing => {
                    b.pages.borrow_mut().drop_extras(id);
                    true
                }
            };
            if !saved || !b.pages.borrow().presave_state(id) {
                return;
            }
            b.pages.borrow().finish_writes();
            if b.pages.borrow().cache().state(id).is_none() {
                return;
            }
            let me = b.id;
            b.save_snapshot(
                id,
                &held,
                // The new picture's file is written on another thread: it lands within this.
                // Without a picture of the page as it is now, waking would show an old one and
                // scroll to its place: the tab stays as it is.
                Box::new(move |current| {
                    if !current {
                        return;
                    }
                    crate::later(200, move || {
                        if let Some(b) = crate::features::window::find(me) {
                            b.sleep_active_commit(id, PICTURE_TRIES);
                        }
                    })
                }),
            );
        }));
    }

    /// Everything is saved: the picture goes up and the page is released, if the owner is still
    /// away and the tab is still as it was.
    fn sleep_active_commit(&self, id: Uuid, tries: u32) {
        let page = self.pages.borrow().get(id);
        let Some(page) = page else { return };
        // SAFETY: property getter on the main thread.
        let loading = unsafe { page.web_view().isLoading() };
        if !crate::features::active_restart::away()
            || self.shown() != Some(id)
            || loading
            || self.covering.get().is_some()
            || !self.pages.borrow().sleepable_if_hidden(id)
        {
            return;
        }
        // The picture's file is written on another thread: give it a moment.
        if !self.show_cover_picture(id) {
            if tries > 0 {
                let me = self.id;
                crate::later(100, move || {
                    if let Some(b) = crate::features::window::find(me) {
                        b.sleep_active_commit(id, tries - 1);
                    }
                });
            }
            return;
        }
        let before = mb(&page);
        let Some(page) = self.pages.borrow_mut().take_active(id) else {
            return;
        };
        page.ns_view().removeFromSuperview();
        private::clear_web_process_cache(page.web_view());
        drop(page);
        self.sidebar.reload();
        crate::features::sleeper::coord(|c| c.note_restart(id, crate::features::sleeper::now()));
        SLEPT.with(|s| s.borrow_mut().push((self.id, id)));
        COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1)));
        LAST_MB.with(|l| l.set(before));
        eprintln!("onyx: put the open tab to sleep while you are away ({before:.0} MB)");
    }

    /// The owner is back: the tab put to sleep while on screen wakes the way a selected sleeping
    /// tab does (its picture is already up).
    pub(crate) fn wake_active(&self) {
        let ids: Vec<Uuid> = SLEPT.with(|s| {
            let mut s = s.borrow_mut();
            let mine = s
                .iter()
                .filter(|(w, _)| *w == self.id)
                .map(|(_, t)| *t)
                .collect();
            s.retain(|(w, _)| *w != self.id && crate::features::window::find(*w).is_some());
            mine
        });
        for id in ids {
            if self.shown() == Some(id) && self.pages.borrow().get(id).is_none() {
                self.cover_with_snapshot(id);
                self.create_page(id, self.tab_url(id));
                COUNTS.with(|c| c.set((c.get().0, c.get().1 + 1)));
            }
        }
    }
}
