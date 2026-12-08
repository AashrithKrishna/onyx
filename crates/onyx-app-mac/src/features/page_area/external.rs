//! Links for other apps (`mailto:`, `zoommtg:`, `slack:`...): macOS opens them in their app.

use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSWorkspace};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use url::Url;

thread_local! {
    /// One question at a time: a page that keeps redirecting can't stack sheets.
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

/// Schemes opened straight away when clicked, as Safari does. Others always ask first.
fn opens_on_click(scheme: &str) -> bool {
    matches!(
        scheme,
        "mailto" | "tel" | "sms" | "facetime" | "facetime-audio"
    )
}

/// Hands `url` to the app macOS picks for it: at once for a clicked mail or phone link,
/// otherwise after "Open this link in Zoom?".
pub(crate) fn open(mtm: MainThreadMarker, url: &Url, clicked: bool) {
    let Some(ns) = NSURL::URLWithString(&NSString::from_str(url.as_str())) else {
        return;
    };
    let ws = NSWorkspace::sharedWorkspace();
    let Some(app) = ws.URLForApplicationToOpenURL(&ns) else {
        crate::features::window::sheet::notice(
            mtm,
            "No app on this Mac can open this link",
            Some(&format!(
                "Links starting with \u{201c}{}:\u{201d} need an app that isn't installed.",
                url.scheme()
            )),
        );
        return;
    };
    if clicked && opens_on_click(url.scheme()) {
        ws.openURL(&ns);
        return;
    }
    if ASKING.get() {
        return;
    }
    let name = app
        .path()
        .map(|p| {
            NSFileManager::defaultManager()
                .displayNameAtPath(&p)
                .to_string()
        })
        .map(|n| n.trim_end_matches(".app").to_string())
        .unwrap_or_else(|| "another app".into());
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Open this link in {name}?")));
    let site = url.as_str().chars().take(120).collect::<String>();
    alert.setInformativeText(&NSString::from_str(&site));
    alert.addButtonWithTitle(&NSString::from_str(&format!("Open {name}")));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    ASKING.set(true);
    crate::features::window::sheet::alert(&alert, mtm, move |response| {
        ASKING.set(false);
        if response == NSAlertFirstButtonReturn {
            NSWorkspace::sharedWorkspace().openURL(&ns);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::opens_on_click;

    #[test]
    fn only_mail_and_phone_links_skip_the_question() {
        assert!(opens_on_click("mailto"));
        assert!(opens_on_click("tel"));
        assert!(!opens_on_click("zoommtg"));
        assert!(!opens_on_click("itms-apps"));
    }
}
