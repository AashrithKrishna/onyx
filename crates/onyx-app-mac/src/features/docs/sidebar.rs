//! The "Onyx Docs" sidebar section: "All docs" (opens the home) and the five most recent docs.
//! Collapsible, hidden in private windows, in the sidebar's row style (hover box, body font).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility as _,
    NSButton,  NSImage, NSImageSymbolConfiguration, NSImageSymbolScale, NSLayoutAttribute, NSStackView,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Text, Weight};

use super::home;
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::sidebar::hover_box::HoverBox;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

/// How many recent docs the section lists.
pub const RECENT: usize = 5;
const ROW: f64 = 28.0;

struct Side {
    window: u64,
    cx: Rc<AppContext>,
    stack: Retained<NSStackView>,
    header: Retained<NSButton>,
    rows: Retained<NSStackView>,
    collapsed: Cell<bool>,
    target: Retained<FnTarget>,
    /// Row titles, for the self-test.
    titles: RefCell<Vec<String>>,
}

thread_local! {
    static SIDES: RefCell<HashMap<u64, Rc<Side>>> = RefCell::default();
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))?;
    let cfg = NSImageSymbolConfiguration::configurationWithScale(NSImageSymbolScale::Small);
    img.imageWithSymbolConfiguration(&cfg)
}

/// The section for the window `cx` belongs to.
pub fn section(cx: &Rc<AppContext>) -> Option<Retained<NSView>> {
    let b = crate::features::window::for_context(cx)?;
    let mtm = cx.mtm;
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(2.0);
    let rows = NSStackView::new(mtm);
    rows.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    rows.setAlignment(NSLayoutAttribute::Leading);
    rows.setSpacing(2.0);
    let header = super::home_view::button("Onyx Docs", mtm);
    header.setBordered(false);
    header.setAlignment(objc2_app_kit::NSTextAlignment::Left);
    header.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageTrailing);
    header.setContentTintColor(Some(&color(Tone::Ink2)));
    header.setAccessibilityLabel(Some(&NSString::from_str("Onyx Docs section")));
    cx.typography.set_role_font(&header, Role::Ui, Text::Label, Weight::Semibold);
    stack.addArrangedSubview(&header);
    stack.addArrangedSubview(&rows);
    rows.setTranslatesAutoresizingMaskIntoConstraints(false);
    rows.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    let side = Rc::new(Side { window: b.id, cx: cx.clone(), stack: stack.clone(), header, rows, collapsed: Cell::new(false), target: FnTarget::new(mtm), titles: RefCell::default() });
    let weak = Rc::downgrade(&side);
    side.target.bind(&side.header, move |_| {
        if let Some(s) = weak.upgrade() {
            s.collapsed.set(!s.collapsed.get());
            refresh(&s);
        }
    });
    refresh(&side);
    SIDES.with(|m| m.borrow_mut().insert(b.id, side));
    Some(Retained::into_super(stack))
}

/// The docs section again, for the window of `cx` (a doc was made, renamed, opened or removed).
pub fn refresh_for(cx: &AppContext) {
    let Some(b) = crate::features::window::for_context(cx) else { return };
    if let Some(s) = SIDES.with(|m| m.borrow().get(&b.id).cloned()) {
        refresh(&s);
    }
}

/// Every window's section.
pub fn refresh_all() {
    let all: Vec<Rc<Side>> = SIDES.with(|m| m.borrow().values().cloned().collect());
    for s in all {
        refresh(&s);
    }
}

pub fn forget_window(window: u64) {
    SIDES.with(|m| m.borrow_mut().remove(&window));
}

/// Self-test: (hidden, row titles) of window `window`'s section.
#[allow(dead_code, reason = "the self-test")]
pub fn state(window: u64) -> Option<(bool, Vec<String>)> {
    SIDES.with(|m| m.borrow().get(&window).map(|s| (s.stack.isHidden(), s.titles.borrow().clone())))
}

/// Self-test: presses the row titled `title`.
#[allow(dead_code, reason = "the self-test")]
pub fn press(window: u64, title: &str) -> bool {
    let Some(s) = SIDES.with(|m| m.borrow().get(&window).cloned()) else { return false };
    for row in s.rows.arrangedSubviews().iter() {
        for sub in row.subviews().iter() {
            if let Some(btn) = sub.downcast_ref::<NSButton>()
                && btn.title().to_string() == title
            {
                // SAFETY: presses a button of this section on the main thread.
                unsafe { btn.performClick(None) };
                return true;
            }
        }
    }
    false
}

fn row(s: &Rc<Side>, icon: &str, title: &str, action: impl Fn() + 'static) -> Retained<NSView> {
    let mtm = s.cx.mtm;
    let btn = super::home_view::button(title, mtm);
    btn.setBordered(false);
    btn.setAlignment(objc2_app_kit::NSTextAlignment::Left);
    btn.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
    btn.setImageHugsTitle(true);
    btn.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    if let Some(img) = symbol(icon, title) {
        btn.setImage(Some(&img));
    }
    btn.setContentTintColor(Some(&color(Tone::Ink)));
    btn.setAccessibilityLabel(Some(&NSString::from_str(title)));
    s.cx.typography.set_role_font(&btn, Role::Ui, Text::Body, Weight::Regular);
    s.target.bind(&btn, move |_| action());
    let hover = HoverBox::framed(mtm, &btn, NSRect::new(NSPoint::ZERO, NSSize::new(200.0, ROW)));
    hover.setTranslatesAutoresizingMaskIntoConstraints(false);
    hover.heightAnchor().constraintEqualToConstant(ROW).setActive(true);
    Retained::into_super(hover)
}

fn refresh(s: &Rc<Side>) {
    let private = s.cx.controller.try_borrow().is_ok_and(|c| c.is_private());
    s.stack.setHidden(private);
    s.header.setImage(symbol(if s.collapsed.get() { "chevron.right" } else { "chevron.down" }, "").as_deref());
    s.header.setToolTip(Some(&NSString::from_str(if s.collapsed.get() { "Show Onyx Docs" } else { "Hide Onyx Docs" })));
    for v in s.rows.arrangedSubviews().iter() {
        s.rows.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    s.target.reset();
    // The header's binding goes with the reset: bind it again.
    let weak = Rc::downgrade(s);
    s.target.bind(&s.header, move |_| {
        if let Some(s) = weak.upgrade() {
            s.collapsed.set(!s.collapsed.get());
            refresh(&s);
        }
    });
    let mut titles = Vec::new();
    s.rows.setHidden(s.collapsed.get() || private);
    if !(s.collapsed.get() || private) {
        let w = s.window;
        titles.push("All docs".to_owned());
        s.rows.addArrangedSubview(&row(s, "doc.on.doc", "All docs", move || {
            if let Some(b) = crate::features::window::find(w) {
                super::open_home(&b);
            }
        }));
        for e in home::recent(&s.cx).into_iter().take(RECENT) {
            titles.push(e.title.clone());
            let id = e.id;
            s.rows.addArrangedSubview(&row(s, "doc.text", &e.title, move || super::home_view::open(w, id, false)));
        }
        for v in s.rows.arrangedSubviews().iter() {
            v.widthAnchor().constraintEqualToAnchor(&s.rows.widthAnchor()).setActive(true);
        }
    }
    *s.titles.borrow_mut() = titles;
}
