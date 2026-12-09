//! Settings > Websites: the sites that have their own page zoom, each with a Reset.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2_app_kit::{NSAccessibility, NSButton, NSView};
use objc2_foundation::NSString;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;

thread_local! {
    /// Serves the Reset buttons; the rows are rebuilt (and rebound) after every reset.
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
}

pub(crate) fn body(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let sites = crate::features::privacy::saved_zoom_sites();
    let rows: Vec<Retained<NSView>> = if sites.is_empty() {
        vec![super::window::simple_row(
            mtm,
            "No site has its own zoom",
            "Zoom a page with Cmd-plus or Cmd-minus and it appears here. The default zoom is in Privacy.",
            &[],
        )]
    } else {
        sites
            .into_iter()
            .map(|(host, level)| {
                // SAFETY: no target or action yet; `bind` sets both.
                let reset = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Reset"), None, None, mtm) };
                reset.setAccessibilityLabel(Some(&NSString::from_str(&format!("Reset zoom for {host}"))));
                let h = host.clone();
                target.bind(&reset, move |_| {
                    crate::features::privacy::forget_zoom_site(&h);
                    super::window::refresh_now();
                });
                super::window::simple_row(mtm, &host, &onyx_privacy::zoom::label(level), &[&reset])
            })
            .collect()
    };
    // The old target (its rows are being replaced) is released here.
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    super::window::titled_card(mtm, "Page zoom for sites", &rows)
}
