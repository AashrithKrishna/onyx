//! Selecting an asleep tab brings its real page up within 2.5 s: the cover goes, the page is in
//! the window and has loaded its own content (not the picture). Same space, another space,
//! and a tab that was the front tab of its space.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use uuid::Uuid;

use super::steps::{b, cmd, ctl, eval, got, open, switch_to};
use super::*;

thread_local! {
    static HOME: Cell<Option<Uuid>> = const { Cell::new(None) };
    static TABS: RefCell<Vec<Uuid>> = const { RefCell::new(Vec::new()) };
    static AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn tab(i: usize) -> Uuid {
    TABS.with(|t| t.borrow()[i])
}

fn sleep_all() {
    for t in TABS.with(|t| t.borrow().clone()) {
        if b().shown() != Some(t) {
            b().sleep(vec![t]);
        }
    }
}

/// Selects tab `i` (asleep) and, in the next step, expects its real page within 2.5 s.
fn wake_case(label: &'static str, i: usize, title: &'static str) -> Vec<Step> {
    wake_case_with(label, i, title, false)
}

/// `warmed`: the coordinator's Live rung made the page (`page_for`, not attached) before the click.
fn wake_case_with(label: &'static str, i: usize, title: &'static str, warmed: bool) -> Vec<Step> {
    let mut v = Vec::new();
    if warmed {
        v.push(step("wake", "warm it behind the scenes", 3500, move || {
            sleep_all();
            let _ = b().page_for(tab(i));
            pass("made, not attached")
        }));
    }
    v.extend(vec![
        step("wake", label, 100, move || {
            if !warmed {
                sleep_all();
                if b().is_awake(tab(i)) {
                    return fail("the tab did not sleep");
                }
            }
            AT.set(Some(Instant::now()));
            cmd(&format!("select:{}", tab(i)));
            pass("selected")
        }),
        step("wake", "its real page is up: no cover, in the window, its own content", 500, move || {
            let br = b();
            let late = AT.get().is_some_and(|t| t.elapsed() > Duration::from_millis(2500));
            // The answer to the previous try's question (the script is asynchronous).
            let said = got("wake title");
            eval("wake title", "document.title + '|' + document.readyState");
            let live = br.shown_page().is_some_and(|p| p.ns_view().window().is_some() && !p.ns_view().isHidden());
            let ok = !late && live && br.covering.get().is_none() && br.cover.isHidden() && said.starts_with(&format!("{title}|complete"));
            if ok {
                shot(&format!("wake-{label}").replace([' ', ','], "-"));
            }
            expect(ok, format!("{title} live after {:?}", AT.get().map(|t| t.elapsed())), format!("late {late} live {live} shown {:?} covering {:?} answer {:?}", br.shown(), br.covering.get(), said))
        })
        .retry(6),
    ]);
    v
}

/// A swipe to the next space whose front tab is asleep, with no spare web view waiting. `land`
/// is when (ms after the lift) the strip lands (`settle_now`); `None`: it never does.
fn swipe_case(label: &'static str, land: Option<u64>) -> Vec<Step> {
    vec![
        step("wake", label, 100, move || {
            crate::features::pager::settle_now();
            // Start on the space just before this section's own (earlier sections add spaces),
            // so the swipe lands on WakeSp.
            let start = {
                let ctl = ctl();
                let c = ctl.borrow();
                let spaces: Vec<(Uuid, bool)> =
                    c.tree().ordered_spaces().iter().map(|s| (s.id, s.name == "WakeSp")).collect();
                let at = spaces.iter().position(|s| s.1).unwrap_or(1);
                spaces.get(at.saturating_sub(1)).map(|s| s.0).expect("space")
            };
            let _ = ctl().borrow_mut().switch_space(start);
            crate::features::pager::settle_now();
            sleep_all();
            // The tab the swipe lands on is asleep and has no spare to use.
            b().spares.borrow_mut().clear();
            let Some(rows) = super::swipe::outline() else { return fail("no tab list") };
            AT.set(Some(Instant::now()));
            super::with(|r| r.strs.remove("wake title"));
            let _ = super::swipe::send(super::swipe::centre(&rows), -24.0, 0.0);
            if let Some(ms) = land {
                crate::later(ms, crate::features::pager::settle_now);
            }
            pass(format!("swiped, moving {}, spares {}", crate::features::pager::is_moving(), b().spares.borrow().len()))
        }),
        step("wake", "the page of the space it landed on is up before the cover's 4 s", 400, move || {
            let br = b();
            let front = ctl().borrow().selected();
            let late = AT.get().is_some_and(|t| t.elapsed() > Duration::from_millis(3900));
            let said = got("wake title");
            eval("wake title", "document.title + '|' + document.readyState");
            let ok = front.is_some_and(|f| TABS.with(|t| t.borrow().contains(&f)))
                && br.covering.get().is_none()
                && said.ends_with("|complete")
                && said.starts_with("Wk");
            expect(
                ok && !late,
                format!("{said} live after {:?}", AT.get().map(|t| t.elapsed())),
                format!("late {late} covering {:?} said {said:?} shown {:?} moving {}", br.covering.get(), br.shown(), crate::features::pager::is_moving()),
            )
        })
        .retry(14),
    ]
}

/// Kills the web process of a hidden live page, then shows it.
fn crash_case() -> Vec<Step> {
    vec![
        step("wake", "a live tab is shown", 2500, || {
            let _ = ctl().borrow_mut().select(tab(1));
            pass("shown")
        }),
        step("wake", "kill its web process behind another tab", 2500, || {
            let _ = ctl().borrow_mut().select(tab(2));
            let page = b().pages.borrow().get(tab(1));
            let Some(page) = page else { return fail("the tab has no page") };
            let Some(pid) = onyx_engine_webkit::private::web_process_identifier(page.web_view()) else {
                return fail("no web process id");
            };
            // SAFETY: signals a WebContent process this test owns.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            pass(format!("killed {pid}"))
        }),
        step("wake", "show the crashed tab", 100, || {
            AT.set(Some(Instant::now()));
            super::with(|r| r.strs.remove("wake title"));
            cmd(&format!("select:{}", tab(1)));
            pass("selected")
        }),
        step("wake", "it is a live page, not blank", 500, || {
            let said = got("wake title");
            eval("wake title", "document.title + '|' + document.readyState");
            let ok = said == "Wk2|complete" && b().covering.get().is_none();
            expect(ok, format!("{said} after {:?}", AT.get().map(|t| t.elapsed())), format!("said {said:?} after {:?}", AT.get().map(|t| t.elapsed())))
        })
        .retry(12),
    ]
}

/// A second window opened while the selected tab is asleep: what a relaunch does (an empty
/// window, a picture, the page made on the next turn).
fn second_window_case() -> Vec<Step> {
    thread_local! { static W2: RefCell<Option<std::rc::Rc<crate::features::window::Browser>>> = const { RefCell::new(None) }; }
    vec![
        step("wake", "the selected tab sleeps and a second window opens on it", 100, || {
            let _ = ctl().borrow_mut().select(tab(0));
            b().sleep(vec![tab(0)]);
            if b().is_awake(tab(0)) {
                return fail("the tab did not sleep");
            }
            AT.set(Some(Instant::now()));
            let w = crate::features::window::open_window(crate::features::window::SyncKind::Synced, None);
            let ok = w.is_some();
            W2.with(|x| *x.borrow_mut() = w);
            expect(ok, "opened", "no window")
        }),
        step("wake", "the second window shows the live page, not its picture", 400, || {
            let w = W2.with(|x| x.borrow().clone());
            let Some(w) = w else { return fail("no second window") };
            let live = w.shown_page().is_some_and(|p| p.ns_view().window().is_some());
            let ok = live && w.covering.get().is_none() && w.shown() == Some(tab(0));
            if ok {
                w.window.close();
            }
            expect(
                ok,
                format!("live after {:?}", AT.get().map(|t| t.elapsed())),
                format!("live {live} covering {:?} shown {:?}", w.covering.get(), w.shown()),
            )
        })
        .retry(10),
    ]
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![
        step("wake", "no welcome tour in the way", 100, || {
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            pass("clear")
        }),
        step("wake", "three pages at home, three in a new space", 3000, || {
            HOME.set(Some(ctl().borrow().current_space()));
            for n in 1..=3 {
                let t = open(&format!("/p?t=Wk{n}"), &format!("Wk{n}"));
                TABS.with(|x| x.borrow_mut().push(t));
            }
            let _ = ctl().borrow_mut().new_space("WakeSp", "", "#336699", false);
            for n in 4..=6 {
                let t = open(&format!("/p?t=Wk{n}"), &format!("Wk{n}"));
                TABS.with(|x| x.borrow_mut().push(t));
            }
            pass("opened")
        }),
        step("wake", "back to the first space", 2500, || {
            switch_to(HOME.get().expect("home"));
            pass("home")
        }),
    ];
    v.extend(wake_case("same space", 0, "Wk1"));
    v.extend(wake_case("same space, second", 1, "Wk2"));
    v.extend(wake_case("other space", 4, "Wk5"));
    v.extend(wake_case("other space front tab", 5, "Wk6"));
    v.extend(wake_case("back home", 2, "Wk3"));
    v.extend(wake_case_with("warmed by the coordinator", 0, "Wk1", true));
    v.extend(wake_case_with("warmed, other space", 4, "Wk5", true));
    v.extend(swipe_case("swipe to a space with an asleep front tab, landing at 400 ms", Some(400)));
    v.extend(swipe_case("same, and the strip never lands", None));
    v.extend(crash_case());
    v.extend(second_window_case());
    // The saved picture must be as sharp as the screen draws it (1.3.3 saved it at half size).
    v.push(step("wake", "the saved picture is at the page area's device-pixel size", 300, || {
        let br = b();
        let want = br.content.bounds().size.width * br.window.backingScaleFactor();
        let t = tab(0);
        let got_px = br.snapshot_picture(t).map(|i| i.size().width).unwrap_or(0.0);
        expect(got_px >= want * 0.95, format!("{got_px} px wide, page area {want} px"), format!("picture {got_px} px wide, page area {want} px"))
    }));
    v.push(step("wake", "no healthy wake needed the stuck-page reload", 100, || {
        let n = crate::features::page_area::STUCK_WAKES.with(|n| n.get());
        expect(n == 0, "none", format!("{n} woken pages were reloaded by the safety net"))
    }));
    v.push(step("wake", "close the test tabs", 300, || {
        for t in TABS.with(|t| t.borrow().clone()) {
            let _ = ctl().borrow_mut().close(t);
        }
        switch_to(HOME.get().expect("home"));
        pass("closed")
    }));
    v
}
