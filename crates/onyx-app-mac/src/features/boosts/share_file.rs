//! Boost files: names, what an export keeps, the receive sheet's text, import errors.

use onyx_tweaks::boost::Boost;
use onyx_tweaks::bundle::BundleError;

pub const EXTENSION: &str = "onyxboost";
pub const SCRIPT_NOTICE: &str = "This Boost includes a script. It will stay off until you turn it on.";

/// `Boost example.com.onyxboost`: the host holds only letters, digits, dots and dashes.
pub fn export_file_name(b: &Boost) -> String {
    let host: String = b
        .host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .collect();
    format!("Boost {host}.{EXTENSION}")
}

/// The Boost as it goes in a file. The script stays out unless the person ticked "Include
/// script".
pub fn for_export(b: &Boost, include_script: bool) -> Boost {
    let mut b = b.clone();
    if !include_script {
        b.script.clear();
        b.script_enabled = false;
    }
    b
}

/// What the receive sheet shows for one incoming Boost.
#[derive(Debug, PartialEq, Eq)]
pub struct Receive {
    pub title: String,
    pub host: String,
    pub css_preview: String,
    pub script_notice: Option<&'static str>,
}

pub fn receive_summary(b: &Boost) -> Receive {
    let css = onyx_tweaks::boost_to_css(b);
    let preview: String = css.chars().take(600).collect();
    Receive {
        title: if b.name.trim().is_empty() {
            format!("Boost for {}", b.host)
        } else {
            b.name.clone()
        },
        host: b.host.clone(),
        css_preview: preview,
        script_notice: (!b.script.trim().is_empty()).then_some(SCRIPT_NOTICE),
    }
}

pub fn import_error_text(e: &BundleError) -> &'static str {
    match e {
        BundleError::TooLarge => "That file is too large.",
        BundleError::NotABoostFile => "This file isn't a Boost.",
        BundleError::Newer => "This Boost is from a newer version of Onyx.",
        BundleError::TooMany => "That file has too many Boosts.",
        BundleError::InvalidHost => "This Boost is for a site that isn't valid.",
        BundleError::CodeTooLarge => "This Boost's code is too large.",
    }
}


// MARK: - Panels

use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOn,
    NSOpenPanel, NSPanel, NSSavePanel, NSTextView,
};
use objc2_foundation::NSString;
use onyx_tweaks::bundle;

use super::store;
use crate::context::AppContext;

fn alert(cx: &AppContext, title: &str, detail: &str) {
    crate::features::window::sheet::notice(cx.mtm, title, Some(detail));
}

/// "Share Boost…": asks whether to include the script (only if there is one), then saves.
pub fn share(cx: &AppContext, panel: &NSPanel, boost: Boost) {
    let mtm = cx.mtm;
    let _ = panel;
    if boost.script.trim().is_empty() {
        return save_file(mtm, boost, false);
    }
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str("Share this Boost"));
    a.setInformativeText(&NSString::from_str(
        "The script can run on every page of the site. Leave it out unless you trust who gets the file.",
    ));
    // SAFETY: a plain checkbox read after the alert closes.
    let tick = unsafe {
        NSButton::checkboxWithTitle_target_action(&NSString::from_str("Include script"), None, None, mtm)
    };
    tick.setAccessibilityLabel(Some(&NSString::from_str("Include script")));
    a.setAccessoryView(Some(&tick));
    a.addButtonWithTitle(&NSString::from_str("Continue"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, mtm, move |response| {
        if response == NSAlertFirstButtonReturn {
            save_file(mtm, boost, tick.state() == NSControlStateValueOn);
        }
    });
}

/// The save panel, then the file.
fn save_file(mtm: objc2::MainThreadMarker, boost: Boost, include: bool) {
    let save = NSSavePanel::savePanel(mtm);
    save.setNameFieldStringValue(&NSString::from_str(&export_file_name(&boost)));
    save.setMessage(Some(&NSString::from_str("Save this Boost as a file")));
    let shown = save.clone();
    crate::features::window::sheet::panel(&save, mtm, move |chosen| {
        let Some(path) = chosen
            .then(|| shown.URL().and_then(|u| u.path()).map(|p| p.to_string()))
            .flatten()
        else {
            return;
        };
        let text = bundle::export(&[for_export(&boost, include)]);
        if std::fs::write(&path, text).is_err()
            && let Some(cx) = crate::context::context()
        {
            alert(&cx, "Couldn't save the file.", "Check that you can write to that folder.");
        }
    });
}

/// "Load Boost…": opens a file, shows the receive sheet, adds the Boost on Add.
pub fn load(cx: &AppContext) {
    let mtm = cx.mtm;
    let open = NSOpenPanel::openPanel(mtm);
    open.setCanChooseDirectories(false);
    open.setAllowsMultipleSelection(false);
    open.setMessage(Some(&NSString::from_str("Choose a Boost file")));
    let shown = open.clone();
    crate::features::window::sheet::panel(&open, mtm, move |chosen| {
        let Some(url) = chosen
            .then(|| shown.URL().and_then(|u| u.path()).map(|p| p.to_string()))
            .flatten()
        else {
            return;
        };
        let Some(cx) = crate::context::context() else { return };
        // Refuse a huge file before reading it.
        let too_big = std::fs::metadata(&url).is_ok_and(|m| m.len() as usize > bundle::MAX_BYTES);
        let result = if too_big {
            Err(BundleError::TooLarge)
        } else {
            match std::fs::read(&url) {
                Ok(bytes) => bundle::import(&bytes),
                Err(_) => Err(BundleError::NotABoostFile),
            }
        };
        match result {
            Ok(b) => add_next(b.into_iter().rev().collect()),
            Err(e) => alert(&cx, import_error_text(&e), "Nothing was added."),
        }
    });
}

/// Asks about the last of `boosts`, adds it on Add, then goes on to the rest.
fn add_next(mut boosts: Vec<Boost>) {
    let (Some(b), Some(cx)) = (boosts.pop(), crate::context::context()) else {
        return;
    };
    let owned = b.clone();
    receive(&cx, &b, move |yes| {
        let Some(cx) = crate::context::context() else { return };
        if yes {
            let st = store(&cx);
            let added = st.borrow_mut().add(owned);
            match added {
                Ok(()) => {
                    if let Err(e) = st.borrow().save() {
                        eprintln!("onyx: couldn't save Boosts: {e}");
                    }
                    crate::features::settings_ui::broadcast(&cx, "boosts.changed");
                }
                Err(_) => alert(&cx, "Couldn't add this Boost.", "You may have too many Boosts."),
            }
        }
        add_next(boosts);
    });
}

/// The receive sheet: name, site, a CSS preview and the script notice. `done(true)` on Add.
fn receive(cx: &AppContext, b: &Boost, done: impl FnOnce(bool) + 'static) {
    let r = receive_summary(b);
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(&format!("Add {}?", r.title)));
    let mut detail = format!("For {}.", r.host);
    if let Some(n) = r.script_notice {
        detail.push_str("\n\n");
        detail.push_str(n);
    }
    a.setInformativeText(&NSString::from_str(&detail));
    let preview = NSTextView::scrollableTextView(cx.mtm);
    if let Some(v) = preview.documentView().and_then(|v| v.downcast::<NSTextView>().ok()) {
        v.setString(&NSString::from_str(&r.css_preview));
        v.setEditable(false);
        v.setAccessibilityLabel(Some(&NSString::from_str("Boost CSS preview")));
    }
    preview.setFrame(objc2_foundation::NSRect::new(
        objc2_foundation::NSPoint::ZERO,
        objc2_foundation::NSSize::new(320.0, 110.0),
    ));
    a.setAccessoryView(Some(&preview));
    a.addButtonWithTitle(&NSString::from_str("Add"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, cx.mtm, move |response| done(response == NSAlertFirstButtonReturn));
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_tweaks::bundle;

    #[test]
    fn export_file_name_and_extension() {
        let b = Boost::new("www.example.com");
        assert_eq!(export_file_name(&b), "Boost example.com.onyxboost");
        let mut odd = Boost::new("example.com");
        odd.host = "ex/../ample.com".into();
        assert!(!export_file_name(&odd).contains('/'));
    }

    #[test]
    fn export_drops_script_unless_included() {
        let mut b = Boost::new("example.com");
        b.script = "alert(1)".into();
        b.script_enabled = true;
        let out = for_export(&b, false);
        assert!(out.script.is_empty() && !out.script_enabled);
        assert_eq!(for_export(&b, true).script, "alert(1)");
        assert!(!bundle::export(&[out]).contains("alert(1)"));
    }

    #[test]
    fn receive_sheet_shows_script_warning_only_when_script_nonempty() {
        let mut b = Boost::new("example.com");
        b.brightness = 0.7;
        assert_eq!(receive_summary(&b).script_notice, None);
        assert!(receive_summary(&b).css_preview.contains("brightness"));
        b.script = "x".into();
        assert_eq!(receive_summary(&b).script_notice, Some(SCRIPT_NOTICE));
    }

    #[test]
    fn import_error_texts() {
        assert_eq!(import_error_text(&bundle::import(b"nope").unwrap_err()), "This file isn't a Boost.");
        assert_eq!(import_error_text(&BundleError::Newer), "This Boost is from a newer version of Onyx.");
        assert_eq!(import_error_text(&BundleError::TooLarge), "That file is too large.");
    }

    #[test]
    fn a_boost_file_round_trips() {
        let mut b = Boost::new("example.com");
        b.brightness = 0.7;
        b.zaps = vec![".ad".into()];
        let out = bundle::export(&[for_export(&b, false)]);
        let back = bundle::import(out.as_bytes()).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(onyx_tweaks::boost_to_css(&back[0]), onyx_tweaks::boost_to_css(&b));
        assert_eq!(back[0].host, "example.com");
    }
}
