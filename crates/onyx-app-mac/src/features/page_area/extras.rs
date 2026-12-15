//! What a tab keeps across sleep beyond WebKit's history state: typed text, media positions and
//! zoom (`WebKitPage::capture_extras`). Captured when a tab is released and, ahead of time, by
//! the memory coordinator; put back when the woken page finishes loading. Never for private
//! windows.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use onyx_engine_webkit::{Capture, WebKitPage};
use uuid::Uuid;

use crate::features::window::{Browser, find, persists};

/// How long a released page is kept alive waiting for its answer.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);

/// How often and how long a record waits for a busy `Browser` (a borrow held up the stack).
const RETRY_EVERY: Duration = Duration::from_millis(100);
const RETRIES: u32 = 20;

/// A capture in flight: the released page (until it answers), who to tell, and whether the page
/// was released for sleep (as opposed to saved ahead of time).
struct Held {
    page: Option<Rc<WebKitPage>>,
    done: Box<dyn FnOnce(bool)>,
    released: bool,
}

thread_local! {
    /// Captures in flight, by capture number.
    static HELD: RefCell<HashMap<u64, Held>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// Captures still waiting for an answer or a retry (the self-test checks none is left).
pub(crate) fn captures_in_flight() -> usize {
    HELD.with(|h| h.borrow().len())
}

/// The first of a capture's answer and its timeout lets go of the page and stores the record;
/// the second finds nothing waiting.
fn landed(window: u64, id: Uuid, key: u64, cap: Capture) {
    let page = HELD.with(|h| h.borrow_mut().get_mut(&key).and_then(|e| e.page.take()));
    if page.is_some() {
        deliver(window, id, key, cap, 0);
    }
}

/// Stores the record; a `Browser` that is busy right now (its state borrowed up the stack) is
/// tried again shortly, a bounded number of times.
fn deliver(window: u64, id: Uuid, key: u64, cap: Capture, tries: u32) {
    let released = HELD.with(|h| h.borrow().get(&key).map(|e| e.released));
    let Some(released) = released else { return };
    let result = match find(window) {
        Some(b) => b.store_extras(id, &cap, released),
        None => Ok(false),
    };
    if result.is_err() && tries < RETRIES {
        let when = DispatchTime::try_from(RETRY_EVERY).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || deliver(window, id, key, cap, tries + 1));
        return;
    }
    if let Some(e) = HELD.with(|h| h.borrow_mut().remove(&key)) {
        (e.done)(result.unwrap_or(false));
    }
}

type Pending = (usize, Box<dyn FnOnce()>);

thread_local! {
    static GATHER: RefCell<HashMap<u64, Pending>> = RefCell::new(HashMap::new());
}

/// Runs `done` once after `n` calls of the callback `begin` receives, or after `timeout`,
/// whichever is first; only once. With `n == 0` it runs at once and `begin` is not called.
pub(crate) fn when_all(
    n: usize,
    timeout: Duration,
    begin: impl FnOnce(Rc<dyn Fn()>),
    done: impl FnOnce() + 'static,
) {
    if n == 0 {
        return done();
    }
    let key = NEXT.with(|k| {
        k.set(k.get() + 1);
        k.get()
    });
    GATHER.with(|g| g.borrow_mut().insert(key, (n, Box::new(done))));
    let tick: Rc<dyn Fn()> = Rc::new(move || {
        let fire = GATHER.with(|g| {
            let mut g = g.borrow_mut();
            let last = g.get_mut(&key).is_some_and(|e| {
                e.0 -= 1;
                e.0 == 0
            });
            if last { g.remove(&key) } else { None }
        });
        if let Some((_, done)) = fire {
            done();
        }
    });
    let when = DispatchTime::try_from(timeout).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        if let Some((_, done)) = GATHER.with(|g| g.borrow_mut().remove(&key)) {
            done();
        }
    });
    begin(tick);
}

impl Browser {
    /// On quit: captures the extras record of every live tab of a normal window, all at once,
    /// and returns how many answers `tick` will get. The records are written in the background
    /// and joined by `flush`.
    pub(crate) fn capture_all_for_quit(&self, tick: &Rc<dyn Fn()>) {
        if !persists(self.kind) {
            return;
        }
        for id in self.pages.borrow().ids() {
            let page = self.pages.borrow().get(id);
            if let Some(page) = page {
                let tick = tick.clone();
                self.capture_extras(id, page, false, Box::new(move |_| tick()));
            }
        }
    }

    /// How many tabs `capture_all_for_quit` will ask.
    pub(crate) fn quit_capture_count(&self) -> usize {
        if persists(self.kind) {
            self.pages.borrow().ids().len()
        } else {
            0
        }
    }

    /// Entry point for the memory coordinator: while the user is idle, saves live tab `id`'s
    /// history state and extras record, so putting it to sleep later is only dropping the page.
    /// Returns false when the tab has no live page. Private windows save no extras.
    pub fn presave_tab(&self, id: Uuid) -> bool {
        self.presave_tab_then(id, Box::new(|_| {}))
    }

    /// `presave_tab` that also tells `done` whether an extras record was written (the test hook).
    pub fn presave_tab_then(&self, id: Uuid, done: Box<dyn FnOnce(bool)>) -> bool {
        if !self.pages.borrow().presave_state(id) {
            return false;
        }
        let page = self.pages.borrow().get(id);
        match page {
            Some(page) => {
                // A tab that never got its picture (it was never hidden while on screen) gets
                // one now, while its view is still in the window.
                let view = page.ns_view();
                if !self.pages.borrow().cache().has_snapshot(id)
                    && view.window().is_some()
                    && !view.isHidden()
                {
                    self.save_snapshot(id, &page, Box::new(|_| {}));
                }
                self.capture_extras(id, page, false, done)
            }
            None => done(false),
        }
        true
    }

    /// Releases `id`'s page for sleep (see `Pages::take`). Its extras record is asked for first,
    /// while the page is still attached; the page is held only until it answers (2 s at most).
    pub(crate) fn take_for_sleep(&self, id: Uuid) -> Option<Rc<WebKitPage>> {
        let page = self
            .pages
            .borrow()
            .get(id)
            .filter(|_| self.pages.borrow().shown() != Some(id))?;
        self.capture_extras(id, page, true, Box::new(|_| {}));
        self.pages.borrow_mut().take(id)
    }

    fn capture_extras(
        &self,
        id: Uuid,
        page: Rc<WebKitPage>,
        released: bool,
        done: Box<dyn FnOnce(bool)>,
    ) {
        if !persists(self.kind) {
            return done(false);
        }
        let key = NEXT.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        let held = Held {
            page: Some(page.clone()),
            done,
            released,
        };
        HELD.with(|h| h.borrow_mut().insert(key, held));
        let me = self.id;
        page.capture_extras(Box::new(move |c| landed(me, id, key, c)));
        let when = DispatchTime::try_from(CAPTURE_TIMEOUT).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || landed(me, id, key, Capture::Failed));
    }

    /// Writes a captured record, or deletes the old one when the page had nothing to keep (a
    /// failed capture leaves it). `Err` when this window's state is borrowed right now. A tab
    /// that woke while its capture was on the way gets the record applied to its live page.
    fn store_extras(&self, id: Uuid, cap: &Capture, released: bool) -> Result<bool, ()> {
        let open = self
            .controller
            .try_borrow()
            .map_err(|_| ())?
            .tree()
            .item(id)
            .is_some();
        if !open {
            return Ok(false);
        }
        let mut pages = self.pages.try_borrow_mut().map_err(|_| ())?;
        let live = pages.get(id);
        match (cap, live) {
            (Capture::Record(r), Some(page)) if released => {
                pages.set_pending_extras(id, r.clone());
                if page.restore_extras(r) {
                    pages.take_pending_extras(id);
                }
                Ok(false)
            }
            (Capture::Record(r), _) => {
                pages.write_extras(id, r.clone());
                Ok(true)
            }
            // The woken page owns whatever it shows now; a stale record can go either way.
            (Capture::Nothing, _) => {
                pages.drop_extras(id);
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// The woken page finished loading: puts back its typed text, media positions and zoom.
    pub(crate) fn restore_extras(&self, id: Uuid) {
        let record = self.pages.borrow_mut().take_pending_extras(id);
        let page = self.pages.borrow().get(id);
        if let (Some(record), Some(page)) = (record, page) {
            page.restore_extras(&record);
        }
    }

    /// Deletes the records of tabs that closed while asleep.
    pub(crate) fn drop_sleeping_extras(&self) {
        let gone = {
            let c = self.controller.borrow();
            self.pages
                .borrow_mut()
                .closed_with_extras(|id| c.tree().item(id).is_some())
        };
        for id in gone {
            self.pages.borrow_mut().drop_extras(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn when_all_fires_once_after_every_answer() {
        let fired = Rc::new(Cell::new(0));
        let f = fired.clone();
        let mut tick = None;
        when_all(
            3,
            Duration::from_secs(60),
            |t| tick = Some(t),
            move || f.set(f.get() + 1),
        );
        let tick = tick.unwrap();
        tick();
        tick();
        assert_eq!(fired.get(), 0);
        tick();
        tick();
        assert_eq!(fired.get(), 1);
    }

    #[test]
    fn when_all_with_nothing_to_wait_for_fires_now() {
        let fired = Rc::new(Cell::new(false));
        let f = fired.clone();
        when_all(
            0,
            Duration::from_secs(60),
            |_| unreachable!(),
            move || f.set(true),
        );
        assert!(fired.get());
    }
}
