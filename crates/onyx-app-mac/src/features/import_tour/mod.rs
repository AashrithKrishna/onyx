//! Step 11: importing from other browsers and the welcome tour.
//! Plan: `docs/superpowers/plans/2026-12-05-onyx-step-11.md`. The pure parts live in
//! `onyx-onboarding`; the page in `resources/welcome`, shown by `onyx-engine-webkit`'s `LocalPage`.

pub mod import;
pub mod intro;
pub mod welcome;

use std::rc::Rc;

use dispatch2::DispatchQueue;
use objc2_app_kit::{NSEvent, NSEventModifierFlags};

use crate::context::AppContext;
use crate::features::{Feature, MenuItem};

const IMPORT_SHEET: &str = "import.sheet";
/// The command bar's "Show welcome tour" command.
const SHOW_TOUR: &str = "show-tour";

pub struct ImportTour;

pub static FEATURE: ImportTour = ImportTour;

/// The normal window's context: imports and the tour never run in a private window.
fn normal_cx() -> Option<Rc<AppContext>> {
    crate::features::window::normal().map(|b| b.cx.clone())
}

impl Feature for ImportTour {
    /// First launch: the tour, once the window is up and any Nook toast is showing.
    fn install(&self, cx: &AppContext) {
        // Copies of other browsers' files (databases, password files) live only in this folder;
        // anything a crash left there is cleared now.
        onyx_importers::guard::set_scratch_dir(cx.data_dir.join(onyx_importers::guard::SCRATCH_NAME));
        onyx_importers::guard::clear_scratch();
        // Settings → General: an Import card, so import is easy to find after the welcome tour.
        crate::features::settings_ui::contribute(onyx_settings::Tab::General, Box::new(import_card));
        // The hidden frame test never shows the tour (or anything else) to the user.
        if cx.controller.borrow().is_private() || crate::frame_test_mode() {
            return;
        }
        let st = onyx_onboarding::state::load(&cx.data_dir);
        if welcome::should_show_on_launch(&st, welcome::forced()) {
            DispatchQueue::main().exec_async(|| {
                if let Some(cx) = normal_cx() {
                    welcome::show(cx, false);
                }
            });
        } else if intro::wanted(cx) {
            // The opening animation, while the first page loads behind it.
            DispatchQueue::main().exec_async(|| {
                if let Some(cx) = normal_cx() {
                    intro::show(&cx);
                }
            });
        }
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "File",
            title: "Import from another browser…".into(),
            key: String::new(),
            modifiers: NSEventModifierFlags::empty(),
            action: IMPORT_SHEET,
        }]
    }

    fn on_action(&self, _cx: &AppContext, action: &str) -> bool {
        match action {
            IMPORT_SHEET => {
                if let Some(cx) = normal_cx() {
                    import::sheet::show_sheet(&cx);
                }
                true
            }
            SHOW_TOUR => {
                if let Some(cx) = normal_cx() {
                    welcome::show(cx, true);
                }
                true
            }
            _ => false,
        }
    }

    fn on_event(&self, _cx: &AppContext, event: &NSEvent) -> bool {
        // A key while the opening animation shows ends it and goes on to the page.
        if event.r#type() == objc2_app_kit::NSEventType::KeyDown {
            intro::dismiss();
        }
        welcome::current().is_some_and(|w| w.on_event(event))
    }
}

thread_local! {
    static IMPORT_TARGET: std::cell::RefCell<Option<objc2::rc::Retained<crate::features::boosts::fn_target::FnTarget>>> =
        const { std::cell::RefCell::new(None) };
}

/// The Settings card: a line of help and "Import from another browser…".
fn import_card(cx: &AppContext) -> objc2::rc::Retained<objc2_app_kit::NSView> {
    use objc2_app_kit::{NSAccessibility, NSButton, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation};
    use objc2_foundation::NSString;
    let mtm = cx.mtm;
    let title = NSTextField::labelWithString(&NSString::from_str("Import"), mtm);
    title.setFont(Some(&cx.typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Semibold)));
    let help = NSTextField::wrappingLabelWithString(
        &NSString::from_str("Bring over history, bookmarks, open tabs and extensions from Chrome, Safari, Arc, Firefox, Zen and others. Passwords are never imported."),
        mtm,
    );
    help.setFont(Some(&cx.typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    // SAFETY: a nil target and action are allowed; the target binds it next.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str("Import from another browser…"), None, None, mtm)
    };
    button.setAccessibilityLabel(Some(&NSString::from_str("Import from another browser")));
    let target = IMPORT_TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| crate::features::boosts::fn_target::FnTarget::new(mtm))
            .clone()
    });
    target.bind(&button, |_| {
        if let Some(cx) = normal_cx() {
            import::sheet::show_sheet(&cx);
        }
    });
    let col = NSStackView::new(mtm);
    col.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    col.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
    col.setSpacing(6.0);
    for v in [&*title as &objc2_app_kit::NSView, &help, &button] {
        col.addArrangedSubview(v);
    }
    let row = crate::features::settings_ui::window::wide_row(mtm, &col, 10.0, 10.0);
    objc2::rc::Retained::into_super(crate::features::settings_ui::window::card(mtm, &[row]))
}
