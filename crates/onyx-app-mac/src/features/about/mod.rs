//! The standard About panel, with the licence, the source tag and a link to the third-party
//! notices in the bundle.

use objc2::{AnyThread, MainThreadMarker};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAboutPanelOptionCredits, NSApplication, NSEventModifierFlags, NSLinkAttributeName,
};
use objc2_foundation::{
    NSBundle, NSDictionary, NSMutableAttributedString, NSRange, NSString, NSURL,
};

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

pub struct About;

pub static FEATURE: About = About;

const REPO_URL: &str = "https://github.com/AashrithKrishna/onyx";
const NOTICES_LABEL: &str = "Third-party notices";
const ACTION: &str = "about.show";

/// The credits text for `version`.
pub fn credits_text(version: &str) -> String {
    format!(
        "Onyx is free software, GPL-3.0-or-later. Source for this version: {REPO_URL}/tree/v{version}.\n\n{NOTICES_LABEL}"
    )
}

pub fn show(mtm: MainThreadMarker) {
    let text = credits_text(env!("CARGO_PKG_VERSION"));
    let credits = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(&text),
    );
    if let Some(resources) = NSBundle::mainBundle().resourcePath() {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&format!(
            "{resources}/THIRD_PARTY_NOTICES.html"
        )));
        let start = text.encode_utf16().count() - NOTICES_LABEL.encode_utf16().count();
        // SAFETY: NSLinkAttributeName is an immutable extern static; the range is inside the string.
        unsafe {
            credits.addAttribute_value_range(
                NSLinkAttributeName,
                &url,
                NSRange::new(start, NOTICES_LABEL.encode_utf16().count()),
            );
        }
    }
    let credits: Retained<AnyObject> = credits.into_super().into_super().into();
    // SAFETY: NSAboutPanelOptionCredits is an immutable extern static key.
    let options = NSDictionary::from_retained_objects(
        &[unsafe { NSAboutPanelOptionCredits }],
        &[credits],
    );
    // SAFETY: a standard about panel on the main thread with a well-formed options dictionary.
    unsafe { NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanelWithOptions(&options) };
}

impl Feature for About {
    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "Onyx",
            title: "About Onyx".into(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: ACTION,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action != ACTION {
            return false;
        }
        show(cx.mtm);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_credits_name_gpl_and_the_tag() {
        let t = credits_text("1.2.3");
        assert!(t.contains("GPL-3.0-or-later"));
        assert!(t.contains("https://github.com/AashrithKrishna/onyx/tree/v1.2.3"));
        assert!(t.ends_with(NOTICES_LABEL));
    }
}
