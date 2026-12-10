//! Spaces the user is not on take no memory: leave space A and its non-front tabs sleep while
//! the front tab stays (the space is hot); after the hot window everything sleeps; a kept-awake
//! space keeps all; going back to a cold space shows its page within 4 s.

use std::time::Instant;

use uuid::Uuid;

use super::steps::{b, ctl, open, switch_to};
use super::*;
use crate::features::sleeper::{coord, force_budget, tick};

thread_local! {
    static A: std::cell::RefCell<Vec<Uuid>> = const { std::cell::RefCell::new(Vec::new()) };
    static C: std::cell::RefCell<Vec<Uuid>> = const { std::cell::RefCell::new(Vec::new()) };
    static HOME: std::cell::Cell<Option<Uuid>> = const { std::cell::Cell::new(None) };
    static SPACE_A: std::cell::Cell<Option<Uuid>> = const { std::cell::Cell::new(None) };
    static SPACE_C: std::cell::Cell<Option<Uuid>> = const { std::cell::Cell::new(None) };
    static SPINNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static T0: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

fn ids(v: &'static std::thread::LocalKey<std::cell::RefCell<Vec<Uuid>>>) -> Vec<Uuid> {
    v.with(|x| x.borrow().clone())
}

fn make_space(name: &str, tabs: &'static std::thread::LocalKey<std::cell::RefCell<Vec<Uuid>>>) -> Uuid {
    let s = ctl().borrow_mut().new_space(name, "🧪", "#336699", false).expect("space");
    for n in 1..=3 {
        let t = open(&format!("/p?t={name}{n}"), &format!("{name}{n}"));
        tabs.with(|x| x.borrow_mut().push(t));
    }
    s
}

fn dbg(space: Uuid, t: &[Uuid]) -> String {
    let now = crate::features::sleeper::now();
    coord(|c| format!("temp={:?} rungs={:?}", c.temperature(space, now), t.iter().map(|x| c.rung(*x)).collect::<Vec<_>>())).unwrap_or_default()
}

pub fn steps() -> Vec<Step> {
    vec![
        step("space memory", "a space with three pages; leaving it makes it hot", 1500, || {
            HOME.set(Some(ctl().borrow().current_space()));
            force_budget(100_000.0, 0.5); // memory pressure plays no part here
            coord(|c| c.set_hot_secs(4.0));
            SPACE_A.set(Some(make_space("SmA", &A)));
            pass("made A")
        }),
        step("space memory", "show each page of A so all three are live", 800, || {
            for t in ids(&A) {
                super::steps::cmd(&format!("select:{t}"));
            }
            pass("selected")
        }),
        step("space memory", "A's front page is live", 800, || {
            let live = b().is_awake(ids(&A)[2]);
            expect(live, "front live", "front page not live")
        })
        .retry(10),
        step("space memory", "leave A; it is hot", 300, || {
            switch_to(HOME.get().expect("home"));
            let _ = tick();
            pass("left A")
        }),
        step("space memory", "A's non-front tabs sleep, the front tab stays while A is hot", 1500, || {
            let _ = tick();
            let t = ids(&A);
            let front_awake = b().is_awake(t[2]);
            let others_asleep = !b().is_awake(t[0]) && !b().is_awake(t[1]);
            expect(
                front_awake && others_asleep,
                "front tab awake, the other two asleep",
                format!("front awake={front_awake} others asleep={others_asleep} {} front={:?} sel={:?} ids={t:?}", dbg(SPACE_A.get().unwrap(), &t), t[2], ctl().borrow().selected_in(SPACE_A.get().unwrap())),
            )
        })
        .retry(2),
        step("space memory", "after the hot window A is fully asleep", 3000, || {
            let _ = tick();
            let any = ids(&A).iter().any(|t| b().is_awake(*t));
            expect(!any, "all three asleep", "a tab of the cold space is still awake")
        })
        .retry(10),
        step("space memory", "back in the cold space its page is live within 4 s", 300, || {
            T0.set(Some(Instant::now()));
            switch_to(SPACE_A.get().expect("A"));
            pass("switched")
        }),
        step("space memory", "the front tab wakes", 300, || {
            let t = ids(&A);
            let covered_spinner = b().covering.get() == Some(t[2])
                && crate::features::layout::tab_status::row(t[2]).loading;
            if covered_spinner {
                SPINNER.set(true);
            }
            let live = b().is_awake(t[2]);
            let ms = T0.get().map(|i| i.elapsed().as_millis()).unwrap_or(0);
            expect(
                live && ms < 4000 && !SPINNER.get(),
                format!("live after {ms} ms, no spinner on the row while covered"),
                format!("live={live} after {ms} ms, spinner while covered={}", SPINNER.get()),
            )
        })
        .retry(12),
        step("space memory", "a kept-awake space keeps all its tabs", 1500, || {
            let home = HOME.get().expect("home");
            switch_to(home);
            let c = make_space("SmC", &C);
            SPACE_C.set(Some(c));
            let _ = ctl().borrow_mut().set_space_keep_awake(c, true);
            let _ = home;
            pass("made C, kept awake")
        }),
        step("space memory", "C's front page is live", 800, || {
            let live = b().is_awake(ids(&C)[2]);
            expect(live, "front live", "front page not live")
        })
        .retry(10),
        step("space memory", "leave C", 300, || {
            switch_to(HOME.get().expect("home"));
            let _ = tick();
            pass("left C")
        }),
        step("space memory", "kept-awake tabs stay awake after the hot window", 16000, || {
            let _ = tick();
            let front = ids(&C)[2];
            let live = b().is_awake(front);
            let kept = coord(|c| c.temperature(SPACE_C.get().expect("C"), crate::features::sleeper::now()) == onyx_browser::coordinator::Temp::Current).unwrap_or(false);
            expect(live && kept, "the kept-awake space is Current and its page is live", format!("live={live} current={kept}"))
        }),
    ]
}
