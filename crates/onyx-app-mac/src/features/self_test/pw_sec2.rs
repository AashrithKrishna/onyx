//! Section "passwords sec2": turning the password manager off applies to pages that are
//! already open (the fill action does nothing).

use super::*;
use crate::features::passwords::{self, fill_menu};

const F: &str = "passwords sec2";

pub fn steps() -> Vec<Step> {
    vec![
        step(F, "with the manager off the fill action does nothing in an open tab", 100, || {
            let cx = crate::context::context().expect("context");
            let k = &passwords::keys().enabled;
            cx.settings.borrow_mut().set(k, false);
            let opened = fill_menu::fill(&cx);
            let rows = fill_menu::test_rows();
            cx.settings.borrow_mut().set(k, true);
            expect(!opened && rows.is_empty(), "no menu", format!("opened {opened}, rows {rows:?}"))
        }),
    ]
}
