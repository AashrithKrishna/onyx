//! Tab sleeper wiring: the sleeper timer, memory-pressure warnings and going to the background.
//! The rules themselves live in `onyx_browser::sleeper`; the bookkeeping in `page_area::pages`.

use std::cell::RefCell;
use std::time::Duration;

use dispatch2::{
    _dispatch_source_type_memorypressure, DispatchObject, DispatchQueue, DispatchRetained,
    DispatchSource, DispatchTime, dispatch_source_memorypressure_flags_t,
};
use onyx_browser::sleeper::Level;
use uuid::Uuid;

use crate::features::window::Browser;

/// The Mac's memory in bytes: Standard sleeping keeps more tabs awake on bigger Macs.
pub fn physical_memory() -> u64 {
    objc2_foundation::NSProcessInfo::processInfo().physicalMemory()
}

impl Browser {
    /// Puts to sleep what the sleeper says is due, then re-arms its timer.
    pub(crate) fn run_sleeper(&self) {
        let due = self.pages.borrow_mut().due();
        self.sleep(due);
        self.arm_sleeper();
    }

    pub(crate) fn sleep(&self, ids: Vec<Uuid>) {
        if !ids.is_empty() {
            eprintln!("onyx: putting {} tabs to sleep", ids.len());
        }
        let mut slept = false;
        for id in ids {
            let page = self.pages.borrow_mut().take(id);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
                // WebKit would keep this page's process cached for a while.
                onyx_engine_webkit::private::clear_web_process_cache(page.web_view());
                slept = true;
            }
        }
        // Sleeping rows are drawn dimmed, so redraw them.
        if slept {
            self.sidebar.reload();
        }
    }

    /// Puts every live tab to sleep except the one on screen (and its split).
    pub(crate) fn sleep_others(&self) {
        let ids = self.pages.borrow().sleepable();
        self.pages.borrow_mut().mark_hand_slept(&ids);
        self.sleep(ids);
        self.arm_sleeper();
    }

    /// Puts `id` to sleep; when it is the tab on screen, the previous (or neighbouring) tab takes
    /// the screen first.
    pub(crate) fn sleep_tab(&self, id: Uuid) {
        // A tab playing sound, using the camera, with an unsent form or an open sign-in pop-up
        // stays awake: say so instead of switching away for nothing.
        let live = self.pages.borrow().get(id).is_some();
        if live && !self.pages.borrow().sleepable_if_hidden(id) {
            self.toast("This tab is busy (sound, camera, a form or a pop-up), so it stays awake.");
            return;
        }
        // A background tab sleeps right away; only the shown one waits for the switch away.
        self.pages.borrow_mut().mark_hand_slept(&[id]);
        if self.controller.borrow().selected() != Some(id) {
            self.sleep(vec![id]);
            self.arm_sleeper();
            return;
        }
        {
            self.controller.borrow_mut().select_other_than(id);
            if self.controller.borrow().selected() == Some(id) {
                return;
            }
        }
        // After the controller's own events (queued first), so the selection has moved on.
        let me = self.id;
        DispatchQueue::main().exec_async(move || {
            if let Some(b) = crate::features::window::find(me) {
                b.sleep(vec![id]);
                b.arm_sleeper();
            }
        });
    }

    /// Whether `tab` has a live page in this window.
    pub(crate) fn is_awake(&self, tab: Uuid) -> bool {
        self.pages.borrow().get(tab).is_some()
    }

    /// Whether `tab` may be put to sleep by hand: awake, not in the split on screen, not
    /// protected. The tab on screen counts: another tab takes its place first.
    pub(crate) fn can_sleep(&self, tab: Uuid) -> bool {
        self.pages.borrow().sleepable_if_hidden(tab)
    }

    fn arm_sleeper(&self) {
        let generation = self.timer_gen.get() + 1;
        self.timer_gen.set(generation);
        let Some(wait) = self.pages.borrow().next_wait() else {
            return;
        };
        let when =
            DispatchTime::try_from(Duration::from_secs_f64(wait)).unwrap_or(DispatchTime::NOW);
        let me = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) =
                crate::features::window::find(me).filter(|b| b.timer_gen.get() == generation)
            {
                b.run_sleeper();
            }
        });
    }

    /// The system says memory is short.
    pub fn on_memory_pressure(&self, level: Level) {
        for f in crate::features::FEATURES {
            f.on_memory_pressure(&self.cx);
        }
        let ids = self.pages.borrow_mut().on_pressure(level);
        eprintln!(
            "onyx: memory pressure ({level:?}), sleeping {} tabs",
            ids.len()
        );
        self.sleep(ids);
        self.arm_sleeper();
    }

    /// Onyx went to the background.
    pub fn on_background(&self) {
        let ids = self.pages.borrow_mut().on_background();
        self.sleep(ids);
        self.arm_sleeper();
    }
}

thread_local! {
    static PRESSURE: RefCell<Option<DispatchRetained<DispatchSource>>> = const { RefCell::new(None) };
}

/// Forwards the system's memory-pressure warnings to the sleeper.
pub fn watch_memory_pressure() {
    let mask = dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_WARN.0
        | dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0;
    // SAFETY: a memory-pressure source takes no handle; the mask holds memory-pressure flags;
    // the main queue outlives the source.
    let source = unsafe {
        DispatchSource::new(
            &raw const _dispatch_source_type_memorypressure as *mut _,
            0,
            mask as usize,
            Some(DispatchQueue::main()),
        )
    };
    source.set_event_handler_f(on_memory_pressure);
    source.resume();
    PRESSURE.with(|p| *p.borrow_mut() = Some(source));
}

extern "C" fn on_memory_pressure(_context: *mut std::ffi::c_void) {
    let data = PRESSURE.with(|p| p.borrow().as_ref().map_or(0, |s| s.data()));
    let critical = data
        & dispatch_source_memorypressure_flags_t::DISPATCH_MEMORYPRESSURE_CRITICAL.0 as usize
        != 0;
    for b in crate::features::window::windows() {
        b.on_memory_pressure(if critical {
            Level::Critical
        } else {
            Level::Warning
        });
    }
}
