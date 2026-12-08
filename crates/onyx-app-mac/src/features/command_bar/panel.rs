//! The floating bar (mockup section 2): a 620 pt panel 86 pt below the window top, drawn in the
//! space's tint, with the search field, grouped rows and a footer of key hints. It only draws;
//! `super` decides what the rows are and what keys do.

use std::cell::{Cell, RefCell};
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityAnnouncementKey,
    NSAccessibilityAnnouncementRequestedNotification, NSAccessibilityComboBoxRole,
    NSAccessibilityPostNotificationWithUserInfo, NSAppearance, NSAppearanceCustomization, NSBackingStoreType, NSBezierPath,
    NSBox, NSBoxType, NSColor, NSControlTextEditingDelegate, NSFocusRingType, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSGradient, NSImage,
    NSImageScaling, NSImageView, NSLineBreakMode, NSPanel, NSTextAlignment, NSTextField,
    NSTextFieldDelegate, NSTitlePosition, NSUnderlineColorAttributeName,
    NSUnderlineStyleAttributeName, NSView, NSWindow, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{
    NSDictionary, NSMutableAttributedString, NSNotification, NSNumber, NSPoint, NSRange, NSRect,
    NSSize, NSString, ns_string,
};
use onyx_browser::tint::{Rgb, Tint};

use crate::context::Typography;

pub const WIDTH: f64 = 620.0;
const TOP_GAP: f64 = 86.0;
const RADIUS: f64 = 16.0;

/// The bar's corner radius: the theme's override when it has one (scaled up, as the bar's 16
/// is to the rows' 10), else 16.
fn bar_radius() -> f64 {
    let r = crate::features::window::theme_look::look().radius;
    if (r - onyx_core::theme::overrides::BASE_RADIUS).abs() < f64::EPSILON { RADIUS } else { r * 1.6 }
}
const FIELD_H: f64 = 58.0;
const FOOT_H: f64 = 38.0;
const HEADER_H: f64 = 26.0;
const ROW_H: f64 = 44.0;
const PAD: f64 = 8.0;

/// One line of the list. Items (not headers) are numbered in order, for `Panel::row_at`.
pub enum Row {
    Header(String),
    Item {
        symbol: &'static str,
        icon: Option<Retained<NSImage>>,
        title: String,
        /// Underlined where it appears in the title (case-insensitive).
        mark: String,
        detail: String,
        selected: bool,
        /// Drawn dim and never accepted.
        enabled: bool,
    },
}

pub struct Hint {
    pub key: &'static str,
    pub label: String,
    /// Left of the footer (Return, Cmd-K); the rest line up from the right edge.
    pub left: bool,
}

/// Text colours for the tint: `ink`, then the 75 % and 60 % versions.
#[derive(Clone, Copy)]
struct Ink {
    light: bool,
}

impl Ink {
    fn color(self, alpha: f64) -> Retained<NSColor> {
        if let Some(c) = crate::features::window::theme_look::look().ink {
            return NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], alpha);
        }
        let (r, g, b) = if self.light {
            (234.0, 242.0, 241.0)
        } else {
            (18.0, 22.0, 23.0)
        };
        NSColor::colorWithSRGBRed_green_blue_alpha(r / 255.0, g / 255.0, b / 255.0, alpha)
    }
    /// A wash over the tint: white on dark tints, black on light ones.
    fn glass(self, alpha: f64) -> Retained<NSColor> {
        NSColor::colorWithWhite_alpha(if self.light { 1.0 } else { 0.0 }, alpha)
    }
}

fn rgb(c: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(c.0) / 255.0,
        f64::from(c.1) / 255.0,
        f64::from(c.2) / 255.0,
        1.0,
    )
}

define_class!(
    /// A borderless panel that can still take the keyboard.
    // SAFETY: NSPanel may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSPanel, NSWindow))]
    #[name = "OnyxBarPanel"]
    pub struct KeyPanel;

    impl KeyPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

#[derive(Default)]
pub struct TintIvars {
    colors: Cell<Option<(Rgb, Rgb)>>,
    light: Cell<bool>,
    radius: Cell<f64>,
}

define_class!(
    /// The tint gradient (150 degrees, `g1` to `g2`) with a hairline edge.
    // SAFETY: NSView may be subclassed; the ivars are plain cells with no Drop requirements.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxTintView"]
    #[ivars = TintIvars]
    pub struct TintView;

    impl TintView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let Some((g1, g2)) = self.ivars().colors.get() else {
                return;
            };
            let r = self.ivars().radius.get();
            let bounds = self.bounds();
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, r, r);
            let gradient = NSGradient::initWithStartingColor_endingColor(
                NSGradient::alloc(),
                &rgb(g1),
                &rgb(g2),
            );
            if let Some(g) = gradient {
                // CSS 150deg points down and to the right; AppKit angles turn counter-clockwise.
                g.drawInBezierPath_angle(&path, -60.0);
            }
            let edge = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                NSRect::new(
                    NSPoint::new(0.5, 0.5),
                    NSSize::new(bounds.size.width - 1.0, bounds.size.height - 1.0),
                ),
                r - 0.5,
                r - 0.5,
            );
            Ink { light: self.ivars().light.get() }.glass(0.10).setStroke();
            edge.stroke();
        }
    }
);

impl TintView {
    pub fn new(mtm: MainThreadMarker, radius: f64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TintIvars {
            radius: Cell::new(radius),
            ..TintIvars::default()
        });
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }

    pub fn set_tint(&self, tint: Tint) {
        self.ivars().colors.set(Some((tint.g1, tint.g2)));
        self.ivars().light.set(tint.light_text);
        self.setNeedsDisplay(true);
    }
}

define_class!(
    /// Sends each edit of the bar's field to `super::on_text_changed`.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxBarFieldDelegate"]
    struct FieldDelegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for FieldDelegate {}

    // SAFETY: the method signature matches NSControlTextEditingDelegate.
    unsafe impl NSControlTextEditingDelegate for FieldDelegate {
        #[unsafe(method(controlTextDidChange:))]
        fn control_text_did_change(&self, _notification: &NSNotification) {
            super::on_text_changed();
        }
    }

    // SAFETY: no methods beyond the editing delegate's.
    unsafe impl NSTextFieldDelegate for FieldDelegate {}
);

/// A filled, borderless rounded rectangle (row highlight, icon tile, key cap, hairline).
fn fill_box(mtm: MainThreadMarker, frame: NSRect, color: &NSColor, radius: f64) -> Retained<NSBox> {
    let b = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(radius);
    b.setFillColor(color);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    b
}

fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(font));
    l.setTextColor(Some(color));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l
}

/// UTF-16 range of the first case-insensitive match of `mark` in `title`, if lowercasing keeps
/// the byte offsets (it does for every script but a few special cases, which go unmarked).
fn mark_range(title: &str, mark: &str) -> Option<NSRange> {
    let mark = mark.trim();
    let lower = title.to_lowercase();
    if mark.is_empty() || lower.len() != title.len() {
        return None;
    }
    let start = lower.find(&mark.to_lowercase())?;
    let end = start + mark.len();
    if !title.is_char_boundary(start) || !title.is_char_boundary(end) {
        return None;
    }
    let loc = title[..start].encode_utf16().count();
    Some(NSRange::new(loc, title[start..end].encode_utf16().count()))
}

pub struct Panel {
    mtm: MainThreadMarker,
    panel: Retained<KeyPanel>,
    tint: Retained<TintView>,
    field: Retained<NSTextField>,
    glass: Retained<NSImageView>,
    chip: Retained<NSBox>,
    chip_label: Retained<NSTextField>,
    /// The views of the list and footer, replaced on each render.
    body: RefCell<Vec<Retained<NSView>>>,
    /// Frames of the enabled items, by their number in the rows given.
    hits: RefCell<Vec<(NSRect, usize)>>,
    ink: Cell<Ink>,
    /// UTF-16 length of the typed text while a completion follows it, selected.
    completed: Cell<Option<usize>>,
    _delegate: Retained<FieldDelegate>,
    fonts: RefCell<Fonts>,
}

struct Fonts {
    field: Retained<NSFont>,
    row: Retained<NSFont>,
    row_mark: Retained<NSFont>,
    small: Retained<NSFont>,
}

impl Fonts {
    fn new(typography: &Typography) -> Fonts {
        Fonts {
            field: typography.font(Text::Heading, Weight::Regular),
            row: typography.font(Text::Body, Weight::Regular),
            row_mark: typography.font(Text::Body, Weight::Bold),
            small: typography.font(Text::Label, Weight::Regular),
        }
    }
}

impl Panel {
    pub fn new(mtm: MainThreadMarker, typography: &Typography) -> Panel {
        let fonts = Fonts::new(typography);
        // SAFETY: NSPanel's initialiser on the main thread.
        let panel: Retained<KeyPanel> = unsafe {
            msg_send![
                KeyPanel::alloc(mtm),
                initWithContentRect: NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, 200.0)),
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: true,
            ]
        };
        // SAFETY: the bar keeps the panel; AppKit must not release it on close.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setFloatingPanel(true);
        panel.setAccessibilityLabel(Some(ns_string!("Search bar")));

        let tint = TintView::new(mtm, bar_radius());
        panel.setContentView(Some(&tint));

        let glass = NSImageView::new(mtm);
        if let Some(img) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("magnifyingglass"),
            None,
        ) {
            glass.setImage(Some(&img));
        }
        glass.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        tint.addSubview(&glass);

        let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&fonts.field));
        field.setAccessibilityRole(Some(
            // SAFETY: an immutable extern static.
            unsafe { NSAccessibilityComboBoxRole },
        ));
        field.setAccessibilityLabel(Some(ns_string!("Search tabs, history and commands")));
        let delegate: Retained<FieldDelegate> =
            // SAFETY: NSObject's designated initialiser.
            unsafe { msg_send![FieldDelegate::alloc(mtm), init] };
        // SAFETY: the panel keeps the delegate alive as long as the field.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
        tint.addSubview(&field);

        let chip = fill_box(mtm, NSRect::ZERO, &NSColor::clearColor(), 7.0);
        let chip_label = label(mtm, "", &fonts.small, &NSColor::clearColor());
        chip.addSubview(&chip_label);
        tint.addSubview(&chip);

        Panel {
            mtm,
            panel,
            tint,
            field,
            glass,
            chip,
            chip_label,
            body: RefCell::default(),
            hits: RefCell::default(),
            ink: Cell::new(Ink { light: true }),
            completed: Cell::new(None),
            _delegate: delegate,
            fonts: RefCell::new(fonts),
        }
    }

    pub fn window(&self) -> &NSWindow {
        &self.panel
    }

    /// What the field and its editor hold now (for the self-test's failure messages).
    pub(crate) fn debug_state(&self) -> String {
        let editor = self.field.currentEditor().map(|e| {
            let text: String = e.string().to_string();
            (text, e.selectedRange())
        });
        format!("field {:?}; editor {editor:?}", self.field.stringValue().to_string())
    }

    /// What the user typed: the field's text, less a completion still selected after it.
    pub fn text(&self) -> String {
        let full = self.field.stringValue().to_string();
        let Some(n) = self.completed.get() else {
            return full;
        };
        let units: Vec<u16> = full.encode_utf16().collect();
        let selected = self.field.currentEditor().map(|e| e.selectedRange());
        match selected {
            Some(r) if r.location == n && r.length > 0 && r.location + r.length == units.len() => {
                String::from_utf16_lossy(&units[..n])
            }
            _ => full,
        }
    }

    /// Self-test: the field's whole text and how much of it is selected (UTF-16 units).
    pub(crate) fn raw(&self) -> (String, usize) {
        let sel = self.field.currentEditor().map_or(0, |e| e.selectedRange().length);
        (self.field.stringValue().to_string(), sel)
    }

    /// Self-test: the field editor, so a key can be sent with the bar's borrow released (the
    /// text-changed callback borrows it again).
    pub(crate) fn editor(&self) -> Option<Retained<objc2_app_kit::NSText>> {
        self.field.currentEditor()
    }

    /// Puts `full` in the field with everything after the first `typed_len` UTF-16 units
    /// selected, so the next key types over it and Backspace removes it. Only when the caret is
    /// at the end and no input method is composing.
    pub fn complete(&self, full: &str, typed_len: usize) {
        let Some(editor) = self.field.currentEditor() else {
            return;
        };
        let r = editor.selectedRange();
        // SAFETY: -[NSTextView hasMarkedText] is public API on the field editor.
        let composing: bool = unsafe { msg_send![&*editor, hasMarkedText] };
        if composing || r.location != editor.string().length() || r.length != 0 {
            return;
        }
        let total = full.encode_utf16().count();
        if typed_len >= total {
            return;
        }
        self.field.setStringValue(&NSString::from_str(full));
        editor.setSelectedRange(NSRange::new(typed_len, total - typed_len));
        self.completed.set(Some(typed_len));
    }

    /// Recolours the panel for a space.
    /// Takes the interface font as it is now, so a change in Settings or a theme reaches the
    /// bar the next time it shows.
    pub(crate) fn refresh_fonts(&self) {
        let fonts = Fonts::new(&Typography);
        self.field.setFont(Some(&fonts.field));
        self.chip_label.setFont(Some(&fonts.small));
        *self.fonts.borrow_mut() = fonts;
    }

    /// The families of the field's and the rows' fonts (for the self-test).
    pub(crate) fn font_families(&self) -> (String, String) {
        let name = |f: &NSFont| f.familyName().map(|n| n.to_string()).unwrap_or_default();
        let fonts = self.fonts.borrow();
        (name(&fonts.field), name(&fonts.row))
    }

    pub fn set_tint(&self, tint: Tint, space: &str) {
        self.refresh_fonts();
        let ink = Ink {
            light: tint.light_text,
        };
        self.ink.set(ink);
        self.tint.set_tint(tint);
        // The caret and the field editor follow the appearance.
        let name = if ink.light {
            ns_string!("NSAppearanceNameDarkAqua")
        } else {
            ns_string!("NSAppearanceNameAqua")
        };
        self.panel
            .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        self.field.setTextColor(Some(&ink.color(1.0)));
        let placeholder = NSMutableAttributedString::from_nsstring(ns_string!(
            "Search tabs, history and commands"
        ));
        self.attr(&placeholder, None, &ink.color(0.6), &self.fonts.borrow().field);
        self.field
            .setPlaceholderAttributedString(Some(&placeholder));
        self.glass.setContentTintColor(Some(&ink.color(0.75)));
        self.chip.setFillColor(&ink.glass(0.07));
        self.chip_label.setTextColor(Some(&ink.color(0.75)));
        self.chip_label
            .setStringValue(&NSString::from_str(space));
        self.chip
            .setAccessibilityLabel(Some(&NSString::from_str(&format!("Space: {space}"))));
    }

    /// Shows the panel over `parent` with `text` in the field, focused.
    pub fn show(&self, parent: &NSWindow, text: &str, select_all: bool) {
        self.completed.set(None);
        self.field.setStringValue(&NSString::from_str(text));
        if !self.panel.isVisible() {
            // SAFETY: both windows are alive; the child is removed again in `hide`.
            unsafe { parent.addChildWindow_ordered(&self.panel, NSWindowOrderingMode::Above) };
        }
        self.panel.makeKeyAndOrderFront(None);
        self.panel.makeFirstResponder(Some(&self.field));
        if let Some(editor) = self.field.currentEditor() {
            let len = self.field.stringValue().length();
            let range = if select_all {
                NSRange::new(0, len)
            } else {
                NSRange::new(len, 0)
            };
            editor.setSelectedRange(range);
        }
    }

    pub fn hide(&self) {
        if let Some(parent) = self.panel.parentWindow() {
            parent.removeChildWindow(&self.panel);
        }
        self.panel.orderOut(None);
    }

    /// The enabled item under a click in the panel, by its number among the last items.
    pub fn row_at(&self, point_in_window: NSPoint) -> Option<usize> {
        let p = point_in_window;
        self.hits.borrow().iter().find_map(|(r, i)| {
            (p.x >= r.origin.x
                && p.x < r.origin.x + r.size.width
                && p.y >= r.origin.y
                && p.y < r.origin.y + r.size.height)
                .then_some(*i)
        })
    }

    /// Asks VoiceOver to read `text` (the result count).
    pub fn announce(&self, text: &str) {
        let value = NSString::from_str(text);
        let value: &AnyObject = &value;
        // SAFETY: immutable extern statics; the dictionary maps the announcement key to a string.
        unsafe {
            let info = NSDictionary::from_slices(&[NSAccessibilityAnnouncementKey], &[value]);
            NSAccessibilityPostNotificationWithUserInfo(
                &self.panel,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    }

    fn attr(
        &self,
        s: &NSMutableAttributedString,
        range: Option<NSRange>,
        color: &NSColor,
        font: &NSFont,
    ) {
        let range = range.unwrap_or(NSRange::new(0, s.length()));
        // SAFETY: immutable extern statics; each value has the type its attribute expects.
        unsafe {
            s.addAttribute_value_range(NSForegroundColorAttributeName, color, range);
            s.addAttribute_value_range(NSFontAttributeName, font, range);
        }
    }

    fn title_field(&self, title: &str, mark: &str, color: &NSColor) -> Retained<NSTextField> {
        let ink = self.ink.get();
        let s = NSMutableAttributedString::from_nsstring(&NSString::from_str(title));
        self.attr(&s, None, color, &self.fonts.borrow().row);
        if let Some(range) = mark_range(title, mark) {
            self.attr(&s, Some(range), &ink.color(1.0), &self.fonts.borrow().row_mark);
            // SAFETY: as in `attr`; the underline style is an NSNumber.
            unsafe {
                s.addAttribute_value_range(
                    NSUnderlineStyleAttributeName,
                    &NSNumber::new_isize(1),
                    range,
                );
                s.addAttribute_value_range(
                    NSUnderlineColorAttributeName,
                    &ink.glass(0.35),
                    range,
                );
            }
        }
        let l = NSTextField::labelWithAttributedString(&s, self.mtm);
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l
    }

    /// Lays out `rows` and `hints`, keeping the panel's top edge fixed under `parent`'s top.
    /// Rows past the window's height are dropped, keeping the selected one in view.
    pub fn render(&self, parent: &NSWindow, rows: &[Row], hints: &[Hint]) {
        let mtm = self.mtm;
        let ink = self.ink.get();
        for v in self.body.borrow_mut().drain(..) {
            v.removeFromSuperview();
        }
        self.hits.borrow_mut().clear();

        let pf = parent.frame();
        let max_h = (pf.size.height - TOP_GAP - 40.0).max(FIELD_H + FOOT_H + 2.0 * ROW_H);
        let heights: Vec<f64> = rows
            .iter()
            .map(|r| match r {
                Row::Header(_) => HEADER_H,
                Row::Item { .. } => ROW_H,
            })
            .collect();
        let selected = rows
            .iter()
            .position(|r| matches!(r, Row::Item { selected: true, .. }))
            .unwrap_or(0);
        let (mut start, mut end) = (0, rows.len());
        let chrome = FIELD_H + FOOT_H + 2.0 + 2.0 * PAD;
        while end > start + 1 && chrome + heights[start..end].iter().sum::<f64>() > max_h {
            if selected + 1 < end {
                end -= 1;
            } else {
                start += 1;
            }
        }
        let list_h: f64 = heights[start..end].iter().sum::<f64>()
            + if end > start { 2.0 * PAD } else { 0.0 };
        let height = FIELD_H + 1.0 + list_h + if hints.is_empty() { 0.0 } else { 1.0 + FOOT_H };

        let frame = NSRect::new(
            NSPoint::new(
                pf.origin.x + ((pf.size.width - WIDTH) / 2.0).round(),
                pf.origin.y + pf.size.height - TOP_GAP - height,
            ),
            NSSize::new(WIDTH, height),
        );
        self.panel.setFrame_display(frame, false);
        self.tint
            .setFrame(NSRect::new(NSPoint::ZERO, frame.size));

        // The field row, at the top.
        let top = height - FIELD_H;
        self.glass.setFrame(NSRect::new(
            NSPoint::new(18.0, top + (FIELD_H - 20.0) / 2.0),
            NSSize::new(20.0, 20.0),
        ));
        let chip_w = (self.chip_label.fittingSize().width + 16.0).min(180.0);
        self.chip.setFrame(NSRect::new(
            NSPoint::new(WIDTH - 18.0 - chip_w, top + (FIELD_H - 22.0) / 2.0),
            NSSize::new(chip_w, 22.0),
        ));
        self.chip_label.setFrame(NSRect::new(
            NSPoint::new(8.0, 3.0),
            NSSize::new(chip_w - 16.0, 16.0),
        ));
        let field_h = self.field.fittingSize().height;
        self.field.setFrame(NSRect::new(
            NSPoint::new(50.0, top + (FIELD_H - field_h) / 2.0),
            NSSize::new(WIDTH - 50.0 - chip_w - 30.0, field_h),
        ));

        let mut body: Vec<Retained<NSView>> = Vec::new();
        let mut add = |v: Retained<NSView>| {
            self.tint.addSubview(&v);
            body.push(v);
        };
        let line = |y: f64| {
            Retained::into_super(fill_box(
                mtm,
                NSRect::new(NSPoint::new(0.0, y), NSSize::new(WIDTH, 1.0)),
                &ink.glass(0.09),
                0.0,
            ))
        };
        add(line(top - 1.0));

        let mut y = top - 1.0 - if end > start { PAD } else { 0.0 };
        let mut item_no = rows[..start]
            .iter()
            .filter(|r| matches!(r, Row::Item { .. }))
            .count();
        for row in &rows[start..end] {
            match row {
                Row::Header(text) => {
                    y -= HEADER_H;
                    let l = label(mtm, text, &self.fonts.borrow().small, &ink.color(0.6));
                    l.setFrame(NSRect::new(
                        NSPoint::new(PAD + 10.0, y + 4.0),
                        NSSize::new(WIDTH - 2.0 * PAD - 20.0, 16.0),
                    ));
                    l.setAccessibilityRole(Some(
                        // SAFETY: an immutable extern static.
                        unsafe { objc2_app_kit::NSAccessibilityStaticTextRole },
                    ));
                    add(Retained::into_super(Retained::into_super(l)));
                }
                Row::Item {
                    symbol,
                    icon,
                    title,
                    mark,
                    detail,
                    selected,
                    enabled,
                } => {
                    y -= ROW_H;
                    let rect = NSRect::new(
                        NSPoint::new(PAD, y),
                        NSSize::new(WIDTH - 2.0 * PAD, ROW_H),
                    );
                    let bg = if *selected {
                        match crate::features::window::theme_look::look().selected {
                            Some(c) => NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], 0.55),
                            None => ink.glass(0.14),
                        }
                    } else {
                        NSColor::clearColor()
                    };
                    let cell = fill_box(mtm, rect, &bg, crate::features::window::theme_look::look().radius);
                    let text_alpha = if *enabled { 1.0 } else { 0.6 };
                    let tile = fill_box(
                        mtm,
                        NSRect::new(NSPoint::new(10.0, 9.0), NSSize::new(26.0, 26.0)),
                        &ink.glass(0.07),
                        7.0,
                    );
                    let image = NSImageView::new(mtm);
                    let img = icon.clone().or_else(|| {
                        NSImage::imageWithSystemSymbolName_accessibilityDescription(
                            &NSString::from_str(symbol),
                            None,
                        )
                    });
                    image.setImage(img.as_deref());
                    image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
                    image.setContentTintColor(Some(&ink.color(0.75)));
                    image.setFrame(NSRect::new(
                        NSPoint::new(5.5, 5.5),
                        NSSize::new(15.0, 15.0),
                    ));
                    tile.addSubview(&image);
                    cell.addSubview(&tile);

                    let detail_l = label(mtm, detail, &self.fonts.borrow().small, &ink.color(0.6));
                    detail_l.setAlignment(NSTextAlignment::Right);
                    let dw = detail_l.fittingSize().width.min(220.0);
                    detail_l.setFrame(NSRect::new(
                        NSPoint::new(rect.size.width - 10.0 - dw, 14.0),
                        NSSize::new(dw, 16.0),
                    ));
                    cell.addSubview(&detail_l);

                    let title_l = self.title_field(title, mark, &ink.color(text_alpha));
                    let th = title_l.fittingSize().height;
                    title_l.setFrame(NSRect::new(
                        NSPoint::new(47.0, (ROW_H - th) / 2.0),
                        NSSize::new(rect.size.width - 47.0 - dw - 22.0, th),
                    ));
                    cell.addSubview(&title_l);

                    cell.setAccessibilityElement(true);
                    // SAFETY: an immutable extern static.
                    cell.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityRowRole }));
                    let spoken = if detail.is_empty() {
                        title.clone()
                    } else {
                        format!("{title}, {detail}")
                    };
                    cell.setAccessibilityLabel(Some(&NSString::from_str(&spoken)));
                    cell.setAccessibilitySelected(*selected);
                    cell.setAccessibilityEnabled(*enabled);
                    if *enabled {
                        self.hits.borrow_mut().push((rect, item_no));
                    }
                    item_no += 1;
                    add(Retained::into_super(cell));
                }
            }
        }

        if !hints.is_empty() {
            add(line(FOOT_H));
            let mut left = 16.0;
            let mut right = WIDTH - 16.0;
            // Return and Cmd-K sit on the left, the rest on the right (as in the mockup).
            let order = hints
                .iter()
                .filter(|h| h.left)
                .chain(hints.iter().filter(|h| !h.left).rev());
            for h in order {
                let key = label(mtm, h.key, &self.fonts.borrow().small, &ink.color(0.75));
                let text = label(mtm, &h.label, &self.fonts.borrow().small, &ink.color(0.6));
                let kw = key.fittingSize().width + 12.0;
                let tw = text.fittingSize().width;
                let x = if h.left {
                    left
                } else {
                    right - kw - 5.0 - tw
                };
                let cap = fill_box(
                    mtm,
                    NSRect::new(NSPoint::new(x, 9.0), NSSize::new(kw, 20.0)),
                    &ink.glass(0.12),
                    5.0,
                );
                key.setFrame(NSRect::new(NSPoint::new(6.0, 2.0), NSSize::new(kw - 12.0, 16.0)));
                cap.addSubview(&key);
                text.setFrame(NSRect::new(
                    NSPoint::new(x + kw + 5.0, 11.0),
                    NSSize::new(tw, 16.0),
                ));
                cap.setAccessibilityElement(true);
                cap.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                    "{}: {}",
                    h.key, h.label
                ))));
                if h.left {
                    left = x + kw + 5.0 + tw + 14.0;
                } else {
                    right = x - 14.0;
                }
                add(Retained::into_super(cap));
                add(Retained::into_super(Retained::into_super(text)));
            }
        }
        *self.body.borrow_mut() = body;
        self.panel.invalidateShadow();
    }
}

/// Self-test: types `text` (or, empty, presses Backspace) in the field editor, as keys do.
pub(crate) fn send_key(editor: &objc2_app_kit::NSText, text: &str) {
    if text.is_empty() {
        // SAFETY: -[NSResponder deleteBackward:] on the field editor, main thread.
        let _: () = unsafe { msg_send![editor, deleteBackward: std::ptr::null::<AnyObject>()] };
    } else {
        // SAFETY: -[NSTextView insertText:] takes an NSString and replaces the selection.
        let _: () = unsafe { msg_send![editor, insertText: &*NSString::from_str(text)] };
    }
}

#[cfg(test)]
mod tests {
    use super::mark_range;

    #[test]
    fn mark_range_is_case_insensitive_and_utf16() {
        let r = mark_range("Chem IA methodology", "chem").unwrap();
        assert_eq!((r.location, r.length), (0, 4));
        let r = mark_range("\u{1F9EA} chemistry", "chem").unwrap();
        assert_eq!((r.location, r.length), (3, 4));
        assert!(mark_range("Chem", "").is_none());
        assert!(mark_range("Chem", "bio").is_none());
    }
}
