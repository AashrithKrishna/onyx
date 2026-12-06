//! Settings > Extensions: the installed list with Show in toolbar, Options, Permissions,
//! Update and Remove for each extension.

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSButton, NSControlStateValueOn,
    NSUserInterfaceItemIdentification, NSView,
};
use objc2_foundation::NSString;
use onyx_extensions_mac::registry::{Installed, Source};
use onyx_extensions_mac::{crx, webstore};

use super::existing;
use crate::features::settings_ui::window::{simple_row, titled_card};

thread_local! {
    static TARGET: OnceCell<Retained<Target>> = const { OnceCell::new() };
}

/// The note under an extension's name: version, where it came from and its permissions.
pub fn summary(i: &Installed, permissions: &[String]) -> String {
    let from = match i.source {
        Source::Chrome => "Chrome Web Store",
        Source::File => "Added from a file",
    };
    let perms = if permissions.is_empty() {
        "No special permissions".to_owned()
    } else {
        permissions.join(". ")
    };
    format!("Version {} · {from}\n{perms}", i.version)
}

fn toast(text: &str) {
    if let Some(b) = crate::features::window::browser() {
        b.toast(text);
    }
}

fn repaint() {
    super::toolbar::refresh();
    crate::features::settings_ui::window::refresh();
}

fn permissions_of(id: &str) -> Vec<String> {
    existing()
        .and_then(|c| c.manifest(id))
        .map(|m| webstore::describe_permissions(&m))
        .unwrap_or_default()
}

fn name_of(id: &str) -> String {
    existing()
        .and_then(|c| c.installed().into_iter().find(|i| i.id == id))
        .map_or_else(|| id.to_owned(), |i| i.name)
}

fn remove(id: String) {
    let Some(cx) = crate::context::context() else { return };
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(&format!("Remove “{}” from Onyx?", name_of(&id))));
    a.setInformativeText(&NSString::from_str("It stops running in every space. You can add it again from the Chrome Web Store."));
    a.addButtonWithTitle(&NSString::from_str("Remove"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, cx.mtm, move |response| {
        if response != NSAlertFirstButtonReturn {
            return;
        }
        match existing().map(|c| c.uninstall(&id)) {
            Some(Ok(())) => repaint(),
            _ => toast("Couldn't remove the extension"),
        }
    });
}

fn update(id: String) {
    let (Some(cx), Some(installed)) = (
        crate::context::context(),
        existing().and_then(|c| c.installed().into_iter().find(|i| i.id == id)),
    ) else {
        return;
    };
    if installed.source != Source::Chrome || !crx::is_valid_id(&id) {
        return toast("Only extensions from the Chrome Web Store can update");
    }
    toast(&format!("Checking {} for updates…", installed.name));
    let data_dir = cx.data_dir.clone();
    std::thread::spawn(move || {
        let outcome = webstore::download(&id).and_then(|bytes| {
            let version = webstore::read_manifest(&bytes)?["version"].as_str().unwrap_or_default().to_owned();
            if version == installed.version {
                return Ok(None);
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            webstore::install_crx(&data_dir, &id, &bytes, now).map(Some)
        });
        dispatch2::DispatchQueue::main().exec_async(move || match outcome {
            Ok(None) => toast(&format!("{} is up to date", installed.name)),
            Ok(Some(i)) => {
                if let Some(c) = existing() {
                    c.install(&i);
                }
                toast(&format!("{} updated to {}", i.name, i.version));
                repaint();
            }
            Err(e) => toast(&format!("Couldn't update: {e}")),
        });
    });
}

fn options(id: &str) {
    let url = existing().and_then(|c| c.options_url(id)).and_then(|u| url::Url::parse(&u).ok());
    match (url, crate::features::window::browser()) {
        (Some(u), Some(b)) => b.open_tab(u),
        _ => toast("This extension has no settings page"),
    }
}

fn permissions(id: &str) {
    let Some(cx) = crate::context::context() else { return };
    let lines = permissions_of(id);
    let text = if lines.is_empty() {
        "It asks for no special permissions.".to_owned()
    } else {
        lines.iter().map(|l| format!("• {l}")).collect::<Vec<_>>().join("\n")
    };
    crate::features::window::sheet::notice(cx.mtm, &format!("{} can:", name_of(id)), Some(&text));
}

define_class!(
    /// The rows' buttons; each carries its extension's id as the button identifier.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxExtensionManagerTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(extToolbar:))]
        fn ext_toolbar(&self, sender: Option<&AnyObject>) {
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let Some(id) = b.identifier().map(|i| i.to_string()) else { return };
            let show = b.state() == NSControlStateValueOn;
            if existing().map(|c| c.set_hidden(&id, !show)).is_some_and(|r| r.is_err()) {
                toast("Couldn't save that choice");
            }
            super::toolbar::refresh();
        }

        #[unsafe(method(extRemove:))]
        fn ext_remove(&self, sender: Option<&AnyObject>) {
            if let Some(id) = ident(sender) { remove(id); }
        }

        #[unsafe(method(extUpdate:))]
        fn ext_update(&self, sender: Option<&AnyObject>) {
            if let Some(id) = ident(sender) { update(id); }
        }

        #[unsafe(method(extOptions:))]
        fn ext_options(&self, sender: Option<&AnyObject>) {
            if let Some(id) = ident(sender) { options(&id); }
        }

        #[unsafe(method(extPermissions:))]
        fn ext_permissions(&self, sender: Option<&AnyObject>) {
            if let Some(id) = ident(sender) { permissions(&id); }
        }
    }
);

fn ident(sender: Option<&AnyObject>) -> Option<String> {
    sender?.downcast_ref::<NSButton>()?.identifier().map(|i| i.to_string())
}

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.get_or_init(|| {
            // SAFETY: NSObject's `init`.
            unsafe { msg_send![Target::alloc(mtm), init] }
        })
        .clone()
    })
}

fn button(mtm: MainThreadMarker, id: &str, title: &str, action: objc2::runtime::Sel, label: &str) -> Retained<NSButton> {
    let t = target(mtm);
    // SAFETY: `Target` implements every action passed here and lives for the session.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(&*t as &AnyObject), Some(action), mtm)
    };
    b.setIdentifier(Some(&NSString::from_str(id)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b
}

/// The page body: one card, a row per installed extension.
pub fn body(mtm: MainThreadMarker) -> Retained<NSView> {
    let list = existing().map(|c| c.installed()).unwrap_or_default();
    if list.is_empty() {
        let row = simple_row(
            mtm,
            "No extensions installed",
            "Open an extension's Chrome Web Store page and choose Add to Onyx.",
            &[],
        );
        return titled_card(mtm, "Installed extensions", &[row]);
    }
    let rows: Vec<Retained<NSView>> = list
        .iter()
        .map(|i| {
            let name = &i.name;
            let show = {
                let t = target(mtm);
                // SAFETY: a checkbox whose action `Target` implements; the target lives for the session.
                let b = unsafe {
                    NSButton::checkboxWithTitle_target_action(
                        &NSString::from_str("Show in toolbar"),
                        Some(&*t as &AnyObject),
                        Some(sel!(extToolbar:)),
                        mtm,
                    )
                };
                b.setIdentifier(Some(&NSString::from_str(&i.id)));
                b.setAccessibilityLabel(Some(&NSString::from_str(&format!("Show {name} in the toolbar"))));
                b.setState(if i.hidden { 0 } else { NSControlStateValueOn });
                b
            };
            let mut controls: Vec<Retained<NSButton>> = vec![show];
            if existing().and_then(|c| c.options_url(&i.id)).is_some() {
                controls.push(button(mtm, &i.id, "Settings", sel!(extOptions:), &format!("{name} settings")));
            }
            controls.push(button(mtm, &i.id, "Permissions", sel!(extPermissions:), &format!("{name} permissions")));
            if i.source == Source::Chrome {
                controls.push(button(mtm, &i.id, "Update", sel!(extUpdate:), &format!("Check {name} for updates")));
            }
            controls.push(button(mtm, &i.id, "Remove", sel!(extRemove:), &format!("Remove {name}")));
            let views: Vec<&NSView> = controls.iter().map(|b| &***b as &NSView).collect();
            simple_row(mtm, name, &summary(i, &permissions_of(&i.id)), &views)
        })
        .collect();
    titled_card(mtm, "Installed extensions", &rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(source: Source) -> Installed {
        Installed {
            id: "nngceckbapebfimnlniiiahkandclblb".into(),
            version: "2026.11.0".into(),
            name: "Bitwarden".into(),
            source,
            installed_at: 0,
            hidden: false,
        }
    }

    #[test]
    fn summary_names_version_source_and_permissions() {
        let s = summary(&ext(Source::Chrome), &["Read and change data on all websites".into(), "Show notifications".into()]);
        assert!(s.starts_with("Version 2026.11.0 · Chrome Web Store\n"));
        assert!(s.ends_with("all websites. Show notifications"));
        assert!(summary(&ext(Source::File), &[]).contains("Added from a file\nNo special permissions"));
    }
}
