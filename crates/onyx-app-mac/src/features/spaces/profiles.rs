//! The profiles sheet: every profile with its icon, name and space count; rename, change icon,
//! and delete (with a confirm alert). A standalone sheet, so step 10's Settings window can open
//! it with the `spaces.profiles` action.
//!
//! Deleting a profile moves its spaces into another profile (`Controller::delete_profile`); its
//! website data store is never deleted on its own. Afterwards the user may choose "Remove this
//! profile's website data" and confirm it. Only that button removes a store, never at launch,
//! never when `ONYX_DATA_DIR` is set (WebKit's stores are shared with the real profile), and
//! never while any space record, live or deleted, still names the store. It removes one store
//! by its identifier; it never lists the stores (`fetchAllDataStoreIdentifiers` crashed Onyx).

use std::cell::RefCell;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle,
    NSBackingStoreType, NSButton, NSColor, NSControl, NSImage, NSLayoutAttribute,
    NSStackView, NSTextField, NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation,
    NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_browser::controller::spaces::stores_to_remove;
use onyx_core::tree::TabTree;
use uuid::Uuid;

use super::icons;
use super::picker::IconPicker;
use crate::features::window::{Browser, browser};

const WIDTH: f64 = 440.0;

/// The open sheet and the stack its rows live in.
struct Sheet {
    window: Retained<NSWindow>,
    rows: Retained<NSStackView>,
}

thread_local! {
    static SHEET: RefCell<Option<Sheet>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<ProfilesTarget>>> = const { RefCell::new(None) };
}

/// Whether "Remove this profile's website data" may run for `store`: never with `ONYX_DATA_DIR`
/// set, and only once no space record (live or deleted, so undo still has its logins) names it.
fn may_remove_data(tree: &TabTree, store: Uuid, data_dir_set: bool) -> bool {
    !data_dir_set && stores_to_remove(tree, &[store]) == [store]
}

fn data_dir_set() -> bool {
    std::env::var_os("ONYX_DATA_DIR").is_some()
}

fn icons_dir() -> std::path::PathBuf {
    icons::icons_dir(&crate::data_dir())
}

/// "1 space", "3 spaces".
fn space_count(n: usize) -> String {
    if n == 1 { "1 space".to_string() } else { format!("{n} spaces") }
}

/// Opens the profiles sheet on window `b` (or brings the open one back up to date).
pub fn show(b: &Browser) {
    let mtm = b.window.mtm();
    if SHEET.with(|s| s.borrow().is_some()) {
        rebuild();
        return;
    }
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, 200.0));
    // SAFETY: a fresh window with a valid frame, style and backing, on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the sheet is kept in `SHEET` until it ends, so it must not free itself on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("Profiles"));

    let title = NSTextField::labelWithString(ns_string!("Profiles"), mtm);
    title.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular)));
    let note = NSTextField::wrappingLabelWithString(
        ns_string!("Spaces in one profile share logins and cookies. Deleting a profile moves its spaces to another profile."),
        mtm,
    );
    note.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    let rows = NSStackView::new(mtm);
    rows.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    rows.setAlignment(NSLayoutAttribute::Leading);
    rows.setSpacing(8.0);
    rows.setAccessibilityElement(true);
    rows.setAccessibilityRole(Some(ns_string!("AXList")));
    rows.setAccessibilityLabel(Some(ns_string!("Profiles")));
    let add = button(mtm, "New profile…", "new:", "", "New profile");
    let done = button(mtm, "Done", "done:", "", "Done");
    done.setKeyEquivalent(ns_string!("\r"));

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(12.0);
    stack.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 20.0, left: 20.0, bottom: 20.0, right: 20.0 });
    for v in [&*title as &NSView, &rows, &note] {
        stack.addArrangedSubview(v);
        v.widthAnchor().constraintEqualToConstant(WIDTH - 40.0).setActive(true);
    }
    let buttons = NSStackView::new(mtm);
    buttons.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    buttons.setSpacing(8.0);
    buttons.addArrangedSubview(&add);
    buttons.addArrangedSubview(&done);
    stack.addArrangedSubview(&buttons);
    stack.setCustomSpacing_afterView(16.0, &note);
    window.setContentView(Some(&stack));

    SHEET.with(|s| *s.borrow_mut() = Some(Sheet { window: window.clone(), rows }));
    rebuild();
    // No completion handler: `done:` ends the sheet.
    b.window.beginSheet_completionHandler(&window, None);
}

/// A bordered button whose identifier carries `id`, targeting `action` on the sheet's target.
fn button(mtm: MainThreadMarker, title: &str, action: &str, id: &str, label: &str) -> Retained<NSButton> {
    let sel = match action {
        "icon:" => sel!(icon:),
        "delete:" => sel!(delete:),
        "new:" => sel!(new:),
        _ => sel!(done:),
    };
    // SAFETY: `ProfilesTarget` implements every selector above and lives for the whole app.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target(mtm).as_ref()), Some(sel), mtm)
    };
    b.setIdentifier(Some(&NSString::from_str(id)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b
}

/// Refills the rows from the front window's profiles.
fn rebuild() {
    let Some(b) = browser() else { return };
    let mtm = b.window.mtm();
    let Some(rows) = SHEET.with(|s| s.borrow().as_ref().map(|s| s.rows.clone())) else { return };
    for v in rows.arrangedSubviews().iter() {
        v.removeFromSuperview();
    }
    let profiles = b.controller.borrow().tree().profiles();
    let dir = icons_dir();
    for p in &profiles {
        let id = p.id.to_string();
        let icon = button(mtm, "", "icon:", &id, &format!("Change icon for {}", p.name));
        icon.setImage(Some(&icons::image(&p.icon, 22.0, &dir, true)));
        icon.setBordered(false);
        for a in [icon.widthAnchor(), icon.heightAnchor()] {
            a.constraintEqualToConstant(28.0).setActive(true);
        }
        let name = NSTextField::textFieldWithString(&NSString::from_str(&p.name), mtm);
        name.setIdentifier(Some(&NSString::from_str(&id)));
        name.setAccessibilityLabel(Some(&NSString::from_str(&format!("Name of the {} profile", p.name))));
        // SAFETY: `ProfilesTarget` implements `rename:` and lives for the whole app.
        unsafe {
            name.setTarget(Some(target(mtm).as_ref()));
            name.setAction(Some(sel!(rename:)));
        }
        name.widthAnchor().constraintEqualToConstant(200.0).setActive(true);
        let count = NSTextField::labelWithString(&NSString::from_str(&space_count(p.space_ids.len())), mtm);
        count.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let delete = button(mtm, "", "delete:", &id, &format!("Delete the {} profile", p.name));
        let trash = NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("trash"), Some(ns_string!("Delete")));
        delete.setImage(trash.as_deref());
        delete.setBordered(false);
        // The last profile can't go: every space needs one.
        delete.setEnabled(profiles.len() > 1);
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.setSpacing(10.0);
        for v in [&*icon as &NSView, &name, &count, &delete] {
            row.addArrangedSubview(v);
        }
        rows.addArrangedSubview(&row);
    }
}

fn end() {
    let Some(sheet) = SHEET.with(|s| s.borrow_mut().take()) else { return };
    if let Some(parent) = sheet.window.sheetParent() {
        parent.endSheet(&sheet.window);
    }
    sheet.window.orderOut(None);
}

/// The open sheet's content view, for the self-test.
pub fn sheet_view_for_test() -> Option<Retained<NSView>> {
    sheet_window().and_then(|w| w.contentView())
}

pub fn end_for_test() {
    end();
}

fn sheet_window() -> Option<Retained<NSWindow>> {
    SHEET.with(|s| s.borrow().as_ref().map(|s| s.window.clone()))
}

/// An alert on the sheet with `buttons`; `on_response` gets the index of the button chosen.
fn alert(message: &str, info: &str, buttons: &[&str], destructive: bool, on_response: Box<dyn Fn(usize)>) {
    let Some(window) = sheet_window() else { return };
    let mtm = window.mtm();
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(message));
    a.setInformativeText(&NSString::from_str(info));
    a.setAlertStyle(if destructive { NSAlertStyle::Warning } else { NSAlertStyle::Informational });
    for title in buttons {
        a.addButtonWithTitle(&NSString::from_str(title));
    }
    if destructive && let Some(first) = a.buttons().firstObject() {
        first.setHasDestructiveAction(true);
    }
    let handler = RcBlock::new(move |response: isize| {
        let index = if response == NSAlertFirstButtonReturn {
            0
        } else if response == NSAlertSecondButtonReturn {
            1
        } else {
            2
        };
        on_response(index);
    });
    a.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
}

/// Runs `f` on a later main-thread turn: after an alert has closed, or out of an action.
fn later(f: impl FnOnce() + 'static) {
    LATER.with(|l| l.borrow_mut().push(Box::new(f)));
    DispatchQueue::main().exec_async(|| {
        let jobs: Vec<_> = LATER.with(|l| l.borrow_mut().drain(..).collect());
        for job in jobs {
            job();
        }
    });
}

thread_local! {
    static LATER: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

fn delete(store: Uuid) {
    let Some(b) = browser() else { return };
    let profiles = b.controller.borrow().tree().profiles();
    let Some(p) = profiles.iter().find(|p| p.id == store).cloned() else { return };
    let Some(into) = profiles.iter().find(|q| q.id != store).cloned() else { return };
    let info = format!(
        "Its {} join the {} profile, and their tabs reload with that profile's logins. Its website data stays on this Mac.",
        space_count(p.space_ids.len()),
        into.name
    );
    alert(
        &format!("Delete the {} profile?", p.name),
        &info,
        &["Delete profile", "Cancel"],
        true,
        Box::new(move |i| {
            if i != 0 {
                return;
            }
            let (name, into) = (p.name.clone(), into.id);
            later(move || {
                let Some(b) = browser() else { return };
                if let Err(e) = b.controller.borrow_mut().delete_profile(store, into) {
                    eprintln!("onyx: couldn't delete the profile: {e}");
                    return;
                }
                rebuild();
                if !may_remove_data(b.controller.borrow().tree(), store, data_dir_set()) {
                    return;
                }
                offer_data_removal(store, name);
            });
        }),
    );
}

/// "Keep website data" (default) or "Remove this profile's website data", then a confirm.
fn offer_data_removal(store: Uuid, name: String) {
    alert(
        &format!("Keep the {name} profile's website data?"),
        "Its cookies, logins and site data are still on this Mac. Keep them, or remove them now.",
        &["Keep website data", "Remove this profile's website data"],
        false,
        Box::new(move |i| {
            if i != 1 {
                return;
            }
            let name = name.clone();
            later(move || {
                alert(
                    &format!("Remove the {name} profile's website data?"),
                    "This signs you out of every site you used in that profile. You can't undo this.",
                    &["Remove website data", "Cancel"],
                    true,
                    Box::new(move |i| {
                        if i == 0 {
                            later(move || remove_data(store));
                        }
                    }),
                );
            });
        }),
    );
}

/// Removes one profile's website data store, after the user confirmed it. Checks again that
/// nothing names the store (an undo may have brought its spaces back meanwhile).
fn remove_data(store: Uuid) {
    let Some(b) = browser() else { return };
    if !may_remove_data(b.controller.borrow().tree(), store, data_dir_set()) {
        alert(
            "The website data was kept",
            "A space uses this profile's logins again.",
            &["OK"],
            false,
            Box::new(|_| {}),
        );
        return;
    }
    super::data_stores().remove(
        store,
        Box::new(|ok| {
            if !ok {
                later(|| {
                    alert(
                        "Couldn't remove the website data",
                        "Quit and reopen Onyx, then try again.",
                        &["OK"],
                        false,
                        Box::new(|_| {}),
                    );
                });
            }
        }),
    );
}

fn uuid_of(sender: Option<&AnyObject>) -> Option<Uuid> {
    let id = sender?.downcast_ref::<NSView>()?.identifier()?;
    Uuid::parse_str(&id.to_string()).ok()
}

define_class!(
    /// Target of the profiles sheet's controls.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxProfilesTarget"]
    struct ProfilesTarget;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for ProfilesTarget {}

    impl ProfilesTarget {
        #[unsafe(method(rename:))]
        fn rename(&self, sender: Option<&AnyObject>) {
            let Some(store) = uuid_of(sender) else { return };
            let text = sender
                .and_then(|s| s.downcast_ref::<NSControl>())
                .map(|f| f.stringValue().to_string().trim().to_string())
                .unwrap_or_default();
            if text.is_empty() {
                return later(rebuild);
            }
            later(move || {
                let Some(b) = browser() else { return };
                let same = b.controller.borrow().tree().profiles().iter().any(|p| p.id == store && p.name == text);
                if !same && let Err(e) = b.controller.borrow_mut().update_profile(store, Some(&text), None) {
                    eprintln!("onyx: couldn't rename the profile: {e}");
                }
                rebuild();
            });
        }

        #[unsafe(method(icon:))]
        fn icon(&self, sender: Option<&AnyObject>) {
            let (Some(store), Some(anchor)) =
                (uuid_of(sender), sender.and_then(|s| s.downcast_ref::<NSView>()))
            else {
                return;
            };
            let Some(b) = browser() else { return };
            let Some(p) = b.controller.borrow().tree().profiles().into_iter().find(|p| p.id == store) else {
                return;
            };
            let c = b.controller.clone();
            IconPicker::show(self.mtm(), anchor, p.icon, "Profile icon", false, icons_dir(), Box::new(move |i| {
                if let Err(e) = c.borrow_mut().update_profile(store, None, Some(&i.glyph.to_wire())) {
                    eprintln!("onyx: couldn't change the profile icon: {e}");
                }
                later(rebuild);
            }));
        }

        #[unsafe(method(delete:))]
        fn delete_sender(&self, sender: Option<&AnyObject>) {
            if let Some(store) = uuid_of(sender) {
                delete(store);
            }
        }

        #[unsafe(method(new:))]
        fn new_profile(&self, _sender: Option<&AnyObject>) {
            // The sheet closes first: the questions are sheets on the window.
            end();
            later(|| {
                if let Some(b) = browser() {
                    super::bar::new_profile(&b);
                }
            });
        }

        #[unsafe(method(done:))]
        fn done(&self, _sender: Option<&AnyObject>) {
            end();
        }
    }
);

fn target(mtm: MainThreadMarker) -> Retained<ProfilesTarget> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| {
                // SAFETY: NSObject's `init`.
                unsafe { msg_send![ProfilesTarget::alloc(mtm), init] }
            })
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::{may_remove_data, space_count};
    use onyx_browser::Controller;
    use onyx_core::swift_codable::now;

    #[test]
    fn website_data_removal_needs_an_unused_store_and_no_data_dir_override() {
        let mut c = Controller::new_private(now());
        let a = c.current_space();
        let b = c.new_space("B", "", "#112233", true).unwrap();
        let (store_a, store_b) = (c.tree().store_of(a).unwrap(), c.tree().store_of(b).unwrap());
        // In use: never.
        assert!(!may_remove_data(c.tree(), store_b, false));
        c.delete_profile(store_b, store_a).unwrap();
        assert!(may_remove_data(c.tree(), store_b, false));
        // ONYX_DATA_DIR set: never, even when unused.
        assert!(!may_remove_data(c.tree(), store_b, true));
        // The profile that took the spaces: never.
        assert!(!may_remove_data(c.tree(), store_a, false));
        // Undo brings the spaces back to the store: never again.
        c.undo().unwrap();
        assert!(!may_remove_data(c.tree(), store_b, false));
    }

    #[test]
    fn space_count_reads_naturally() {
        assert_eq!(space_count(1), "1 space");
        assert_eq!(space_count(3), "3 spaces");
    }
}
