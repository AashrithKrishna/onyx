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
    // The saved picture must be as sharp as the screen draws it (1.3.3 saved it at half size).
    v.push(step("wake", "the saved picture is at the page area's device-pixel size", 300, || {
        let br = b();
        let want = br.content.bounds().size.width * br.window.backingScaleFactor();
        let t = tab(0);
        let got_px = br.snapshot_picture(t).map(|i| i.size().width).unwrap_or(0.0);
        expect(got_px >= want * 0.95, format!("{got_px} px wide, page area {want} px"), format!("picture {got_px} px wide, page area {want} px"))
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
