//! A bloated tab on screen sleeps while the screen is locked and wakes on unlock with its place
//! and text; it is left alone with a playing video, an open dialog or a POST result, and within
//! the 30 minute wait. The lock and the display sleep are simulated (the real notifications call
//! the same functions).

use std::cell::Cell;

use uuid::Uuid;

use super::steps::{b, ctl, eval, got, open};
use super::*;
use crate::features::active_restart as away;
use crate::features::page_area::restart;
use crate::features::sleeper::{coord, footprint, now};

thread_local! {
    static TAB: Cell<Option<Uuid>> = const { Cell::new(None) };
    static BEFORE: Cell<f64> = const { Cell::new(0.0) };
    static COUNTS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

fn pid_mb() -> f64 {
    b().shown_page()
        .and_then(|p| p.web_process_id())
        .and_then(onyx_engine_webkit::memory::footprint)
        .map_or(0.0, |x| x as f64 / 1_048_576.0)
}

fn tab() -> Uuid {
    TAB.get().expect("tab")
}

fn wanted() -> bool {
    coord(|c| c.restart_wanted(tab(), now())).flatten().is_some()
}

/// A leaky page that has loaded, been scrolled to 3000 with text in its field (`extra` runs
/// too), and grown by 700 MB, with the coordinator told its footprint.
fn bloated(label: &'static str, extra: &'static str, post: bool) -> Vec<Step> {
    let mut v = vec![
        step("active restart", label, 500, || {
            TAB.set(Some(open("/leak", "Leaky")));
            away::set_delay_ms(100);
            pass("opened")
        }),
        step("active restart", "  it has loaded", 500, || {
            let ready = got("ar ready") == "Leaky";
            eval("ar ready", "document.readyState == 'complete' ? document.title : ''");
            expect(ready, "loaded", "not loaded yet")
        })
        .retry(20),
    ];
    if post {
        v.push(step("active restart", "  its form is posted", 500, || {
            eval("ar post", "document.getElementById('f').submit(); 'sent'");
            pass("posted")
        }));
        v.push(
            step("active restart", "  the page it got is a POST result", 500, || {
                let posted = b().shown_page().is_some_and(|p| p.loaded_by_post());
                let ready = got("ar ready") == "Leaky";
                eval("ar ready", "document.readyState == 'complete' ? document.title : ''");
                expect(posted && ready, "posted and loaded", format!("posted {posted}, ready {ready}"))
            })
            .retry(30),
        );
    }
    v.extend([
        step("active restart", "  its fresh footprint is the baseline", 500, move || {
            footprint(tab(), pid_mb());
            eval("ar set", &format!("scrollTo(0,3000);document.getElementById('t').value='kept text';{extra};scrollY+'|'+document.title"));
            pass("baseline")
        }),
        step("active restart", "  the place and text are set", 500, || {
            let said = got("ar set");
            expect(said.starts_with("3000|Leaky"), said.clone(), format!("answer {said:?}"))
        })
        .retry(10),
        step("active restart", "  it grows by 700 MB", 500, || {
            eval("ar grow", "String(grow(700))");
            pass("growing")
        }),
        step("active restart", "  the coordinator wants it restarted", 1500, || {
            let grown = !got("ar grow").is_empty() && !got("ar grow").starts_with('<');
            let mb = pid_mb();
            BEFORE.set(mb);
            footprint(tab(), mb);
            expect(grown && mb > 500.0 && wanted(), format!("{mb:.0} MB, wanted"), format!("grown {grown}, {mb:.0} MB, wanted {}", wanted()))
        })
        .retry(8),
    ]);
    v
}

/// Locks the screen (or sleeps the display), waits, and expects the page to be left alone.
fn refused(label: &'static str, extra: &'static str, post: bool) -> Vec<Step> {
    let mut v = bloated(label, extra, post);
    v.extend([
        step("active restart", "  the screen locks", 100, || {
            COUNTS.set(restart::counts());
            away::set_locked(true);
            pass("locked")
        }),
        step("active restart", "  the tab is left awake", 3500, || {
            let kept = b().shown_page().is_some() && b().covering.get().is_none() && restart::counts() == COUNTS.get();
            expect(kept, "left awake", format!("page {}, covering {:?}, counts {:?}", b().shown_page().is_some(), b().covering.get(), restart::counts()))
        }),
        step("active restart", "  unlock and close", 300, || {
            away::set_locked(false);
            let _ = ctl().borrow_mut().close(tab());
            pass("closed")
        }),
    ]);
    v
}

pub fn steps() -> Vec<Step> {
    let mut v = bloated("a bloated tab opens", "0", false);
    v.extend([
        step("active restart", "the screen locks", 100, || {
            COUNTS.set(restart::counts());
            away::set_locked(true);
            pass("locked")
        }),
        step("active restart", "the tab sleeps behind its picture, its memory gone", 800, || {
            let (slept, _) = restart::counts();
            let asleep = b().shown_page().is_none() && b().covering.get() == Some(tab());
            expect(slept == COUNTS.get().0 + 1 && asleep, format!("slept at {:.0} MB", restart::last_mb()), format!("slept {slept}, no page {}, covering {:?}", b().shown_page().is_none(), b().covering.get()))
        })
        .retry(30),
        step("active restart", "the screen unlocks and the tab wakes at once", 200, || {
            shot("away-sleep-cover");
            away::set_locked(false);
            pass("unlocked")
        }),
        step("active restart", "its place, text and title are back, nothing covers, memory is small", 800, || {
            let said = got("ar after");
            eval("ar after", "scrollY+'|'+document.getElementById('t').value+'|'+document.title+'|'+(window.keep||[]).length");
            let after = pid_mb();
            let ok = said.starts_with("3000|kept text|Leaky|1") && b().covering.get().is_none() && after < BEFORE.get() * 0.5;
            if ok {
                eprintln!("ACTIVE SLEEP before {:.0} MB after {after:.0} MB", BEFORE.get());
            }
            expect(ok, format!("{said}, {:.0} -> {after:.0} MB", BEFORE.get()), format!("answer {said:?}, {after:.0} MB, covering {:?}", b().covering.get()))
        })
        .retry(30),
        step("active restart", "it grows again but the 30 minute wait holds (display sleep this time)", 500, || {
            footprint(tab(), 40.0);
            eval("ar grow", "String(grow(700))");
            pass("growing")
        }),
        step("active restart", "  wanted by size but not by the clock", 1500, || {
            footprint(tab(), pid_mb().max(600.0));
            COUNTS.set(restart::counts());
            away::set_display_asleep(true);
            pass(format!("wanted {}", wanted()))
        }),
        step("active restart", "  the tab is left awake", 3500, || {
            let kept = b().shown_page().is_some() && restart::counts() == COUNTS.get() && !wanted();
            expect(kept, "left awake", format!("page {}, counts {:?}", b().shown_page().is_some(), restart::counts()))
        }),
        step("active restart", "  the display wakes and the tab closes", 300, || {
            away::set_display_asleep(false);
            let _ = ctl().borrow_mut().close(tab());
            pass("closed")
        }),
    ]);
    v.extend(refused("a tab with muted media playing is not slept", "(()=>{const a=new Audio('data:audio/wav;base64,UklGRmQGAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YUAGAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA');a.muted=true;a.loop=true;document.body.appendChild(a);a.play()})()", false));
    v.extend(refused("a tab with an open dialog is not slept", "document.body.insertAdjacentHTML('beforeend','<dialog open>hi</dialog>')", false));
    v.extend(refused("a page loaded by POST is not slept", "0", true));
    // Unlocking before the sleep begins cancels it.
    v.extend(bloated("a bloated tab and an owner who unlocks at once", "0", false));
    v.extend([
        step("active restart", "  lock, then unlock before the sleep starts", 100, || {
            COUNTS.set(restart::counts());
            away::set_delay_ms(1500);
            away::set_locked(true);
            away::set_locked(false);
            pass("locked and unlocked")
        }),
        step("active restart", "  nothing slept", 3000, || {
            away::set_delay_ms(100);
            let kept = b().shown_page().is_some() && restart::counts() == COUNTS.get();
            let _ = ctl().borrow_mut().close(tab());
            expect(kept, "nothing slept", format!("counts {:?}", restart::counts()))
        }),
    ]);
    v
}
