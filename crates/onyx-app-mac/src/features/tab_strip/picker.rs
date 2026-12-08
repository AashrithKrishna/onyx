//! Three small preview cards for choosing the tab layout, on Settings > Layout and in the
//! welcome tour's own page. Choosing one sets `layout.tabs`, which every window applies live.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSCellImagePosition, NSColor, NSImage, NSLayoutAttribute,
    NSStackView, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Text, Weight};
use onyx_core::layout::TabLayout;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

type Cards = Rc<RefCell<Vec<(TabLayout, Retained<NSButton>)>>>;
const CARD: NSSize = NSSize { width: 132.0, height: 84.0 };

thread_local! {
    static TARGET: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
}

fn fill(c: &Retained<NSColor>, r: NSRect, radius: f64) {
    c.setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius).fill();
}

/// A little window drawn in the current colours: its sidebar, tab strip and page.
fn preview(t: TabLayout) -> Retained<NSImage> {
    let block = block2::RcBlock::new(move |r: NSRect| -> Bool {
        let (w, h) = (r.size.width, r.size.height);
        fill(&color(Tone::Glass2), r, 9.0);
        let pad = 6.0;
        let ink = color(Tone::Ink3);
        let strip = matches!(t, TabLayout::Horizontal | TabLayout::Both);
        let side = matches!(t, TabLayout::Vertical | TabLayout::Both);
        let top = if strip { 16.0 } else { 0.0 };
        let side_w = if side { 34.0 } else { 0.0 };
        if strip {
            // Three tabs, the first selected.
            let x0 = if side { side_w + pad * 2.0 } else { pad };
            for k in 0..3 {
                let x = x0 + k as f64 * 24.0;
                let tab = NSRect::new(NSPoint::new(x, h - pad - 10.0), NSSize::new(21.0, 9.0));
                fill(&if k == 0 { color(Tone::Selected) } else { ink.colorWithAlphaComponent(0.4) }, tab, 3.0);
            }
        }
        if side {
            for k in 0..(if strip { 2 } else { 5 }) {
                let row = NSRect::new(
                    NSPoint::new(pad, h - pad - 8.0 - k as f64 * 11.0),
                    NSSize::new(side_w, 7.0),
                );
                fill(&if k == 0 && !strip { color(Tone::Selected) } else { ink.colorWithAlphaComponent(0.4) }, row, 3.0);
            }
        }
        let page = NSRect::new(
            NSPoint::new(pad + if side { side_w + pad } else { 0.0 }, pad),
            NSSize::new(w - pad * 2.0 - if side { side_w + pad } else { 0.0 }, h - pad * 2.0 - top - 2.0),
        );
        fill(&NSColor::textBackgroundColor(), page, 5.0);
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(CARD, false, &block)
}

/// The Layout tab's card: three previews, the current one outlined.
pub(crate) fn body(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    let target = TARGET.with(|t| t.borrow_mut().get_or_insert_with(|| FnTarget::new(mtm)).clone());
    target.reset();
    let now = crate::features::window::layout::read(&cx.settings.borrow()).tabs;
    let cards = Cards::default();
    let row = cards_row(mtm, &target, now, &cards, |t| {
        if let Some(cx) = crate::context::context() {
            crate::features::settings_ui::set(&cx, "layout.tabs", t.as_setting().into());
        }
    });
    crate::features::settings_ui::window::titled_card(
        mtm,
        "Tab layout",
        &[crate::features::settings_ui::window::wide_row(mtm, &row, 10.0, 10.0)],
    )
}

/// The three cards in a row; `choose` runs with the layout clicked.
pub(crate) fn cards_row(
    mtm: MainThreadMarker,
    target: &FnTarget,
    now: TabLayout,
    cards: &Cards,
    choose: impl Fn(TabLayout) + 'static,
) -> Retained<NSStackView> {
    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::Top);
    row.setSpacing(16.0);
    let choose = Rc::new(choose);
    for t in TabLayout::ALL {
        let b = NSButton::new(mtm);
        b.setImage(Some(&preview(t)));
        b.setTitle(&NSString::from_str(t.title()));
        b.setImagePosition(NSCellImagePosition::ImageAbove);
        b.setBordered(false);
        b.setWantsLayer(true);
        crate::context::Typography.set_role_font(&b, Role::Ui, Text::Body, Weight::Regular);
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, tab layout", t.title()))));
        b.setAccessibilitySelected(t == now);
        mark(&b, t == now);
        let (cards2, choose2) = (cards.clone(), choose.clone());
        target.bind(&b, move |_| {
            for (other, button) in cards2.borrow().iter() {
                mark(button, *other == t);
                button.setAccessibilitySelected(*other == t);
            }
            choose2(t);
        });
        cards.borrow_mut().push((t, b.clone()));
        row.addArrangedSubview(&b);
    }
    row
}

/// Outlines a card as the chosen one.
fn mark(b: &NSButton, on: bool) {
    if let Some(layer) = b.layer() {
        layer.setCornerRadius(11.0);
        layer.setBorderWidth(if on { 2.0 } else { 0.0 });
        // SAFETY: the layer's border colour takes a CGColor, which the NSColor makes.
        layer.setBorderColor(Some(&color(Tone::Ink).CGColor()));
    }
}
