//! The "Onyx Docs" sidebar section: "All docs" (opens the home) and the five most recent docs.
//! Collapsible, hidden in private windows, in the sidebar's row style (hover box, body font).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility as _, NSAutoresizingMaskOptions, NSBezierPath, NSButton, NSEvent, NSImage, NSImageSymbolConfiguration, NSImageSymbolScale,
    NSImageView, NSLayoutAttribute, NSLineBreakMode, NSStackView, NSTextField, NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceLayoutOrientation,
    NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Text, Weight};

use super::home;
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::look::color;
use crate::features::window::theme_look::{Tone, look};

/// How many recent docs the section lists.
pub const RECENT: usize = 5;
/// The sidebar's group heading height ("Tabs", "Pinned").
const GROUP_HEIGHT: f64 = 26.0;

struct RowState {
    hovered: Cell<bool>,
    selected: Cell<bool>,
}

define_class!(
    /// A row of the section drawn like a tab row: rounded hover and selection fills.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocsSidebarRow"]
    #[ivars = RowState]
    struct DocRow;

    impl DocRow {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let tone = if self.ivars().selected.get() {
                Tone::Selected
            } else if self.ivars().hovered.get() {
                Tone::Hover
            } else {
                return;
            };
            color(tone).setFill();
            let r = look().radius;
            let b = self.bounds();
            // Inset so neighbouring rows' fills keep a gap, as the tab rows do.
            let rect = NSRect::new(NSPoint::new(b.origin.x, b.origin.y + 2.0), NSSize::new(b.size.width, b.size.height - 4.0));
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, r, r).fill();
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }
    }
);

struct Side {
    window: u64,
    cx: Rc<AppContext>,
    stack: Retained<NSStackView>,
    header: Retained<NSView>,
    chevron: Retained<NSImageView>,
    toggle: Retained<NSButton>,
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

/// The tabs' title font and size, so the section reads as part of the tab list.
fn style(cx: &AppContext, l: &NSTextField) {
    cx.typography.set_role_font(l, Role::TabTitle, Text::Body, Weight::Regular);
}

fn fixed_height(v: &NSView, h: f64) {
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    v.heightAnchor().constraintEqualToConstant(h).setActive(true);
}

/// The section for the window `cx` belongs to.
pub fn section(cx: &AppContext) -> Option<Retained<NSView>> {
    let b = crate::features::window::for_context(cx)?;
    let cx = &b.cx;
    let mtm = cx.mtm;
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(0.0);
    let rows = NSStackView::new(mtm);
    rows.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    rows.setAlignment(NSLayoutAttribute::Leading);
    rows.setSpacing(0.0);
    // The heading is laid out like the "Tabs" one: its label at (5, 4) in a 26 pt cell.
    let header = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(200.0, GROUP_HEIGHT)));
    let label = NSTextField::labelWithString(&NSString::from_str("Onyx Docs"), mtm);
    style(cx, &label);
    label.setTextColor(Some(&color(Tone::Ink3)));
    label.setFrame(NSRect::new(NSPoint::new(5.0, 4.0), NSSize::new(150.0, 16.0)));
    label.setAccessibilityElement(false);
    header.addSubview(&label);
    let chevron = NSImageView::new(mtm);
    chevron.setContentTintColor(Some(&color(Tone::Ink3)));
    chevron.setFrame(NSRect::new(NSPoint::new(200.0 - 22.0, 6.0), NSSize::new(14.0, 14.0)));
    chevron.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    chevron.setAccessibilityElement(false);
    header.addSubview(&chevron);
    let toggle = super::home_view::button("", mtm);
    toggle.setBordered(false);
    toggle.setTransparent(true);
    toggle.setFrame(header.bounds());
    toggle.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    header.addSubview(&toggle);
    fixed_height(&header, GROUP_HEIGHT);
    stack.addArrangedSubview(&header);
    stack.addArrangedSubview(&rows);
    rows.setTranslatesAutoresizingMaskIntoConstraints(false);
    for v in [&*header, &*rows] {
        v.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor()).setActive(true);
    }
    let side = Rc::new(Side {
        window: b.id,
        cx: cx.clone(),
        stack: stack.clone(),
        header,
        chevron,
        toggle,
        rows,
        collapsed: Cell::new(false),
        target: FnTarget::new(mtm),
        titles: RefCell::default(),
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

/// Self-test: whether the section's rows start where the tab rows' icons do (icon at x 4).
#[allow(dead_code, reason = "the self-test")]
pub fn row_icon_x(window: u64) -> Option<f64> {
    let s = SIDES.with(|m| m.borrow().get(&window).cloned())?;
    let row = s.rows.arrangedSubviews().iter().next()?;
    row.subviews().iter().find_map(|v| v.downcast_ref::<NSImageView>().map(|i| i.frame().origin.x))
}

/// Self-test: presses the row titled `title`.
#[allow(dead_code, reason = "the self-test")]
pub fn press(window: u64, title: &str) -> bool {
    let Some(s) = SIDES.with(|m| m.borrow().get(&window).cloned()) else { return false };
    for row in s.rows.arrangedSubviews().iter() {
        for sub in row.subviews().iter() {
            if let Some(btn) = sub.downcast_ref::<NSButton>()
                && btn.accessibilityLabel().is_some_and(|l| l.to_string() == title)
            {
                // SAFETY: presses a button of this section on the main thread.
                unsafe { btn.performClick(None) };
                return true;
            }
        }
    }
    false
}

/// One row, built like a tab row: a 16 pt icon at x 4, the title at x 29, the tabs' font, height
/// and hover and selected fills.
fn row(s: &Rc<Side>, icon: &str, title: &str, selected: bool, action: impl Fn() + 'static) -> Retained<NSView> {
    let mtm = s.cx.mtm;
    let h = look().row_height;
    let y = (h - 16.0) / 2.0;
    let this = DocRow::alloc(mtm).set_ivars(RowState { hovered: Cell::new(false), selected: Cell::new(selected) });
    // SAFETY: NSView's designated initialiser on the freshly allocated subclass.
    let row: Retained<DocRow> = unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(200.0, h))] };
    // SAFETY: tracking areas hold their owner weakly; the row owns the area through its view.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            objc2::AnyThread::alloc(),
            NSRect::ZERO,
            NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect,
            Some(&*row as &objc2::runtime::AnyObject),
            None,
        )
    };
    row.addTrackingArea(&area);
    if let Some(img) = symbol(icon, title) {
        let iv = NSImageView::imageViewWithImage(&img, mtm);
        iv.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyUpOrDown);
        iv.setContentTintColor(Some(&color(Tone::Ink2)));
        iv.setFrame(NSRect::new(NSPoint::new(4.0, y), NSSize::new(16.0, 16.0)));
        iv.setAccessibilityElement(false);
        row.addSubview(&iv);
    }
    let text = NSTextField::labelWithString(&NSString::from_str(title), mtm);
    style(&s.cx, &text);
    text.setTextColor(Some(&color(Tone::Ink)));
    text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    text.setFrame(NSRect::new(NSPoint::new(29.0, y), NSSize::new(170.0, 16.0)));
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    text.setAccessibilityElement(false);
    row.addSubview(&text);
    let btn = super::home_view::button("", mtm);
    btn.setBordered(false);
    btn.setTransparent(true);
    btn.setFrame(row.bounds());
    btn.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    btn.setAccessibilityLabel(Some(&NSString::from_str(title)));
    s.target.bind(&btn, move |_| action());
    row.addSubview(&btn);
    fixed_height(&row, h);
    Retained::into_super(row)
}

/// What the shown tab is: the home, or a doc.
fn shown_kind(s: &Side) -> (bool, Option<uuid::Uuid>) {
    let Ok(c) = s.cx.controller.try_borrow() else { return (false, None) };
    let url = c.selected().and_then(|t| c.tree().item(t).and_then(|i| i.url().cloned()));
    url.map_or((false, None), |u| (super::is_home_url(&u), super::doc_id_of(&u)))
}

fn refresh(s: &Rc<Side>) {
    let private = s.cx.controller.try_borrow().is_ok_and(|c| c.is_private());
    s.stack.setHidden(private);
    s.chevron.setImage(symbol(if s.collapsed.get() { "chevron.right" } else { "chevron.down" }, "").as_deref());
    s.toggle.setToolTip(Some(&NSString::from_str(if s.collapsed.get() { "Show Onyx Docs" } else { "Hide Onyx Docs" })));
    s.toggle.setAccessibilityLabel(Some(&NSString::from_str(if s.collapsed.get() { "Onyx Docs, collapsed" } else { "Onyx Docs, expanded" })));
    for v in s.rows.arrangedSubviews().iter() {
        s.rows.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    s.target.reset();
    let weak = Rc::downgrade(s);
    s.target.bind(&s.toggle, move |_| {
        if let Some(s) = weak.upgrade() {
            s.collapsed.set(!s.collapsed.get());
            refresh(&s);
        }
    });
    let mut titles = Vec::new();
    s.rows.setHidden(s.collapsed.get() || private);
    if !(s.collapsed.get() || private) {
        let w = s.window;
        let (home_shown, doc_shown) = shown_kind(s);
        titles.push("All docs".to_owned());
        s.rows.addArrangedSubview(&row(s, "doc.on.doc", "All docs", home_shown, move || {
            if let Some(b) = crate::features::window::find(w) {
                super::open_home(&b);
            }
        }));
        for e in home::recent(&s.cx).into_iter().take(RECENT) {
            titles.push(e.title.clone());
            let id = e.id;
            s.rows.addArrangedSubview(&row(s, "doc.text", &e.title, doc_shown == Some(id), move || super::home_view::open(w, id, false)));
        }
        for v in s.rows.arrangedSubviews().iter() {
            v.widthAnchor().constraintEqualToAnchor(&s.rows.widthAnchor()).setActive(true);
        }
    }
    *s.titles.borrow_mut() = titles;
    let _ = &s.header;
}
