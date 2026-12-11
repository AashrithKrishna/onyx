//! Intent: pointer, swipe and keyboard hints warm one hidden tab ahead of the click. A press
//! reloads a sleeping tab behind its picture and the selection that follows counts as a hit with
//! a head start; a second hint cools the first (one warm tab at a time); a budget with no room
//! refuses; a decelerating pointer thaws a frozen tab; a swipe's first movements wake the target
//! space's front tab and a reversal cools it; Ctrl held, the switcher and typed letters name
//! their tabs; outcomes land in the usage trace as hashed events.

use std::cell::RefCell;

use onyx_browser::coordinator::Rung;
use onyx_browser::intent::{Kind, RowRect};
use uuid::Uuid;

use super::steps::{b, ctl, open, switch_to};
use super::*;
use crate::features::intent as it;
use crate::features::sleeper::{coord, force_budget, now, rung_changed};

thread_local! {
    static TABS: RefCell<Vec<Uuid>> = const { RefCell::new(Vec::new()) };
    static OTHER: RefCell<Option<(Uuid, Uuid)>> = const { RefCell::new(None) };
    static HOME: std::cell::Cell<Option<Uuid>> = const { std::cell::Cell::new(None) };
}

fn t(i: usize) -> Uuid {
    TABS.with(|x| x.borrow()[i])
}

fn select(id: Uuid) {
    let _ = ctl().borrow_mut().select(id);
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    for n in 0..7 {
        v.push(step("intent", "open a page", 700, move || {
            if n == 0 {
                it::reset();
                force_budget(100_000.0, 0.0);
                HOME.set(Some(super::steps::space()));
            }
            let id = open(&format!("/p?t=In{n}"), &format!("In{n}"));
            TABS.with(|x| x.borrow_mut().push(id));
            pass("opened")
        }));
    }
    v.extend(vec![
        step("intent", "tabs 0-3 asleep, tab 4 frozen, tab 6 on screen", 300, || {
            // Also clears any memory-pressure hold a busy Mac set since the first step.
            force_budget(100_000.0, 0.0);
            b().page_for(t(4));
            for i in 0..4 {
                b().sleep(vec![t(i)]);
                coord(|c| c.set_rung(t(i), Rung::Asleep, now()));
            }
            coord(|c| c.set_rung(t(4), Rung::Frozen, now()));
            rung_changed(t(4));
            let asleep = (0..4).all(|i| !b().is_awake(t(i)));
            expect(asleep, "asleep", "a tab stayed awake")
        }),
        step("intent", "a press on a sleeping row reloads it behind its picture, not attached", 300, || {
            it::press(&b(), t(0));
            let w = it::warm_now();
            let attached = b().shown() == Some(t(0));
            expect(
                w.is_some_and(|w| w.tab == t(0) && w.kind == Kind::Press) && b().is_awake(t(0)) && !attached,
                "warm and awake, not shown",
                format!("warm {w:?}, awake {}", b().is_awake(t(0))),
            )
        }),
        step("intent", "select it", 400, || {
            select(t(0));
            pass("selected")
        }),
        step("intent", "that was a hit with a head start", 300, || {
            let c = it::counts(Kind::Press);
            expect(
                c.hits == 1 && c.mean_head_start_ms() >= 250.0 && it::warm_now().is_none(),
                format!("hit, head start {:.0} ms", c.mean_head_start_ms()),
                format!("{c:?}"),
            )
        }),
        step("intent", "a second hint cools the first: one warm tab at a time", 400, || {
            // The habit's pick is kept awake by the coordinator and never cooled: clear it.
            coord(|c| c.set_predicted_next(None));
            for i in [1, 2, 3] {
                b().sleep(vec![t(i)]);
                coord(|c| c.set_rung(t(i), Rung::Asleep, now()));
            }
            it::hint(&b(), t(1), Kind::Hover);
            let first = b().is_awake(t(1));
            it::hint(&b(), t(2), Kind::Hover);
            let c = it::counts(Kind::Hover);
            expect(
                first && !b().is_awake(t(1)) && b().is_awake(t(2)) && c.misses == 1 && c.warmed == 2,
                "first went back to sleep, second is warm, one miss",
                format!("first awake {}, second awake {}, {c:?}", b().is_awake(t(1)), b().is_awake(t(2))),
            )
        }),
        step("intent", "no room in the budget: no warm", 300, || {
            it::pressure(); // cools tab 2
            force_budget(1.0, 0.0);
            it::hint(&b(), t(3), Kind::Press);
            let warm = it::warm_now();
            force_budget(100_000.0, 0.0);
            expect(
                warm.is_none() && !b().is_awake(t(3)) && !b().is_awake(t(2)),
                "refused, and pressure cooled the warm tab",
                format!("warm {warm:?}"),
            )
        }),
        step("intent", "a decelerating pointer thaws a frozen tab", 300, || {
            // Fourteen 30-point rows; tab 4 is row 11. The pointer reaches from row 1 to row 11.
            let mut ids: Vec<Uuid> = (0..14).map(|_| Uuid::new_v4()).collect();
            ids[11] = t(4);
            let rows: Vec<RowRect> = ids
                .iter()
                .enumerate()
                .map(|(i, id)| RowRect { id: *id, x: 0.0, y: 30.0 * i as f64, w: 200.0, h: 30.0 })
                .collect();
            let (y0, y1, dur) = (45.0, 30.0 * 11.0 + 15.0, 600.0);
            let mut x = 0.0;
            while x <= dur {
                let u = x / dur;
                let m = u * u * u * (10.0 - 15.0 * u + 6.0 * u * u);
                it::pointer_at(&b(), 1.0e6 + x, 60.0, y0 + (y1 - y0) * m, None, || rows.clone());
                x += 12.0;
            }
            let w = it::warm_now();
            let frozen = crate::features::sleeper::status(t(4), true).is_some();
            expect(
                w.is_some_and(|w| w.tab == t(4) && w.kind == Kind::Approach) && !frozen,
                "approach thawed the frozen tab",
                format!("warm {w:?}, still frozen {frozen}"),
            )
        }),
        step("intent", "Ctrl held names the Ctrl+Tab target; typed letters name the top tab", 400, || {
            select(t(5));
            select(t(6));
            b().sleep(vec![t(5)]);
            coord(|c| c.set_rung(t(5), Rung::Asleep, now()));
            it::ctrl_held(&b());
            let ctrl = it::warm_now();
            let a = it::counts(Kind::CtrlTab).warmed;
            // Letters: the third with the same top tab is strong enough to reload a sleeper.
            b().sleep(vec![t(3)]);
            it::typed(&b(), "i", Some(t(3)));
            it::typed(&b(), "in", Some(t(3)));
            let early = b().is_awake(t(3));
            it::typed(&b(), "in3", Some(t(3)));
            let late = it::warm_now();
            expect(
                a == 1 && ctrl.is_some_and(|w| w.tab == t(5)) && !early && late.is_some_and(|w| w.tab == t(3) && w.kind == Kind::Typing),
                "ctrl and typing hints",
                format!("ctrl {ctrl:?} (warmed {a}), early awake {early}, late {late:?}"),
            )
        }),
        step("intent", "make a second space with an asleep front tab", 900, || {
            let home = HOME.get().expect("home");
            let s = ctl().borrow_mut().new_space("InSp", "🧪", "#336699", false).expect("space");
            let tab = open("/p?t=InOther", "InOther");
            OTHER.with(|o| *o.borrow_mut() = Some((s, tab)));
            switch_to(home);
            pass("made")
        }),
        step("intent", "the other space's front tab sleeps", 800, || {
            let (_, tab) = OTHER.with(|o| o.borrow().expect("other"));
            b().sleep(vec![tab]);
            coord(|c| c.set_rung(tab, Rung::Asleep, now()));
            // Whatever was warm is cooled so the swipe's is the one warm tab.
            it::pressure();
            expect(!b().is_awake(tab), "asleep", "still awake")
        }),
        step("intent", "mid-swipe a sleeping target is not reloaded", 300, || {
            let (s, _) = OTHER.with(|o| o.borrow().expect("other"));
            it::force_moving(true);
            it::swipe_begin();
            for o in [4.0, 12.0, 21.0, 33.0, 47.0] {
                it::swipe_track(o, |_| Some(s));
            }
            pass("tracked")
        }),
        step("intent", "no web view was made while the pager was moving", 400, || {
            let (_, tab) = OTHER.with(|o| o.borrow().expect("other"));
            let (w, awake) = (it::warm_now(), b().is_awake(tab));
            it::force_moving(false);
            expect(w.is_none() && !awake, "still asleep, nothing warm", format!("warm {w:?}, awake {awake}"))
        }),
        step("intent", "a frozen target is thawed by a swipe, after the frame", 300, || {
            let (s, tab) = OTHER.with(|o| o.borrow().expect("other"));
            b().page_for(tab);
            coord(|c| c.set_rung(tab, Rung::Frozen, now()));
            it::force_moving(true);
            it::swipe_begin();
            for o in [4.0, 12.0, 21.0, 33.0, 47.0] {
                it::swipe_track(o, |_| Some(s));
            }
            pass("tracked")
        }),
        step("intent", "the frozen target is warm", 400, || {
            let (_, tab) = OTHER.with(|o| o.borrow().expect("other"));
            let w = it::warm_now();
            let frozen = crate::features::sleeper::status(tab, true).is_some();
            expect(
                w.is_some_and(|w| w.tab == tab && w.kind == Kind::Swipe) && !frozen,
                "thawed",
                format!("warm {w:?}, frozen {frozen}"),
            )
        }),
        step("intent", "reversing the swipe cools it again", 300, || {
            let (s, _) = OTHER.with(|o| o.borrow().expect("other"));
            it::swipe_track(20.0, |_| Some(s));
            pass("reversed")
        }),
        step("intent", "the swipe's warm tab is frozen again", 400, || {
            let (_, tab) = OTHER.with(|o| o.borrow().expect("other"));
            it::force_moving(false);
            let frozen = crate::features::sleeper::status(tab, true) == Some(crate::features::sleeper::Status::Frozen);
            expect(it::warm_now().is_none() && frozen, "cooled", format!("warm {:?}, frozen {frozen}", it::warm_now()))
        }),
        step("intent", "warms and outcomes are in the usage trace as hashed ids", 300, || {
            let cx = super::steps::cx();
            let text = std::fs::read_to_string(cx.data_dir.join(onyx_browser::usage_trace::FILE)).unwrap_or_default();
            let recs = onyx_browser::usage_trace::parse(&text);
            let warms = recs.iter().filter(|r| matches!(r, onyx_browser::usage_trace::Record::Warm { .. })).count();
            let outs = recs.iter().filter(|r| matches!(r, onyx_browser::usage_trace::Record::Outcome { .. })).count();
            let leaked = TABS.with(|x| x.borrow().iter().any(|i| text.contains(&i.to_string())));
            let total = it::total();
            eprintln!(
                "onyx intent: warmed {} hit {} miss {} (hit {:.0}%, false {:.0}%), mean head start {:.0} ms",
                total.warmed,
                total.hits,
                total.misses,
                total.hit_rate() * 100.0,
                total.false_rate() * 100.0,
                total.mean_head_start_ms()
            );
            expect(
                warms >= 3 && outs >= 2 && !leaked,
                format!("{warms} warms, {outs} outcomes, no raw ids"),
                format!("{warms} warms, {outs} outcomes, leaked {leaked}"),
            )
        }),
    ]);
    v
}
