//! The memory coordinator owns sleeping: with a tiny budget forced, six local pages are put to
//! sleep one at a time (staggered), never the tab on screen, a tab playing sound, a tab with
//! unsent typing or a split view's panes; waking a slept tab counts a fault; the Memory saving
//! level changes the budget.

use onyx_browser::coordinator::{Action, Rung, SaveLevel};
use uuid::Uuid;

use super::steps::{b, cmd, ctl, cx, eval, open};
use super::*;
use crate::features::sleeper::{coord, force_budget, footprint, physical_memory, tick};

thread_local! {
    static TABS: std::cell::RefCell<Vec<Uuid>> = const { std::cell::RefCell::new(Vec::new()) };
    static PLAN: std::cell::RefCell<Vec<Action>> = const { std::cell::RefCell::new(Vec::new()) };
    static FAULTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn tabs() -> Vec<Uuid> {
    TABS.with(|t| t.borrow().clone())
}

fn live(t: Uuid) -> bool {
    b().is_awake(t)
}

fn level_budget(level: &str) -> Option<f64> {
    crate::features::settings_ui::set(&cx(), "memory.saving_level", serde_json::json!(level));
    coord(|c| c.budget_mb())
}

pub fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    for n in 1..=6 {
        v.push(step("coordinator", "open one of six local pages", 700, move || {
            // The first plays sound (protected), the second gets real typing.
            let path = match n {
                1 => "/media".to_string(),
                2 => "/state".to_string(),
                _ => format!("/p?t=Co{n}"),
            };
            let t = open(&path, &format!("Co{n}"));
            TABS.with(|x| x.borrow_mut().push(t));
            pass("opened")
        }));
        if n == 1 {
            v.push(step("coordinator", "start the sound", 2500, || {
                // A page may not start sound without a click; the test has no click to give.
                if let Some(p) = b().shown_page() {
                    // SAFETY: WebKit configuration calls on the main thread.
                    unsafe {
                        p.web_view().configuration().setMediaTypesRequiringUserActionForPlayback(
                            objc2_web_kit::WKAudiovisualMediaTypes::empty(),
                        )
                    };
                }
                eval("co play", "(()=>{const a=document.getElementById('a');a.play();return 'played'})()");
                pass("asked")
            }));
            v.push(
                step("coordinator", "the first page reports sound playing", 600, || {
                    let playing = b().pages.borrow().get(tabs()[0]).is_some_and(|p| p.media().audio);
                    expect(playing, "audio reported", "the media page does not report audio")
                })
                .retry(8),
            );
        }
        if n == 2 {
            v.push(step("coordinator", "type into the second page", 1500, || {
                eval(
                    "co type",
                    "t.focus();t.value='typed';t.dispatchEvent(new Event('input',{bubbles:true}));'ok'",
                );
                pass("typed")
            }));
            v.push(
                step("coordinator", "the typed-in page is protected", 800, || {
                    let said = super::steps::got("co type");
                    if said != "ok" {
                        // The page was not ready: type again and look once more.
                        eval(
                            "co type",
                            "t.focus();t.value='typed';t.dispatchEvent(new Event('input',{bubbles:true}));'ok'",
                        );
                        return fail(format!("the script said {said:?}"));
                    }
                    let protected = !b().can_sleep(tabs()[1]);
                    expect(protected, "typing protects the tab", "the typed-in tab could be slept")
                })
                .retry(6),
            );
        }
    }
    v.push(step("coordinator", "split the last two", 1500, || {
        let t = tabs();
        cmd(&format!("select:{}", t[4]));
        cmd(&format!("split-with:{}", t[5]));
        let n = crate::features::split_view::split::group_len(&cx());
        expect(n == 2, "two panes", format!("{n} panes"))
    }));
    v.push(
        step("coordinator", "all six are tracked; a tiny budget plans staggered sleeps", 600, || {
            let t = tabs();
            let _ = tick(); // tracks the tabs and reads their flags
            // Leftover tabs from other sections count 1 MB, so only these six matter.
            coord(|c| {
                for id in c.ids() {
                    c.set_footprint(id, 1.0, 0.0);
                }
            });
            for id in &t {
                footprint(*id, 100.0);
            }
            // Shown + split pane + sound + typing = 400 MB of floor: both others must go.
            force_budget(450.0, 1.0);
            let plan = tick();
            // Every attempt adds to the plans seen so far (a retry's plan can be empty).
            PLAN.with(|p| p.borrow_mut().extend(plan.clone()));
            let all = PLAN.with(|p| p.borrow().clone());
            let tracked = coord(|c| t.iter().all(|id| c.rung(*id).is_some())).unwrap_or(false);
            let protected = [t[0], t[1], t[4], t[5]];
            let touched: Vec<Uuid> = all.iter().map(|a| a.id).collect();
            let hit_protected = protected.iter().any(|p| touched.contains(p));
            let mut ats: Vec<f64> = all.iter().map(|a| a.at).collect();
            ats.sort_by(f64::total_cmp);
            let one_at_a_time = ats.windows(2).all(|w| w[1] - w[0] >= 0.99);
            let sleeps = all.iter().all(|a| a.to == Rung::Asleep);
            let slept = [t[2], t[3]].iter().all(|x| !live(*x));
            expect(
                tracked
                    && !hit_protected
                    && one_at_a_time
                    && sleeps
                    && ((touched.contains(&t[2]) && touched.contains(&t[3])) || slept),
                format!("{} sleeps planned, 1 s apart, none for the shown, sound, typing or split tabs", all.len()),
                format!("tracked={tracked} protected hit={hit_protected} staggered={one_at_a_time} sleeps={sleeps} plans={all:?}"),
            )
        })
        .retry(3),
    );
    v.push(
        step("coordinator", "the sleeps happen, one by one, and only to the unprotected tabs", 5000, || {
            let t = tabs();
            let asleep = [t[2], t[3]].iter().all(|x| !live(*x));
            let awake = [t[0], t[1], t[4], t[5]].iter().all(|x| live(*x));
            let audio = b().pages.borrow().get(t[0]).is_some_and(|p| p.media().audio);
            expect(
                asleep && awake,
                format!("tabs 3 and 4 asleep, the rest awake (sound playing: {audio})"),
                format!("asleep(3,4)={asleep} awake(1,2,5,6)={awake}"),
            )
        })
        .retry(6),
    );
    v.push(step("coordinator", "select a slept tab", 1200, || {
        // The fault loop consumes the fault count when it adapts (once a minute, inside a tick):
        // run any due adaptation now, so the next one is a minute away from this wake.
        let _ = tick();
        FAULTS.with(|f| f.set(coord(|c| c.faults()).unwrap_or(0)));
        let t = tabs();
        // The Habits guess is woken ahead of time on purpose (no fault when it's right): pick
        // the slept tab that isn't the guess, and drop the guess so nothing wakes it first.
        let guess = coord(|c| c.predicted()).flatten();
        coord(|c| c.set_predicted_next(None));
        let evicted = |x: Uuid| coord(|c| c.evicted(x)).unwrap_or(false);
        let Some(slept) = [t[2], t[3]]
            .into_iter()
            .find(|x| !live(*x) && Some(*x) != guess && evicted(*x))
        else {
            let why: Vec<_> = [t[2], t[3]].iter().map(|x| (live(*x), evicted(*x), Some(*x) == guess)).collect();
            return fail(format!("no slept tab was evicted by the budget: (awake, evicted, guess) {why:?}"));
        };
        crate::features::sleeper::clear_background();
        cmd(&format!("select:{slept}"));
        pass("selected")
    }));
    v.push(
        step("coordinator", "waking a slept tab counts a fault", 600, || {
            let before = FAULTS.with(|f| f.get());
            let after = coord(|c| c.faults()).unwrap_or(0);
            let t = tabs();
            let rungs: Vec<_> = [t[2], t[3]].iter().map(|x| (coord(|c| c.rung(*x)).flatten(), live(*x))).collect();
            expect(after == before + 1, format!("faults {before} -> {after}"), format!("faults {before} -> {after}, tabs 3 and 4 (rung, awake) {rungs:?}, selected {:?}, ids {:?}", ctl().borrow().selected(), &t[2..4]))
        })
        .retry(4),
    );
    v.push(step("coordinator", "the Memory saving level changes the budget", 300, || {
        // Every level change ticks the coordinator, and a due fault-loop adaptation would move the
        // budget off the preset: do any due one now, so none falls inside the three changes below.
        let _ = tick();
        let ram = physical_memory();
        let want = |l: SaveLevel| l.preset_for(ram).budget_mb;
        let m = level_budget("maximum");
        let a = level_budget("aggressive");
        let bal = level_budget("balanced");
        // Left as it found it: default stagger, default level.
        coord(|c| c.set_stagger(3.0));
        expect(
            m == Some(want(SaveLevel::Maximum)) && a == Some(want(SaveLevel::Aggressive)) && bal == Some(want(SaveLevel::Balanced)) && m < a && a < bal,
            format!("budgets {m:?} < {a:?} < {bal:?}"),
            format!("budgets {m:?}, {a:?}, {bal:?}"),
        )
    }));
    v
}
