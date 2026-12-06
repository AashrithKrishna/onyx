//! The ad blocker's filter-list controls on the Settings Ad blocker page: which lists are on
//! (a switch each, registered by `onyx-security`), when each was last checked, and "Update
//! now". Switching a list makes the new set live (`security::protection::lists_changed`).

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSAccessibility, NSButton, NSTextField, NSView};
use objc2_foundation::NSString;
use onyx_adblock::ListStatus;

use crate::context::AppContext;
use crate::features::security::protection;

const TITLE: &str = "Filter list updates";

/// "6 Dec, 14:03" in the Mac's own language and clock style (12 or 24 hour), local time.
pub fn when(secs: u64) -> String {
    use objc2_foundation::{NSDate, NSDateFormatter, NSLocale};
    let formatter = NSDateFormatter::new();
    let template = objc2_foundation::NSString::from_str("d MMM jm");
    // The template becomes the order and punctuation the region uses ("Dec 6, 2:03 PM", "6. Dez., 14:03").
    let pattern = NSDateFormatter::dateFormatFromTemplate_options_locale(&template, 0, Some(&NSLocale::currentLocale()));
    if let Some(p) = pattern {
        formatter.setDateFormat(Some(&p));
    }
    let date = NSDate::dateWithTimeIntervalSince1970(secs as f64);
    formatter.stringFromDate(&date).to_string()
}

/// What the page says under the title: one line per list, then how the last update went.
pub fn status_text(lists: &[ListStatus], last: Option<protection::LastUpdate>, updating: bool) -> String {
    let mut lines: Vec<String> = lists
        .iter()
        .map(|l| {
            if !l.enabled {
                format!("{}: off", l.name)
            } else {
                match l.checked {
                    Some(t) => format!("{}: checked {}", l.name, when(t)),
                    None => format!("{}: using the copy that came with Onyx", l.name),
                }
            }
        })
        .collect();
    lines.push(if updating {
        "Updating…".to_owned()
    } else {
        match last {
            None => "Lists update by themselves about once a day.".to_owned(),
            Some((t, None)) => format!("Update at {} didn't finish. Onyx keeps the lists it has.", when(t)),
            Some((t, Some((_, failed)))) if failed > 0 => {
                format!("Update at {}: {failed} list{} couldn't be reached.", when(t), if failed == 1 { "" } else { "s" })
            }
            Some((t, Some((0, _)))) => format!("Update at {}: every list is up to date.", when(t)),
            Some((t, Some((n, _)))) => format!("Update at {}: {n} list{} changed.", when(t), if n == 1 { "" } else { "s" }),
        }
    });
    lines.join("\n")
}

thread_local! {
    static BUTTON: RefCell<Option<Retained<NSButton>>> = const { RefCell::new(None) };
    static NOTE: RefCell<Option<Retained<NSTextField>>> = const { RefCell::new(None) };
    static UPDATING: Cell<bool> = const { Cell::new(false) };
}

fn current_text() -> Option<String> {
    let cx = crate::context::context()?;
    Some(status_text(&protection::list_status(cx.mtm, &cx.data_dir), protection::last_update(), UPDATING.get()))
}

/// Redraws the status (an update ended, or the page was built).
pub fn refresh() {
    UPDATING.set(false);
    redraw();
}

fn redraw() {
    // Update now is off while a refresh runs (the guard in `protection` ignores a second one anyway).
    let busy = UPDATING.get() || protection::refresh_state().0;
    if let Some(b) = BUTTON.with(|b| b.borrow().clone()) {
        b.setEnabled(!busy);
    }
    if let (Some(text), Some(label)) = (current_text(), NOTE.with(|n| n.borrow().clone())) {
        label.setStringValue(&NSString::from_str(&text));
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxAdListsTarget"]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(updateNow:))]
        fn update_now(&self, _s: Option<&AnyObject>) {
            start_update();
        }
    }
);

/// "Update now": fetches every list and makes them live.
pub fn start_update() {
    let Some(cx) = crate::context::context() else { return };
    if UPDATING.get() || !protection::update_now(cx.mtm, &cx.data_dir) {
        return;
    }
    UPDATING.set(true);
    redraw();
}

thread_local! {
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
}

pub fn body(cx: &AppContext) -> Retained<NSView> {
    use crate::features::settings_ui::window as sw;
    let mtm: MainThreadMarker = cx.mtm;
    let target: Retained<Target> = {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Target::alloc(mtm), init] }
    };
    // SAFETY: `Target` implements `updateNow:` and is kept in TARGET for the session.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Update now"), Some(&*target as &AnyObject), Some(sel!(updateNow:)), mtm)
    };
    button.setAccessibilityLabel(Some(&NSString::from_str("Update the filter lists now")));
    TARGET.with(|t| *t.borrow_mut() = Some(target));
    BUTTON.with(|b| *b.borrow_mut() = Some(button.clone()));
    let text = current_text().unwrap_or_default();
    let row = sw::simple_row(mtm, "Keep the lists fresh", &text, &[&button]);
    // The note is the row's grey text: keep it to redraw.
    fn find(v: &NSView, text: &str) -> Option<Retained<NSTextField>> {
        if let Some(t) = v.downcast_ref::<NSTextField>()
            && t.stringValue().to_string() == text
        {
            return Some(t.retain());
        }
        v.subviews().iter().find_map(|s| find(&s, text))
    }
    use objc2::Message;
    NOTE.with(|n| *n.borrow_mut() = find(&row, &text));
    sw::titled_card(mtm, TITLE, &[row])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(name: &str, enabled: bool, checked: Option<u64>) -> ListStatus {
        ListStatus { name: name.into(), enabled, checked }
    }

    #[test]
    fn the_status_names_each_list_and_the_last_update() {
        let lists = [l("EasyList", true, Some(0)), l("EasyPrivacy", false, None), l("Other", true, None)];
        let t = status_text(&lists, None, false);
        assert!(t.contains("EasyList: checked "));
        assert!(t.contains("EasyPrivacy: off"));
        assert!(t.contains("Other: using the copy that came with Onyx"));
        assert!(t.ends_with("Lists update by themselves about once a day."));
        assert!(status_text(&lists, None, true).ends_with("Updating…"));
        assert!(status_text(&lists, Some((0, Some((0, 0)))), false).contains("every list is up to date."));
        assert!(status_text(&lists, Some((0, Some((2, 0)))), false).contains("2 lists changed."));
        assert!(status_text(&lists, Some((0, Some((1, 1)))), false).contains("1 list couldn't be reached."));
        assert!(status_text(&lists, Some((0, None)), false).contains("didn't finish"));
    }

    #[test]
    fn the_time_has_a_month_name_and_a_clock() {
        let w = when(1_796_000_000);
        assert!(w.chars().any(|c| c.is_ascii_digit()) && w.contains(':'), "{w}");
        assert_ne!(when(1_796_000_000), when(1_796_000_000 + 3 * 86_400));
    }
}
