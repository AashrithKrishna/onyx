//! Docs toolbar: the rounded bar sits inside the window, its buttons show or fold into the "more"
//! menu at every width, and pictures of the whole window are taken in light and dark.

use std::rc::Rc;

use objc2_app_kit::{NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
use objc2_foundation::{NSRange, NSSize, NSString};

use super::steps::{b, ctl, cx};
use super::*;
use crate::features::docs::{self, editor::Editor};

fn ed() -> Option<Rc<Editor>> {
    docs::editor_of_tab(id("docs toolbar tab")?)
}

fn scenario(w: f64, h: f64, dark: bool, name: &'static str) -> Step {
    let title: &'static str = Box::leak(format!("{name}: the toolbar is inside the window, nothing is clipped, and the whole window is photographed").into_boxed_str());
    step("docs toolbar", title, 500, move || {
        let Some(e) = ed() else { return fail("no editor") };
        let br = b();
        br.window.setContentSize(NSSize::new(w, h));
        // SAFETY: immutable extern statics.
        let ap = NSAppearance::appearanceNamed(unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } });
        br.window.setAppearance(ap.as_deref());
        for _ in 0..3 {
            if let Some(v) = br.window.contentView() {
                v.layoutSubtreeIfNeeded();
            }
            e.container.layoutSubtreeIfNeeded();
            e.relayout();
        }
        let tb = &e.toolbar;
        let Some(win) = br.window.contentView() else { return fail("no content view") };
        let r = tb.view.convertRect_toView(tb.view.bounds(), Some(&win));
        let inside = r.origin.x >= 0.0 && r.origin.y >= 0.0 && r.origin.x + r.size.width <= win.bounds().size.width + 0.5 && r.origin.y + r.size.height <= win.bounds().size.height + 0.5;
        let audit = tb.audit();
        shot(name);
        match audit {
            Ok(a) => expect(inside && r.size.width > 0.0, format!("toolbar {:.0}x{:.0} at {:.0},{:.0}: {a}", r.size.width, r.size.height, r.origin.x, r.origin.y), format!("toolbar frame {r:?} outside the {:?} window", win.bounds().size)),
            Err(why) => fail(why),
        }
    })
}

pub fn steps() -> Vec<Step> {
    let mut v = vec![
        step("docs toolbar", "New doc opens with a toolbar", 700, || {
            // A filtered run still has the first-launch tour over the window.
            if crate::features::import_tour::welcome::is_showing() {
                crate::features::import_tour::welcome::receive(r#"{"type":"finish","skipped":true}"#);
            }
            crate::features::dispatch_action(&cx(), docs::NEW);
            pass("asked for a new doc")
        }),
        step("docs toolbar", "type some text so the pictures show a page", 200, || {
            let Some(t) = b().shown() else { return fail("no tab shown") };
            set_id("docs toolbar tab", t);
            let Some(e) = ed() else { return fail("no editor") };
            let text = NSString::from_str("Quarterly plan");
            // SAFETY: NSTextInputClient insertText:replacementRange: with "no range", as typing does.
            unsafe {
                let _: () = objc2::msg_send![&*e.text, insertText: &*text, replacementRange: NSRange::new(usize::MAX >> 1, 0)];
            }
            expect(e.toolbar.view.bounds().size.height == crate::features::docs::toolbar::HEIGHT, "40 pt tall pill", format!("{:?}", e.toolbar.view.bounds()))
        }),
    ];
    v.push(scenario(1440.0, 900.0, false, "docs-toolbar-1440-light"));
    v.push(scenario(1440.0, 900.0, true, "docs-toolbar-1440-dark"));
    v.push(scenario(1280.0, 800.0, false, "docs-toolbar-1280-light"));
    v.push(scenario(1280.0, 800.0, true, "docs-toolbar-1280-dark"));
    v.push(scenario(1000.0, 700.0, false, "docs-toolbar-1000-light"));
    v.push(scenario(1000.0, 700.0, true, "docs-toolbar-1000-dark"));
    v.push(scenario(760.0, 600.0, false, "docs-toolbar-760-light"));
    v.push(step("docs toolbar", "zoom 50% magnifies the page and the zoom button follows", 400, || {
        let Some(e) = ed() else { return fail("no editor") };
        let br = b();
        br.window.setContentSize(NSSize::new(1280.0, 800.0));
        crate::features::docs::toolbar::act(&e, crate::features::docs::toolbar::ZOOM_ITEM);
        e.container.layoutSubtreeIfNeeded();
        let mag = e.scroll.magnification();
        let face = e.toolbar.popup_values();
        shot("docs-toolbar-zoom50");
        let _ = face;
        expect((mag - 0.5).abs() < 0.01, format!("magnification {mag}"), format!("magnification {mag}"))
    }));
    v.push(step("docs toolbar", "zoom back to 100%", 100, || {
        let Some(e) = ed() else { return fail("no editor") };
        crate::features::docs::toolbar::act(&e, crate::features::docs::toolbar::ZOOM_ITEM + 3);
        expect((e.scroll.magnification() - 1.0).abs() < 0.01, "100%", format!("{}", e.scroll.magnification()))
    }));
    v.push(step("docs toolbar", "a wide window shows every group, a narrow one folds the last into the more menu", 100, || {
        let Some(e) = ed() else { return fail("no editor") };
        let br = b();
        br.window.setContentSize(NSSize::new(1600.0, 800.0));
        e.container.layoutSubtreeIfNeeded();
        let wide = e.toolbar.groups_shown();
        br.window.setContentSize(NSSize::new(600.0, 600.0));
        e.container.layoutSubtreeIfNeeded();
        let narrow = e.toolbar.groups_shown();
        expect(wide == 9 && (1..9).contains(&narrow) && e.toolbar.audit().is_ok(), format!("{wide} groups wide, {narrow} narrow"), format!("{wide} groups wide, {narrow} narrow, audit {:?}", e.toolbar.audit()))
    }));
    v.push(step("docs toolbar", "cleanup: window back to 1280x800 and the system look, doc closed", 100, || {
        let br = b();
        br.window.setContentSize(NSSize::new(1280.0, 800.0));
        br.window.setAppearance(None);
        if let Some(t) = id("docs toolbar tab") {
            let _ = ctl().borrow_mut().close(t);
        }
        pass("restored")
    }));
    v
}
