//! Picture first, page second: a woken tab shows its last picture at once and swaps to the live
//! page only after its scroll place is back.

use std::cell::Cell;
use std::time::{Duration, Instant};

use super::steps::{b, ctl, eval, got, open};
use super::*;
use crate::features::page_area::LAST_REVEAL;

thread_local! {
    static WOKE_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// What the cover was in the first turn after the selection: (up, taking input).
    static MTIMES: Cell<[Option<u64>; 3]> = const { Cell::new([None; 3]) };
    static FIRST_TURN: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
}

const SCROLL: &str = "scrollTo(0,3000);location.pathname+' y='+Math.round(scrollY)";

fn note_taken(i: usize) {
    let n = crate::features::page_area::SNAPS_TAKEN.with(|n| n.get());
    MTIMES.with(|m| {
        let mut a = m.get();
        a[i] = Some(n);
        m.set(a);
    });
}

fn tab() -> uuid::Uuid {
    id("picture tab").expect("the picture tab")
}

pub fn steps() -> Vec<Step> {
    vec![
        step("picture first", "no welcome tour in the way", 100, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            pass("clear")
        }),
        step("picture first", "open a long local page and scroll it", 2500, || {
            set_id("picture tab", open("/tall", "Tall"));
            pass("opened")
        }),
        step("picture first", "scroll down", 700, || {
            eval("pf scroll", SCROLL);
            pass("sent")
        }),
        step("picture first", "it scrolled", 500, || {
            let r = got("pf scroll");
            let ok = r.starts_with("/tall") && r.ends_with("y=3000");
            if !ok {
                // The page may not have been shown or laid out yet: ask again on the retry.
                eval("pf scroll", SCROLL);
            }
            expect(ok, "at 3000", format!("scrollY {r:?}"))
        })
        .retry(8),
        step("picture first", "switch away so the page is pictured, then sleep it", 1500, || {
            set_id("picture other", open("/p?t=Other", "Other"));
            pass("opened")
        }),
        step("picture first", "sleeping keeps a picture file on disk", 900, || {
            b().sleep(vec![tab()]);
            let br = b();
            let pages = br.pages.borrow();
            let file = pages.cache().snapshot_path(tab());
            expect(
                !b().is_awake(tab()) && file.is_some(),
                format!("asleep, picture at {file:?}"),
                format!("awake {}, picture file {file:?}", b().is_awake(tab())),
            )
        })
        .retry(4),
        step("picture first", "wake it", 100, || {
            WOKE_AT.with(|w| w.set(Some(Instant::now())));
            LAST_REVEAL.with(|l| l.set(None));
            FIRST_TURN.with(|f| f.set(None));
            let _ = ctl().borrow_mut().select(tab());
            // After the controller's own event (queued first): the first turn of the wake.
            dispatch2::DispatchQueue::main().exec_async(|| {
                let br = b();
                FIRST_TURN.with(|f| f.set(Some((br.covering.get() == Some(tab()) && !br.cover.isHidden(), br.cover.is_blocking()))));
                shot("picture-first-mid-wake");
            });
            pass("selected")
        }),
        step("picture first", "the cover was up and taking input in the first turn", 300, || {
            let r = FIRST_TURN.with(|f| f.get());
            expect(r == Some((true, true)), "up and taking input", format!("{r:?}"))
        }),
        step("picture first", "the page is back at its place before the cover goes, within 4 s", 3500, || {
            let r = LAST_REVEAL.with(|l| l.get());
            let Some((t, scroll, at)) = r else {
                return fail("the cover never started to come off");
            };
            let woke = WOKE_AT.with(|w| w.get()).unwrap_or(at);
            let took = at.duration_since(woke);
            let mut load = [0f64; 3];
            // SAFETY: fills up to 3 doubles.
            unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
            let mut table = format!("load average {:.1}; wake phases:", load[0]);
            let mut last = woke;
            for (label, t) in crate::features::page_area::WAKE_TRACE.with(|t| t.borrow().clone()) {
                let since = t.saturating_duration_since(woke).as_secs_f64() * 1000.0;
                let step = t.saturating_duration_since(last).as_secs_f64() * 1000.0;
                table.push_str(&format!(" [{since:.0} ms (+{step:.0}) {label}]"));
                last = last.max(t);
            }
            eprintln!("onyx: picture-first timing: {table}");
            expect(
                t == tab() && (scroll - 3000.0).abs() < 40.0 && took < Duration::from_secs(4),
                format!("scrollY {scroll} when the cover left, after {took:?}. {table}"),
                format!("tab {t}, scrollY {scroll}, after {took:?}"),
            )
        }),
        step("picture first", "the cover is gone and its picture freed", 300, || {
            let br = b();
            let gone = br.covering.get().is_none() && br.cover.isHidden() && br.cover.picture().is_none();
            shot("picture-first-after");
            eval("pf after", "String(scrollY)");
            expect(gone, "gone", format!("covering {:?}", br.covering.get()))
        }),
        step("picture first", "the live page is still at its place", 300, || {
            let r: f64 = got("pf after").parse().unwrap_or(-1.0);
            expect((r - 3000.0).abs() < 40.0, format!("scrollY {r}"), format!("scrollY {r}"))
        }),
        // Late load and scroll events of the wake land before the count starts.
        step("picture first", "settle: away", 1800, || {
            let _ = ctl().borrow_mut().select(id("picture other").expect("other"));
            pass("away")
        }),
        step("picture first", "settle: back", 1500, || {
            let _ = ctl().borrow_mut().select(tab());
            pass("back")
        }),
        step("picture first", "switch away: the first hide takes a picture", 1800, || {
            let _ = ctl().borrow_mut().select(id("picture other").expect("other"));
            pass("away")
        }),
        step("picture first", "count the pictures taken so far", 100, || {
            note_taken(0);
            let _ = ctl().borrow_mut().select(tab());
            pass("back")
        }),
        step("picture first", "away again with nothing changed", 1800, || {
            let _ = ctl().borrow_mut().select(id("picture other").expect("other"));
            pass("away")
        }),
        step("picture first", "an unchanged page is not pictured again", 100, || {
            note_taken(1);
            let m = MTIMES.with(|m| m.get());
            let _ = ctl().borrow_mut().select(tab());
            expect(m[0].is_some() && m[0] == m[1], "no new picture", format!("{m:?}"))
        }),
        step("picture first", "scroll the page as a person would", 500, || {
            eval("pf scroll2", "scrollTo(0,1000);dispatchEvent(new Event('wheel'));String(Math.round(scrollY))");
            pass("sent")
        }),
        step("picture first", "away after scrolling", 3000, || {
            let _ = ctl().borrow_mut().select(id("picture other").expect("other"));
            pass("away")
        }),
        step("picture first", "a scrolled page is pictured again", 1000, || {
            note_taken(2);
            let m = MTIMES.with(|m| m.get());
            expect(m[2] > m[1], "a new picture", format!("{m:?}, scroll answer {:?}", got("pf scroll2")))
        })
        .retry(6),
        step("picture first", "close the test tabs", 300, || {
            let _ = ctl().borrow_mut().close(tab());
            pass("closed")
        }),
    ]
}
