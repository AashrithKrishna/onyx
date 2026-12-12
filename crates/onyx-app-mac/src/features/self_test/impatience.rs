//! The impatience counters: wakes, quick leaves and reloads are counted locally, shown on the
//! Privacy page and deleted with the usage history.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use uuid::Uuid;

use super::steps::{b, cmd, cx, open};
use super::*;

thread_local! {
    static TABS: RefCell<Vec<Uuid>> = const { RefCell::new(Vec::new()) };
    static LEFT: Cell<Option<Instant>> = const { Cell::new(None) };
    static WOKE_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn t(i: usize) -> Uuid {
    TABS.with(|x| x.borrow()[i])
}

fn live(i: usize) -> bool {
    b().is_awake(t(i))
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    for n in 1..=4 {
        v.push(step("impatience", "open one of four local pages", 700, move || {
            let id = open(&format!("/p?t=Warm{n}"), &format!("Warm{n}"));
            TABS.with(|x| x.borrow_mut().push(id));
            pass("opened")
        }));
    }
    v.extend(impatience());
    v
}

/// Whether any label under `v` holds `needle`.
fn has_text(v: &objc2_app_kit::NSView, needle: &str) -> bool {
    if let Some(f) = v.downcast_ref::<objc2_app_kit::NSTextField>()
        && f.stringValue().to_string().contains(needle)
    {
        // Scroll the card into view for the picture.
        v.scrollRectToVisible(objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(0.0, -400.0),
            objc2_foundation::NSSize::new(v.bounds().size.width, v.bounds().size.height + 800.0),
        ));
        return true;
    }
    v.subviews().iter().any(|s| has_text(&s, needle))
}

fn counters() -> onyx_browser::impatience::Counters {
    crate::features::impatience::counters(&cx())
}

fn impatience() -> Vec<Step> {
    let mut v = Vec::new();
    v.push(step("impatience", "start from no counters", 300, || {
        let c = cx();
        crate::features::impatience::delete(&c.data_dir);
        let n = counters().wakes;
        expect(n == 0, "empty", format!("{n} wakes before the test"))
    }));
    // A patient wake: select a sleeping tab and wait for its page.
    v.push(step("impatience", "select a sleeping tab and let it come back", 300, || {
        cmd(&format!("select:{}", t(0)));
        pass("away from the tab")
    }));
    v.push(step("impatience", "put the second tab to sleep", 600, || {
        b().sleep(vec![t(1)]);
        expect(!live(1), "asleep", "still awake")
    }).retry(3));
    v.push(step("impatience", "wake it", 200, || {
        WOKE_AT.set(Some(Instant::now()));
        cmd(&format!("select:{}", t(1)));
        pass("selected")
    }));
    v.push(
        step("impatience", "the wake and its time are counted", 600, || {
            let c = counters();
            let ms = c.wake_ms.last().copied().unwrap_or(0.0);
            expect(
                c.wakes >= 1 && ms > 0.0 && ms < 15_000.0,
                format!("{} wake(s), last {ms:.0} ms", c.wakes),
                format!("{} wakes, wake times {:?}", c.wakes, c.wake_ms),
            )
        })
        .retry(8),
    );
    v.push(step("impatience", "a reload right after the wake is counted", 500, || {
        b().reload_or_stop();
        let n = counters().reloads_after_wake;
        expect(n >= 1, format!("{n} reload(s)"), "no reload counted")
    }));
    // An impatient one: wake and leave at once.
    v.push(step("impatience", "away again", 300, || {
        cmd(&format!("select:{}", t(0)));
        pass("away")
    }));
    v.push(step("impatience", "sleep it again", 600, || {
        b().sleep(vec![t(1)]);
        expect(!live(1), "asleep", "still awake")
    }).retry(3));
    v.push(step("impatience", "wake it and leave within two seconds", 250, || {
        cmd(&format!("select:{}", t(1)));
        LEFT.set(Some(Instant::now()));
        pass("woken")
    }));
    v.push(step("impatience", "leave before it came back", 700, || {
        cmd(&format!("select:{}", t(0)));
        pass("left")
    }));
    v.push(
        step("impatience", "the quick leave is counted", 400, || {
            let n = counters().quick_leaves;
            let took = LEFT.get().map_or(0.0, |i| i.elapsed().as_secs_f64());
            expect(n >= 1, format!("{n} quick leave(s)"), format!("{n} quick leaves, {took:.1} s after the wake"))
        })
        .retry(2),
    );
    v.push(step("impatience", "the file holds counters only, no tab ids", 300, || {
        let c = cx();
        let text = std::fs::read_to_string(c.data_dir.join(onyx_browser::impatience::FILE)).unwrap_or_default();
        let leaked = TABS.with(|x| x.borrow().iter().any(|i| text.contains(&i.to_string())));
        expect(!text.is_empty() && !leaked, "saved, no ids", format!("file {} bytes, leaked {leaked}", text.len()))
    }));
    v.push(step("impatience", "the Privacy page shows the counters", 800, || {
        crate::features::settings_ui::window::open_on(onyx_settings::Tab::Privacy);
        if let Some(view) = crate::features::settings_ui::window::content_view() {
            let dir = with(|r| r.dir.clone());
            if !has_text(&view, "Waking tabs") {
                return fail("no Waking tabs card on the Privacy page");
            }
            super::snap::view(&view, &dir.join("settings-privacy-waking.png"));
        }
        pass("shot settings-privacy-waking")
    }));
    v.push(step("impatience", "delete usage history clears the counters", 300, || {
        let c = cx();
        crate::features::usage_trace::delete_history(&c);
        let file = c.data_dir.join(onyx_browser::impatience::FILE);
        let n = counters().wakes;
        expect(!file.exists() && n == 0, "cleared", format!("file exists {}, {n} wakes", file.exists()))
    }));
    v
}
