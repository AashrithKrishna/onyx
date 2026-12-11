//! The tab usage trace: a selection leaves a hashed record, never the id, and Delete clears it.

use std::cell::Cell;
use std::rc::Rc;

use uuid::Uuid;

use super::steps::{ctl, open};
use super::ui;
use super::*;

pub fn steps() -> Vec<Step> {
    let tab = Rc::new(Cell::new(Uuid::nil()));
    let t1 = tab.clone();
    vec![
        step("usage_trace", "selecting a tab asks for a record", 300, move || {
            let a = open("/p?t=TraceA", "TraceA");
            let _b = open("/p?t=TraceB", "TraceB");
            let _ = ctl().borrow_mut().select(a);
            t1.set(a);
            pass("selected")
        }),
        step("usage_trace", "switching tabs trains Habits, which ranks the other tab and saves its weights", 300, {
            let pair = Rc::new(Cell::new(None));
            move || {
                // One switch per attempt: each is noticed on its own run-loop turn.
                let (a, b, flip) = pair.get().unwrap_or_else(|| {
                    (open("/p?t=HabitA", "HabitA"), open("/p?t=HabitB", "HabitB"), false)
                });
                pair.set(Some((a, b, !flip)));
                let _ = ctl().borrow_mut().select(if flip { a } else { b });
                let cx = crate::context::context().expect("context");
                let ranked = crate::features::sleeper::predict(&cx);
                let file = cx.data_dir.join(onyx_browser::habits::FILE);
                expect(
                    !ranked.is_empty() && file.exists(),
                    "ranked and saved",
                    format!("ranked {} tabs, weights file exists {}", ranked.len(), file.exists()),
                )
            }
        })
        .retry(40),
        step(
            "usage_trace",
            "the record is hashed, and delete usage history clears it",
            300,
            move || {
                let cx = crate::context::context().expect("context");
                let file = cx.data_dir.join(onyx_browser::usage_trace::FILE);
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                let last = onyx_browser::usage_trace::parse(&text).into_iter().last();
                let hashed = matches!(last, Some(onyx_browser::usage_trace::Record::Select { .. }))
                    && !text.contains(&tab.get().to_string());
                if !hashed {
                    return fail(format!("no hashed select record: {text:?}"));
                }
                crate::features::usage_trace::delete_history(&cx);
                let habits = cx.data_dir.join(onyx_browser::habits::FILE);
                expect(!file.exists() && !habits.exists(), "history deleted", "the trace or Habits file is still there")
            },
        )
        .retry(5),
        step("usage_trace", "the Privacy page shows the switch and the delete button", 600, || {
            crate::features::settings_ui::window::open_on(onyx_settings::Tab::Privacy);
            if let Some(v) = crate::features::settings_ui::window::content_view() {
                // Scroll down to the delete button's card.
                let button = ui::controls(&v).into_iter().find(|c| c.0.contains("Delete the tab usage history") || c.0.contains("Delete usage history"));
                let Some((_, button)) = button else { return fail("no delete usage history button") };
                button.scrollRectToVisible(button.bounds());
                let dir = with(|r| r.dir.clone());
                super::snap::view(&v, &dir.join("settings-privacy-usage.png"));
            }
            pass("shot settings-privacy-usage")
        }),
    ]
}
