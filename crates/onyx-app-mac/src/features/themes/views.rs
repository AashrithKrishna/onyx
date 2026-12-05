//! The editor's two drawn controls, as in Zen's picker: the colour wheel with its draggable dots,
//! and the texture knob (sixteen ticks round a face; click cycles the texture, drag sets its
//! strength). Both hold a copy of the theme and report every change through `on_change`.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSAccessibilitySliderRole, NSAppearanceCustomization, NSBezierPath, NSColor, NSCompositingOperation,
    NSEvent, NSEventModifierFlags, NSGraphicsContext, NSImage, NSShadow, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::theme::harmony::color_from_position;
use onyx_core::theme::{DotKind, Harmony, Point, SpaceTheme, Texture};

use super::model::{self, texture_label};
use crate::features::window::look::rgba_image;

/// The wheel image and the primary's kind and lightness it was drawn for.
type WheelImage = ((DotKind, u8), Retained<NSImage>);

type OnChange = RefCell<Option<Box<dyn Fn(SpaceTheme)>>>;

/// Dot diameters, from Zen's picker CSS (the primary is the big one).
const DOT: f64 = 22.0;
const PRIMARY_DOT: f64 = 36.0;
/// The wheel image is rendered at this many pixels a side and scaled.
const WHEEL_PX: u32 = 192;

fn ns(c: [f64; 3], a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], a)
}

/// The wheel's colours for a primary of `kind` at `lightness`, transparent outside the circle.
fn wheel_pixels(kind: DotKind, lightness: u8) -> Vec<u8> {
    let n = WHEEL_PX;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let p = Point {
                x: (f64::from(x) + 0.5) / f64::from(n),
                y: (f64::from(y) + 0.5) / f64::from(n),
            };
            let d = (p.x - 0.5).hypot(p.y - 0.5);
            // A one-pixel soft rim.
            let a = ((0.5 - d) * f64::from(n)).clamp(0.0, 1.0);
            let (c, _) = color_from_position(p, kind, lightness);
            let pm = |v: f64| (v * a).round().clamp(0.0, 255.0) as u8;
            out.extend([pm(c.0), pm(c.1), pm(c.2), (a * 255.0).round() as u8]);
        }
    }
    out
}

pub struct WheelIvars {
    theme: RefCell<SpaceTheme>,
    dragging: Cell<Option<usize>>,
    /// The dot the arrow keys move.
    focused: Cell<usize>,
    image: RefCell<Option<WheelImage>>,
    on_change: OnChange,
}

define_class!(
    /// Zen's gradient pad: a square with a faint dot grid, the colour wheel for the primary's
    /// kind and lightness, and the dots. Click to place or move the primary, drag a dot,
    /// right-click a dot to remove it.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeWheel"]
    #[ivars = WheelIvars]
    pub struct Wheel;

    impl Wheel {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(w) = self.window() {
                w.makeFirstResponder(Some(self));
            }
            let p = self.point(event);
            self.press(p);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let p = self.point(event);
            self.drag_to(p);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().dragging.set(None);
        }

        /// Zen: a right-click on a dot removes it.
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            if let Some(i) = self.hit(self.point(event)) {
                let t = model::remove_dot(&self.theme(), i);
                self.ivars().focused.set(0);
                self.emit(t);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.handle_key(event) {
                // SAFETY: NSResponder's keyDown: passes the event up the chain.
                let () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            self.setNeedsDisplay(true);
            true
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            self.setNeedsDisplay(true);
            true
        }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSString>> {
            Some(NSString::from_str(&self.describe()))
        }
    }
);

impl Wheel {
    pub fn new(mtm: MainThreadMarker, side: f64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WheelIvars {
            theme: RefCell::new(model::blank()),
            dragging: Cell::new(None),
            focused: Cell::new(0),
            image: RefCell::default(),
            on_change: RefCell::default(),
        });
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(side, side));
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        for (anchor, size) in [(this.widthAnchor(), side), (this.heightAnchor(), side)] {
            anchor.constraintEqualToConstant(size).setActive(true);
        }
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        this.setAccessibilityLabel(Some(&NSString::from_str("Colour wheel")));
        this.setAccessibilityHelp(Some(&NSString::from_str(
            "Click to place or move the primary colour. Arrow keys move the selected colour, \
             Shift moves it further, Space selects the next colour, Delete removes it.",
        )));
        this
    }

    /// Self-test hook: a press, drag and release delivered straight to this view's own mouse
    /// handlers (an `NSEvent` built in-process, never posted to the system). `from` and `to` are
    /// pad positions in 0..1.
    pub fn test_mouse(&self, from: Point, to: Point) -> bool {
        use objc2_app_kit::NSEventType;
        let Some(window) = self.window() else {
            // Not in a window (the popover is not on screen): the same press and drag handling,
            // fed the pad positions directly.
            self.press(from);
            self.drag_to(to);
            self.ivars().dragging.set(None);
            return true;
        };
        let at = |p: Point| self.convertPoint_toView(self.to_view(p), None);
        let make = |kind: NSEventType, p: Point| {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                at(p),
                objc2_app_kit::NSEventModifierFlags::empty(),
                0.0,
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
        };
        let (Some(down), Some(drag), Some(up)) = (
            make(NSEventType::LeftMouseDown, from),
            make(NSEventType::LeftMouseDragged, to),
            make(NSEventType::LeftMouseUp, to),
        ) else {
            return false;
        };
        // SAFETY: the events are valid mouse events for this view's window.
        unsafe {
            let () = msg_send![self, mouseDown: &*down];
            let () = msg_send![self, mouseDragged: &*drag];
            let () = msg_send![self, mouseUp: &*up];
        }
        true
    }

    /// A press at pad position `p`: grabs the dot under it, or places or moves the primary.
    fn press(&self, p: Point) {
        match self.hit(p) {
            Some(i) => {
                self.ivars().dragging.set(Some(i));
                self.ivars().focused.set(i);
                self.setNeedsDisplay(true);
            }
            None => {
                let t = model::click(&self.theme(), p);
                self.ivars().focused.set(0);
                self.emit(t);
            }
        }
    }

    /// The pointer moved to `p` with the button down: drags the grabbed dot.
    fn drag_to(&self, p: Point) {
        if let Some(i) = self.ivars().dragging.get() {
            let t = model::drag(&self.theme(), i, p);
            self.emit(t);
        }
    }

    pub fn set_on_change(&self, f: Box<dyn Fn(SpaceTheme)>) {
        *self.ivars().on_change.borrow_mut() = Some(f);
    }

    pub fn set_theme(&self, theme: &SpaceTheme) {
        if *self.ivars().theme.borrow() != *theme {
            *self.ivars().theme.borrow_mut() = theme.clone();
            let n = theme.dots.len();
            if self.ivars().focused.get() >= n {
                self.ivars().focused.set(0);
            }
            self.setNeedsDisplay(true);
        }
    }

    fn theme(&self) -> SpaceTheme {
        self.ivars().theme.borrow().clone()
    }

    fn emit(&self, t: SpaceTheme) {
        self.set_theme(&t);
        if let Some(f) = &*self.ivars().on_change.borrow() {
            f(t);
        }
    }

    /// The pad's square, inset so a dot on the rim stays inside the view.
    fn pad(&self) -> NSRect {
        let b = self.bounds();
        let inset = PRIMARY_DOT / 2.0 + 4.0;
        NSRect::new(
            NSPoint::new(inset, inset),
            NSSize::new(b.size.width - 2.0 * inset, b.size.height - 2.0 * inset),
        )
    }

    fn point(&self, event: &NSEvent) -> Point {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let r = self.pad();
        Point {
            x: (p.x - r.origin.x) / r.size.width,
            y: (p.y - r.origin.y) / r.size.height,
        }
    }

    fn to_view(&self, p: Point) -> NSPoint {
        let r = self.pad();
        NSPoint::new(
            r.origin.x + p.x * r.size.width,
            r.origin.y + p.y * r.size.height,
        )
    }

    /// The dot under `p`; the primary wins where they overlap.
    fn hit(&self, p: Point) -> Option<usize> {
        let theme = self.ivars().theme.borrow();
        let at = self.to_view(p);
        // Custom colours are not on the wheel (Zen), so they cannot be grabbed there.
        let mut order: Vec<usize> = (0..theme.dots.len()).filter(|&i| !theme.dots[i].custom).collect();
        order.sort_by_key(|&i| !theme.dots[i].primary);
        order.into_iter().find(|&i| {
            let d = &theme.dots[i];
            let c = self.to_view(d.position);
            let r = if d.primary { PRIMARY_DOT } else { DOT } / 2.0 + 3.0;
            (c.x - at.x).hypot(c.y - at.y) <= r
        })
    }

    fn handle_key(&self, event: &NSEvent) -> bool {
        let Some(chars) = event.charactersIgnoringModifiers() else {
            return false;
        };
        let theme = self.theme();
        if theme.dots.is_empty() {
            return false;
        }
        let i = self.ivars().focused.get().min(theme.dots.len() - 1);
        let step = if event
            .modifierFlags()
            .contains(NSEventModifierFlags::Shift)
        {
            0.10
        } else {
            0.02
        };
        let c = chars.to_string().chars().next().unwrap_or('\0') as u32;
        // NSUpArrowFunctionKey and friends, Delete, forward delete, space.
        let (dx, dy) = match c {
            0xF700 => (0.0, -step),
            0xF701 => (0.0, step),
            0xF702 => (-step, 0.0),
            0xF703 => (step, 0.0),
            0x7F | 0xF728 => {
                if !theme.dots[i].primary {
                    self.ivars().focused.set(0);
                    self.emit(model::remove_dot(&theme, i));
                }
                return true;
            }
            0x20 => {
                self.ivars().focused.set((i + 1) % theme.dots.len());
                self.setNeedsDisplay(true);
                return true;
            }
            _ => return false,
        };
        // A companion only moves on its own in the free harmony; otherwise move the primary.
        let i = if theme.dots[i].primary || theme.harmony == Harmony::Floating {
            i
        } else {
            theme.dots.iter().position(|d| d.primary).unwrap_or(0)
        };
        let target = model::nudge(theme.dots[i].position, dx, dy);
        self.emit(model::drag(&theme, i, target));
        true
    }

    fn describe(&self) -> String {
        let theme = self.ivars().theme.borrow();
        if theme.dots.is_empty() {
            return "No colours. Click to add one.".into();
        }
        let selected = self.ivars().focused.get();
        theme
            .dots
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mark = if i == selected { ", selected" } else { "" };
                format!("{}{mark}", model::dot_label(d, i))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn wheel_image(&self, kind: DotKind, lightness: u8) -> Option<Retained<NSImage>> {
        let key = (kind, lightness);
        if let Some((k, image)) = &*self.ivars().image.borrow()
            && *k == key
        {
            return Some(image.clone());
        }
        let image = rgba_image(WHEEL_PX, WHEEL_PX, &wheel_pixels(kind, lightness))?;
        *self.ivars().image.borrow_mut() = Some((key, image.clone()));
        Some(image)
    }

    fn draw(&self) {
        let bounds = self.bounds();
        let theme = self.theme();
        let dark = crate::features::window::look::is_dark(&self.effectiveAppearance());
        let fg = if dark { [1.0; 3] } else { [0.0; 3] };
        // The pad: Zen's contrast tint with a 6 pt dot grid.
        let pad = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 12.0, 12.0);
        ns(fg, 0.05).setFill();
        pad.fill();
        ns(fg, if dark { 0.06 } else { 0.1 }).setFill();
        let mut y = 3.0;
        while y < bounds.size.height {
            let mut x = 3.0;
            while x < bounds.size.width {
                NSBezierPath::fillRect(NSRect::new(NSPoint::new(x, y), NSSize::new(1.0, 1.0)));
                x += 6.0;
            }
            y += 6.0;
        }
        // The wheel the primary's colour comes from.
        let primary = theme
            .dots
            .iter()
            .find(|d| d.primary && !d.custom)
            .or_else(|| theme.dots.iter().find(|d| !d.custom));
        let (kind, lightness) = primary.map_or((DotKind::Wheel, 50), |d| (d.kind, d.lightness));
        if let Some(image) = self.wheel_image(kind, lightness) {
            // SAFETY: no hints dictionary; the rects and operation are plain values.
            unsafe {
                image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                    self.pad(),
                    NSRect::ZERO,
                    NSCompositingOperation::SourceOver,
                    0.9,
                    true,
                    None,
                );
            }
        }
        // Lines from the primary to its companions, as Zen draws them.
        if let Some(p) = primary {
            let from = self.to_view(p.position);
            ns([1.0; 3], 0.6).setStroke();
            for d in theme.dots.iter().filter(|d| !d.primary && !d.custom) {
                let line = NSBezierPath::bezierPath();
                line.moveToPoint(from);
                line.lineToPoint(self.to_view(d.position));
                line.setLineWidth(1.5);
                line.stroke();
            }
        }
        let focused = self
            .window()
            .and_then(|w| w.firstResponder())
            .is_some_and(|r| std::ptr::eq(&*r as *const _ as *const (), self as *const _ as *const ()));
        let mut order: Vec<usize> = (0..theme.dots.len()).filter(|&i| !theme.dots[i].custom).collect();
        order.sort_by_key(|&i| theme.dots[i].primary);
        for i in order {
            let d = &theme.dots[i];
            let size = if d.primary { PRIMARY_DOT } else { DOT };
            let border = if d.primary { 5.0 } else { 3.0 };
            let c = self.to_view(d.position);
            let rect = NSRect::new(
                NSPoint::new(c.x - size / 2.0, c.y - size / 2.0),
                NSSize::new(size, size),
            );
            NSGraphicsContext::saveGraphicsState_class();
            let shadow = NSShadow::new();
            shadow.setShadowColor(Some(&ns([0.0; 3], 0.3)));
            shadow.setShadowBlurRadius(4.0);
            shadow.setShadowOffset(NSSize::new(0.0, -1.0));
            shadow.set();
            ns([1.0; 3], 1.0).setFill();
            NSBezierPath::bezierPathWithOvalInRect(rect).fill();
            NSGraphicsContext::restoreGraphicsState_class();
            let inner = NSRect::new(
                NSPoint::new(rect.origin.x + border, rect.origin.y + border),
                NSSize::new(size - 2.0 * border, size - 2.0 * border),
            );
            ns([d.rgb.0 / 255.0, d.rgb.1 / 255.0, d.rgb.2 / 255.0], 1.0).setFill();
            NSBezierPath::bezierPathWithOvalInRect(inner).fill();
            if focused && i == self.ivars().focused.get() {
                let ring = NSRect::new(
                    NSPoint::new(rect.origin.x - 3.0, rect.origin.y - 3.0),
                    NSSize::new(size + 6.0, size + 6.0),
                );
                NSColor::keyboardFocusIndicatorColor().setStroke();
                let path = NSBezierPath::bezierPathWithOvalInRect(ring);
                path.setLineWidth(2.0);
                path.stroke();
            }
        }
    }
}

pub struct KnobIvars {
    theme: RefCell<SpaceTheme>,
    moved: Cell<bool>,
    wheel_delta: Cell<f64>,
    on_change: OnChange,
}

define_class!(
    /// Zen's texture knob: sixteen ticks round a face, a handle at the strength. Click cycles
    /// none, grain, sand, denim, tweed; drag round it sets the strength; a sideways swipe cycles.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxTextureKnob"]
    #[ivars = KnobIvars]
    pub struct Knob;

    impl Knob {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.ivars().moved.set(false);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.ivars().moved.set(true);
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            let (dx, dy) = (p.x - b.size.width / 2.0, p.y - b.size.height / 2.0);
            // Zen: 0 at the top, clockwise, one turn is 1.
            let turn = (dy.atan2(dx).to_degrees() + 90.0).rem_euclid(360.0) / 360.0;
            let t = model::set_texture_strength(&self.theme(), turn);
            self.emit(t);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            if !self.ivars().moved.get() {
                let t = model::cycle_texture(&self.theme(), 1);
                self.emit(t);
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let d = self.ivars().wheel_delta.get() + event.scrollingDeltaX();
            if d.abs() >= 40.0 {
                self.ivars().wheel_delta.set(0.0);
                let t = model::cycle_texture(&self.theme(), if d > 0.0 { 1 } else { -1 });
                self.emit(t);
            } else {
                self.ivars().wheel_delta.set(d);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let c = event
                .charactersIgnoringModifiers()
                .and_then(|s| s.to_string().chars().next())
                .unwrap_or('\0') as u32;
            let theme = self.theme();
            let t = match c {
                0xF700 | 0xF703 => model::set_texture_strength(&theme, (theme.texture + 1.0 / 16.0).min(15.0 / 16.0)),
                0xF701 | 0xF702 => model::set_texture_strength(&theme, (theme.texture - 1.0 / 16.0).max(0.0)),
                0x20 => model::cycle_texture(&theme, 1),
                _ => {
                    // SAFETY: NSResponder's keyDown: passes the event up the chain.
                    let () = unsafe { msg_send![super(self), keyDown: event] };
                    return;
                }
            };
            self.emit(t);
        }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSString>> {
            let t = self.theme();
            Some(NSString::from_str(&format!(
                "{}, {}%",
                texture_label(t.texture_kind),
                (t.texture * 100.0).round()
            )))
        }
    }
);

impl Knob {
    pub fn new(mtm: MainThreadMarker, side: f64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(KnobIvars {
            theme: RefCell::new(model::blank()),
            moved: Cell::new(false),
            wheel_delta: Cell::new(0.0),
            on_change: RefCell::default(),
        });
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(side, side));
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        for (anchor, size) in [(this.widthAnchor(), side), (this.heightAnchor(), side)] {
            anchor.constraintEqualToConstant(size).setActive(true);
        }
        this.setAccessibilityElement(true);
        // SAFETY: an immutable extern static.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilitySliderRole }));
        this.setAccessibilityLabel(Some(&NSString::from_str("Texture")));
        this.setAccessibilityHelp(Some(&NSString::from_str(
            "Arrow keys change the strength; Space changes the texture.",
        )));
        this.setToolTip(Some(&NSString::from_str(
            "Click to change the texture, drag round to set its strength",
        )));
        this
    }

    pub fn set_on_change(&self, f: Box<dyn Fn(SpaceTheme)>) {
        *self.ivars().on_change.borrow_mut() = Some(f);
    }

    pub fn set_theme(&self, theme: &SpaceTheme) {
        if *self.ivars().theme.borrow() != *theme {
            *self.ivars().theme.borrow_mut() = theme.clone();
            self.setNeedsDisplay(true);
        }
    }

    fn theme(&self) -> SpaceTheme {
        self.ivars().theme.borrow().clone()
    }

    fn emit(&self, t: SpaceTheme) {
        self.set_theme(&t);
        if let Some(f) = &*self.ivars().on_change.borrow() {
            f(t);
        }
    }

    fn draw(&self) {
        let b = self.bounds();
        let theme = self.theme();
        let dark = crate::features::window::look::is_dark(&self.effectiveAppearance());
        let fg = if dark { [1.0; 3] } else { [0.0; 3] };
        let (cx, cy) = (b.size.width / 2.0, b.size.height / 2.0);
        let r = b.size.width / 2.0 - 3.0;
        let active = (theme.texture * 16.0).round() as i32;
        for i in 0..16 {
            let a = (f64::from(i) / 16.0 * 360.0 - 90.0).to_radians();
            let on = theme.texture_kind != Texture::None && i <= active && active > 0;
            ns(fg, if on { 0.55 } else { 0.18 }).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(cx + a.cos() * r - 2.0, cy + a.sin() * r - 2.0),
                NSSize::new(4.0, 4.0),
            ))
            .fill();
        }
        // The face: 60% of the knob, a faint diagonal sheen; hidden when there's no texture.
        if theme.texture_kind != Texture::None {
            let f = b.size.width * 0.6;
            let face = NSRect::new(NSPoint::new(cx - f / 2.0, cy - f / 2.0), NSSize::new(f, f));
            ns(fg, 0.08).setFill();
            NSBezierPath::bezierPathWithOvalInRect(face).fill();
            // The handle, pointing at the strength.
            let a = (theme.texture * 360.0 - 90.0).to_radians();
            let (hx, hy) = (cx + a.cos() * r * 0.62, cy + a.sin() * r * 0.62);
            ns(fg, 0.85).setFill();
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(hx - 3.5, hy - 3.5),
                NSSize::new(7.0, 7.0),
            ))
            .fill();
        } else {
            ns(fg, 0.3).setStroke();
            let f = b.size.width * 0.6;
            let face = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(cx - f / 2.0, cy - f / 2.0),
                NSSize::new(f, f),
            ));
            face.setLineWidth(1.0);
            face.stroke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_is_round_and_transparent_outside() {
        let px = wheel_pixels(DotKind::Wheel, 50);
        assert_eq!(px.len(), (WHEEL_PX * WHEEL_PX * 4) as usize);
        assert_eq!(px[3], 0, "corner is transparent");
        let mid = ((WHEEL_PX / 2 * WHEEL_PX + WHEEL_PX / 2) * 4) as usize;
        assert_eq!(px[mid + 3], 255, "centre is opaque");
    }
}
