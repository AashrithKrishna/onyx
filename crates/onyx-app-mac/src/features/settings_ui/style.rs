//! The Settings window's look: teal palette helpers, the sidebar icon tile, the on/off toggle
//! (an `NSSwitch` takes the user's accent colour, which can be anything) and the pieces
//! contributed pages use to match the cards.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityCheckBoxRole, NSAccessibilityPostNotification,
    NSAccessibilityValueChangedNotification, NSBezierPath, NSColor, NSControl, NSEvent,
    NSGradient, NSImage, NSTableRowView, NSView,
};
use objc2_foundation::{NSArray, NSNumber, NSPoint, NSRect, NSSize, NSString};
use onyx_settings::Tab;

use super::present;

pub fn hex(rgb: u32, alpha: f64) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), alpha)
}

/// Whether macOS asks for more contrast: text, borders and fills get stronger.
pub fn high_contrast() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

fn boost(alpha: f64) -> f64 {
    if high_contrast() { (alpha * 1.6 + 0.2).min(1.0) } else { alpha }
}

pub fn ink(alpha: f64) -> Retained<NSColor> {
    hex(present::INK, boost(alpha))
}

pub fn glass(alpha: f64) -> Retained<NSColor> {
    hex(0xffffff, boost(alpha))
}

/// The accent chosen in Settings (`ui.accent`) when there is one, else `default`.
fn accent_or(default: u32) -> Retained<NSColor> {
    let look = crate::features::window::theme_look::look();
    match look.accent.filter(|_| look.accent_wash) {
        Some(c) => NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], 1.0),
        None => hex(default, 1.0),
    }
}

pub fn highlight() -> Retained<NSColor> {
    accent_or(present::HIGHLIGHT)
}

fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (f64::from((a >> s) & 0xff), f64::from((b >> s) & 0xff));
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// The tab's tint as a rich tile colour: saturation lifted (greys stay grey) and the value
/// pulled down a little so a white glyph reads on it, as in System Settings.
fn deepen(tint: u32) -> u32 {
    let c = |s: u32| f64::from((tint >> s) & 0xff) / 255.0;
    let (r, g, b) = (c(16), c(8), c(0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let sat = if max > 0.0 { d / max } else { 0.0 };
    let hue = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let (sat, val) = (if sat > 0.25 { sat + (1.0 - sat) * 0.55 } else { sat * 0.9 }, (max * 0.86).min(0.9));
    let (ch, x) = (val * sat, val * sat * (1.0 - ((hue % 2.0) - 1.0).abs()));
    let m = val - ch;
    let (r, g, b) = match hue as u32 {
        0 => (ch, x, 0.0),
        1 => (x, ch, 0.0),
        2 => (0.0, ch, x),
        3 => (0.0, x, ch),
        4 => (x, 0.0, ch),
        _ => (ch, 0.0, x),
    };
    let to = |v: f64, s: u32| (((v + m) * 255.0).round() as u32) << s;
    to(r, 16) | to(g, 8) | to(b, 0)
}

/// `name` as a white SF Symbol at `size`.
fn symbol(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    // SAFETY: `NSImageSymbolConfiguration` is AppKit's (macOS 12+); every message here takes and
    // returns the objects typed, or nil.
    unsafe {
        let cls = objc2::class!(NSImageSymbolConfiguration);
        let sized: Option<Retained<AnyObject>> = msg_send![
            cls,
            configurationWithPointSize: size,
            weight: objc2_app_kit::NSFontWeightSemibold
        ];
        let white = NSArray::from_retained_slice(&[hex(0xffffff, 1.0)]);
        let colour: Option<Retained<AnyObject>> = msg_send![cls, configurationWithPaletteColors: &*white];
        let cfg: Option<Retained<AnyObject>> =
            msg_send![sized.as_deref()?, configurationByApplyingConfiguration: colour.as_deref()?];
        let styled: Option<Retained<NSImage>> = msg_send![&*img, imageWithSymbolConfiguration: cfg.as_deref()?];
        styled
    }
}

define_class!(
    /// A sidebar icon: a soft gradient tile (light on top, deeper below) with a thin inner
    /// highlight and edge, holding the tab's multicolour symbol.
    // SAFETY: NSView may be subclassed; the only ivar is a plain index.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsTile"]
    #[ivars = Cell<usize>]
    pub struct TileView;

    impl TileView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let tab = Tab::ALL[self.ivars().get().min(Tab::ALL.len() - 1)];
            let t = present::tile(tab);
            let b = self.bounds();
            let size = b.size.width;
            let r = NSRect::new(
                NSPoint::new(b.origin.x + 0.5, b.origin.y + 0.5),
                NSSize::new(size - 1.0, b.size.height - 1.0),
            );
            let radius = size * 0.23;
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius);
            // A rich gradient: a lighter top and the deepened tint below.
            let deep = deepen(t.tint);
            let colors = NSArray::from_retained_slice(&[
                hex(mix(deep, 0xffffff, 0.22), 1.0),
                hex(deep, 1.0),
            ]);
            if let Some(g) = NSGradient::initWithColors(NSGradient::alloc(), &colors) {
                g.drawInBezierPath_angle(&path, -90.0);
            }
            // The inner highlight: a white hairline along the top half only.
            objc2_app_kit::NSGraphicsContext::saveGraphicsState_class();
            path.addClip();
            NSBezierPath::bezierPathWithRect(NSRect::new(
                NSPoint::new(0.0, size * 0.5),
                NSSize::new(size, size * 0.5),
            ))
            .addClip();
            let inner = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                NSRect::new(
                    NSPoint::new(r.origin.x + 0.5, r.origin.y + 0.5),
                    NSSize::new(r.size.width - 1.0, r.size.height - 1.0),
                ),
                radius - 0.5,
                radius - 0.5,
            );
            inner.setLineWidth(1.0);
            NSColor::whiteColor().colorWithAlphaComponent(0.85).setStroke();
            inner.stroke();
            objc2_app_kit::NSGraphicsContext::restoreGraphicsState_class();
            NSColor::blackColor().colorWithAlphaComponent(0.18).setStroke();
            path.setLineWidth(0.5);
            path.stroke();
            // A white glyph, large: about 60% of the tile.
            if let Some(img) = symbol(t.symbol, size * 0.6) {
                let g = img.size();
                let k = (size * 0.7 / g.width).min(size * 0.7 / g.height).min(1.0);
                let (w, h) = (g.width * k, g.height * k);
                img.drawInRect(NSRect::new(
                    NSPoint::new((b.size.width - w) / 2.0, (b.size.height - h) / 2.0),
                    NSSize::new(w, h),
                ));
            }
        }
    }
);

impl TileView {
    pub fn new(mtm: MainThreadMarker, tab_index: usize, size: f64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(tab_index));
        // SAFETY: NSView's designated initialiser.
        let v: Retained<Self> = unsafe {
            msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(size, size))]
        };
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        v.widthAnchor().constraintEqualToConstant(size).setActive(true);
        v.heightAnchor().constraintEqualToConstant(size).setActive(true);
        v.setAccessibilityElement(false);
        v
    }
}

/// The on colour of a toggle: the welcome tour's highlight, a little deeper so a white knob
/// reads on it.
const TOGGLE_ON: u32 = 0x3fb5a2;

define_class!(
    /// An on/off switch drawn in the window's teal. A control with a target and action like
    /// `NSSwitch`; `integerValue` is 1 when on. Space toggles it while it has focus.
    // SAFETY: NSControl may be subclassed; the only ivar is the state.
    #[unsafe(super(NSControl))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsToggle"]
    #[ivars = Cell<bool>]
    pub struct Toggle;

    impl Toggle {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let on = self.ivars().get();
            let b = self.bounds();
            let track = NSRect::new(
                NSPoint::new(b.origin.x + 1.0, b.origin.y + (b.size.height - 22.0) / 2.0),
                NSSize::new(b.size.width - 2.0, 22.0),
            );
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track, 11.0, 11.0);
            if on {
                accent_or(TOGGLE_ON).setFill();
                path.fill();
            } else {
                glass(0.16).setFill();
                path.fill();
                glass(0.35).setStroke();
                path.setLineWidth(1.0);
                path.stroke();
            }
            let d = 18.0;
            let x = if on { track.origin.x + track.size.width - 2.0 - d } else { track.origin.x + 2.0 };
            let knob = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(x, track.origin.y + 2.0),
                NSSize::new(d, d),
            ));
            NSColor::blackColor().colorWithAlphaComponent(0.25).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(x, track.origin.y + 1.0),
                NSSize::new(d, d),
            ))
            .fill();
            NSColor::whiteColor().colorWithAlphaComponent(if on { 1.0 } else { 0.9 }).setFill();
            knob.fill();
        }

        #[unsafe(method(intrinsicContentSize))]
        fn intrinsic(&self) -> NSSize {
            NSSize::new(40.0, 24.0)
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        // Without this a click on an inactive window only activates it and the switch never
        // sees it: the user clicks twice.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if self.isEnabled() {
                self.flip();
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // Space; anything else goes on to the next responder (Tab moves focus).
            if event.keyCode() == 49 && self.isEnabled() {
                self.flip();
            } else {
                // SAFETY: forwards the event to the superclass.
                unsafe { let () = msg_send![super(self), keyDown: event]; }
            }
        }

        #[unsafe(method(integerValue))]
        fn integer_value(&self) -> isize {
            isize::from(self.ivars().get())
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring_mask(&self) {
            let b = self.bounds();
            let r = NSRect::new(
                NSPoint::new(b.origin.x + 1.0, b.origin.y + (b.size.height - 22.0) / 2.0),
                NSSize::new(b.size.width - 2.0, 22.0),
            );
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 11.0, 11.0).fill();
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_mask_bounds(&self) -> NSRect {
            self.bounds()
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value(&self) -> Option<Retained<AnyObject>> {
            let n = NSNumber::new_i32(i32::from(self.ivars().get()));
            Some(Retained::into_super(Retained::into_super(n)).into())
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            let enabled = self.isEnabled();
            if enabled {
                self.flip();
            }
            enabled
        }

        /// A cell-less control gets no click from NSControl's `performClick:`; flip like a press,
        /// so key equivalents, automation and the self-test reach the action too.
        #[unsafe(method(performClick:))]
        fn perform_click(&self, _sender: Option<&AnyObject>) {
            if self.isEnabled() {
                self.flip();
            }
        }
    }
);

impl Toggle {
    pub fn new(mtm: MainThreadMarker, on: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(on));
        // SAFETY: NSView's designated initialiser.
        let t: Retained<Self> = unsafe {
            msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(40.0, 24.0))]
        };
        t.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        t.setAccessibilityRole(Some(unsafe { NSAccessibilityCheckBoxRole }));
        t.setAccessibilitySubrole(Some(&NSString::from_str("AXSwitch")));
        t
    }

    pub fn is_on(&self) -> bool {
        self.ivars().get()
    }

    pub fn set_on(&self, on: bool) {
        self.ivars().set(on);
        NSView::setNeedsDisplay(self, true);
    }

    fn flip(&self) {
        self.set_on(!self.is_on());
        // VoiceOver reads the new state ("on", "off") after a click, a press or Space.
        // SAFETY: posts a public accessibility notification for this live view.
        unsafe {
            NSAccessibilityPostNotification(self, NSAccessibilityValueChangedNotification);
        }
        // SAFETY: sends the control's own action to its own target.
        unsafe { self.sendAction_to(self.action(), self.target().as_deref()) };
    }
}

define_class!(
    /// A selected table row: a soft teal wash instead of the system accent colour.
    // SAFETY: NSTableRowView may be subclassed; no ivars.
    #[unsafe(super(NSTableRowView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsRowView"]
    pub struct RowView;

    impl RowView {
        #[unsafe(method(drawSelectionInRect:))]
        fn draw_selection(&self, _dirty: NSRect) {
            let b = self.bounds();
            let r = NSRect::new(
                NSPoint::new(b.origin.x + 6.0, b.origin.y + 1.0),
                NSSize::new(b.size.width - 12.0, b.size.height - 2.0),
            );
            hex(present::HIGHLIGHT, 0.22).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 6.0, 6.0).fill();
        }

        #[unsafe(method(isEmphasized))]
        fn is_emphasized(&self) -> bool {
            false
        }
    }
);

impl RowView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// A text field in the window's look: no system bezel (it is a near-black well that ignores
/// colours), light text; put it in a `well` for the teal input box.
pub fn style_field(f: &objc2_app_kit::NSTextField) {
    f.setBezeled(false);
    f.setDrawsBackground(false);
    f.setTextColor(Some(&ink(1.0)));
}

define_class!(
    /// The input box behind a text field: rounded, a deep translucent teal with a hairline edge.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsWell"]
    pub struct WellView;

    impl WellView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let r = NSRect::new(
                NSPoint::new(b.origin.x + 0.5, b.origin.y + 0.5),
                NSSize::new(b.size.width - 1.0, b.size.height - 1.0),
            );
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 7.0, 7.0);
            hex(0x06242a, 0.5).setFill();
            path.fill();
            glass(0.24).setStroke();
            path.setLineWidth(if high_contrast() { 1.0 } else { 0.5 });
            path.stroke();
        }
    }
);

/// `f` (already `style_field`ed) inside a `WellView`, inset so the text clears the edge.
pub fn well(mtm: MainThreadMarker, f: &objc2_app_kit::NSTextField) -> Retained<NSView> {
    // SAFETY: NSView's `init`.
    let w: Retained<WellView> = unsafe { msg_send![WellView::alloc(mtm), init] };
    w.addSubview(f);
    f.setTranslatesAutoresizingMaskIntoConstraints(false);
    for c in [
        f.leadingAnchor().constraintEqualToAnchor_constant(&w.leadingAnchor(), 8.0),
        f.trailingAnchor().constraintEqualToAnchor_constant(&w.trailingAnchor(), -8.0),
        f.topAnchor().constraintEqualToAnchor_constant(&w.topAnchor(), 4.0),
        f.bottomAnchor().constraintEqualToAnchor_constant(&w.bottomAnchor(), -4.0),
    ] {
        c.setActive(true);
    }
    Retained::into_super(w)
}

/// A table in the window's look: no grey background, header or grid, roomy rows, light text.
/// The caller supplies `RowView`s (teal selection) from its delegate.
pub fn style_table(table: &objc2_app_kit::NSTableView, scroll: &objc2_app_kit::NSScrollView) {
    table.setBackgroundColor(&NSColor::clearColor());
    table.setHeaderView(None);
    table.setRowHeight(28.0);
    table.setIntercellSpacing(NSSize::new(0.0, 0.0));
    table.setGridStyleMask(objc2_app_kit::NSTableViewGridLineStyle::empty());
    table.setUsesAlternatingRowBackgroundColors(false);
    table.setColumnAutoresizingStyle(objc2_app_kit::NSTableViewColumnAutoresizingStyle::FirstColumnOnlyAutoresizingStyle);
    scroll.setDrawsBackground(false);
    scroll.setBorderType(objc2_app_kit::NSBorderType::NoBorder);
    scroll.contentView().setDrawsBackground(false);
    for col in table.tableColumns().iter() {
        // SAFETY: a column's data cell is an `NSTextFieldCell`; these setters take the types
        // given.
        unsafe {
            let cell: Retained<AnyObject> = msg_send![&*col, dataCell];
            let font = crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular);
            let () = msg_send![&*cell, setFont: &*font];
            let () = msg_send![&*cell, setTextColor: &*ink(0.92)];
            let () = msg_send![&*cell, setLineBreakMode: objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::deepen;

    #[test]
    fn deepen_is_richer_and_darker_but_greys_stay_grey() {
        // A pale teal tint gets more saturated.
        let t = deepen(0x66ccd9);
        let ch = |c: u32, s: u32| ((c >> s) & 0xff) as i32;
        assert!(ch(t, 16) < 0x66 && ch(t, 0) > 0x80, "{t:06x}");
        // Neutral stays neutral.
        let g = deepen(0x999999);
        assert_eq!(ch(g, 16), ch(g, 8));
        assert_eq!(ch(g, 8), ch(g, 0));
    }
}
