//! The doc's header, as in the approved mockup: the doc icon, the title (an editable field that
//! renames the doc), the save state, the File / Edit / View / Insert / Format / Tools / Help menu
//! row, the version-history and comments buttons and the Share pill. Also the light views the
//! editor is drawn on (`Fill`) and the ruler above the page.

use std::cell::Cell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSAccessibility as _;
use objc2_app_kit::{
    NSBezelStyle, NSBezierPath, NSButton, NSColor, NSControlStateValueOn, NSImage,
    NSImageScaling, NSImageSymbolConfiguration, NSLayoutConstraint, NSMenu, NSOpenPanel, NSStackView,
    NSTextAlignment, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSDictionary, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Weight};

use super::editor::{Editor, Target};
use super::toolbar::TbButton;
use super::{store, toolbar, versions};
#[path = "gmenus.rs"]
pub mod gmenus;
use crate::context::AppContext;

pub const HEIGHT: f64 = 64.0;
pub const RULER_HEIGHT: f64 = 18.0;

pub fn hex(rgb: u32) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0)
}

/// Makes `v` (and what it holds) draw with the light appearance, as the doc area always does.
pub fn make_light(v: &NSView) {
    // SAFETY: NSAppearance lookup by name; setAppearance: takes it.
    unsafe {
        let aqua: Option<Retained<AnyObject>> = msg_send![objc2::class!(NSAppearance), appearanceNamed: &*NSString::from_str("NSAppearanceNameAqua")];
        let _: () = msg_send![v, setAppearance: aqua.as_deref()];
    }
}

pub struct FillIvars {
    rgb: Cell<u32>,
    radius: Cell<f64>,
}

define_class!(
    /// A flat colour, optionally with rounded corners.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocFill"]
    #[ivars = FillIvars]
    pub struct Fill;

    impl Fill {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            hex(self.ivars().rgb.get()).setFill();
            let r = self.ivars().radius.get();
            if r > 0.0 {
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), r, r).fill();
            } else {
                NSBezierPath::fillRect(self.bounds());
            }
        }
    }
);

impl Fill {
    pub fn new(mtm: objc2::MainThreadMarker, rgb: u32, radius: f64) -> Retained<Fill> {
        let this = Self::alloc(mtm).set_ivars(FillIvars {
            rgb: Cell::new(rgb),
            radius: Cell::new(radius),
        });
        // SAFETY: NSView's designated initialiser.
        unsafe {
            msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(100.0, 40.0))]
        }
    }
}

define_class!(
    /// The ruler above the page: 24 tall, the page's width, with the margins shaded, inch numbers,
    /// ticks at 1/8 inch and the indent markers.
    // SAFETY: NSView may be subclassed; the one ivar is the margin.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocRuler"]
    #[ivars = Cell<f64>]
    pub struct Ruler;

    impl Ruler {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let margin = self.ivars().get();
            hex(0xffffff).setFill();
            NSBezierPath::fillRect(b);
            hex(0xe8eaed).setFill();
            NSBezierPath::fillRect(NSRect::new(NSPoint::ZERO, NSSize::new(margin, b.size.height)));
            NSBezierPath::fillRect(NSRect::new(NSPoint::new(b.size.width - margin, 0.0), NSSize::new(margin, b.size.height)));
            hex(0xdadce0).setFill();
            NSBezierPath::fillRect(NSRect::new(NSPoint::ZERO, NSSize::new(b.size.width, 1.0)));
            let ink = hex(0x5f6368);
            let font = objc2_app_kit::NSFont::systemFontOfSize(10.0);
            let attrs: Retained<NSDictionary<NSString, AnyObject>> = {
                let f: Retained<AnyObject> = Retained::into_super(font).into();
                let c: Retained<AnyObject> = Retained::into_super(ink.clone()).into();
                NSDictionary::from_retained_objects(&[&*NSString::from_str("NSFont"), &*NSString::from_str("NSColor")], &[f, c])
            };
            let mid = b.size.height / 2.0;
            let eighths = ((b.size.width - 2.0 * margin) / 12.0).floor() as i64;
            for i in -8..=eighths + 8 {
                let x = (margin + i as f64 * 12.0).floor();
                if x < 1.0 || x > b.size.width - 1.0 {
                    continue;
                }
                if i % 8 == 0 {
                    // An inch: its number (the margin's own edge is the zero).
                    if i > 0 && i <= eighths {
                        let label = NSString::from_str(&(i / 8).to_string());
                        // SAFETY: NSString drawing in the current graphics context.
                        unsafe {
                            let _: () = msg_send![&*label, drawAtPoint: NSPoint::new(x - 3.0, mid - 6.0), withAttributes: &*attrs];
                        }
                    }
                    continue;
                }
                let h = if i % 4 == 0 { 8.0 } else { 4.0 };
                ink.setFill();
                NSBezierPath::fillRect(NSRect::new(NSPoint::new(x, mid - h / 2.0), NSSize::new(1.0, h)));
            }
            // Indent markers: first line (down) at the top, left and right indents (up) at the bottom.
            hex(0x1a73e8).setFill();
            let tri = |x: f64, y: f64, up: bool| {
                let p = NSBezierPath::bezierPath();
                let d = if up { 6.0 } else { -6.0 };
                p.moveToPoint(NSPoint::new(x - 5.0, y));
                p.lineToPoint(NSPoint::new(x + 5.0, y));
                p.lineToPoint(NSPoint::new(x, y + d));
                p.closePath();
                p.fill();
            };
            tri(margin, b.size.height - 3.0, false);
            tri(margin, 2.0, true);
            tri(b.size.width - margin, 2.0, true);
        }
    }
);

impl Ruler {
    pub fn new(mtm: objc2::MainThreadMarker) -> Retained<Ruler> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(96.0));
        // SAFETY: NSView's designated initialiser.
        let r: Retained<Ruler> = unsafe {
            msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(816.0, RULER_HEIGHT + 6.0))]
        };
        r.setAccessibilityElement(false);
        r
    }
}

define_class!(
    /// The title field: a grey outline while the pointer is over it, as in Google Docs.
    // SAFETY: NSTextField may be subclassed; there are no ivars.
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocTitleField"]
    pub struct TitleField;

    impl TitleField {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _e: &objc2_app_kit::NSEvent) {
            self.outline(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _e: &objc2_app_kit::NSEvent) {
            self.outline(false);
        }
    }
);

impl TitleField {
    fn outline(&self, on: bool) {
        if let Some(layer) = self.layer() {
            layer.setBorderWidth(if on { 1.0 } else { 0.0 });
        }
    }

    fn new(mtm: objc2::MainThreadMarker) -> Retained<TitleField> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSTextField's designated initialiser.
        let f: Retained<TitleField> = unsafe { msg_send![super(this), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(80.0, 28.0))] };
        f.setWantsLayer(true);
        if let Some(layer) = f.layer() {
            layer.setCornerRadius(4.0);
            layer.setBorderColor(Some(&hex(0x747775).CGColor()));
        }
        // SAFETY: the area is owned by the view; its owner is held weakly.
        let area = unsafe {
            objc2_app_kit::NSTrackingArea::initWithRect_options_owner_userInfo(
                objc2_app_kit::NSTrackingArea::alloc(),
                NSRect::ZERO,
                objc2_app_kit::NSTrackingAreaOptions::MouseEnteredAndExited
                    | objc2_app_kit::NSTrackingAreaOptions::ActiveAlways
                    | objc2_app_kit::NSTrackingAreaOptions::InVisibleRect,
                Some(&*f as &AnyObject),
                None,
            )
        };
        f.addTrackingArea(&area);
        f
    }
}

pub struct Header {
    pub view: Retained<NSView>,
    pub title: Retained<NSTextField>,
    last_edit: Retained<TbButton>,
    cloud: Retained<TbButton>,
    star: Retained<TbButton>,
    move_to: Retained<TbButton>,
    saved_text: std::cell::RefCell<String>,
    pub share: Retained<NSView>,
    pub menu_buttons: Vec<Retained<NSButton>>,
    title_width: Retained<NSLayoutConstraint>,
}

const MENUS: [&str; 7] = ["File", "Edit", "View", "Insert", "Format", "Tools", "Help"];

/// The doc area copies Google's pixel sizes, so these are fixed px sizes in the interface family.
pub(super) fn docs_font(cx: &AppContext, px: f64, weight: Weight) -> Retained<objc2_app_kit::NSFont> {
    crate::context::resolve_font(cx.typography.settings().choice(Role::Ui), px, weight)
}

fn symbol(name: &str, label: &str, pt: f64) -> Option<Retained<NSImage>> {
    let i = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(label)),
    )?;
    // SAFETY: an immutable extern static.
    let weight = unsafe { objc2_app_kit::NSFontWeightRegular };
    i.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(pt, weight))
}

/// A tinted, hover-highlighted icon button of `side` px with a `pt` px symbol.
fn round_button(cx: &AppContext, target: &Target, sym: &str, label: &str, action_tag: isize, side: f64, pt: f64) -> Retained<TbButton> {
    let b = TbButton::new(cx.mtm);
    match symbol(sym, label, pt) {
        Some(i) => b.setImage(Some(&i)),
        None => b.setTitle(&NSString::from_str(label)),
    }
    // SAFETY: `docHeader:` is on `Target`, which the editor keeps alive.
    unsafe {
        b.setTarget(Some(target as &AnyObject));
        b.setAction(Some(sel!(docHeader:)));
    }
    b.setTag(action_tag);
    b.setContentTintColor(Some(&hex(0x444746)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.widthAnchor().constraintEqualToConstant(side).setActive(true);
    b.heightAnchor().constraintEqualToConstant(side).setActive(true);
    b
}

/// Google's "Last edit was ..." wording for an edit at `then` (ms), seen at `now` (ms).
pub fn last_edit_text(now: i64, then: i64) -> String {
    let secs = ((now - then) / 1000).max(0);
    let (n, unit) = match secs {
        0..=59 => return "Last edit was seconds ago".into(),
        60..=3599 => (secs / 60, "minute"),
        3600..=86_399 => (secs / 3600, "hour"),
        _ => (secs / 86_400, "day"),
    };
    format!("Last edit was {n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn pin_to(v: &NSView, to: &NSView) {
    v.setTranslatesAutoresizingMaskIntoConstraints(false);
    v.topAnchor()
        .constraintEqualToAnchor(&to.topAnchor())
        .setActive(true);
    v.bottomAnchor()
        .constraintEqualToAnchor(&to.bottomAnchor())
        .setActive(true);
    v.leadingAnchor()
        .constraintEqualToAnchor(&to.leadingAnchor())
        .setActive(true);
    v.trailingAnchor()
        .constraintEqualToAnchor(&to.trailingAnchor())
        .setActive(true);
}

impl Header {
    pub fn build(cx: &AppContext, target: &Target) -> Header {
        let mtm = cx.mtm;
        let view: Retained<NSView> = Retained::into_super(Fill::new(mtm, 0xffffff, 0.0));
        let ink = hex(0x1f1f1f);

        // The doc icon: Docs' blue page glyph, 40 x 40.
        let icon = objc2_app_kit::NSImageView::imageViewWithImage(&symbol("doc.text.fill", "Document", 36.0).unwrap_or_default(), mtm);
        icon.setContentTintColor(Some(&hex(0x4285f4)));
        icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        icon.setAccessibilityElement(false);

        // The title: 18 px, editable, outlined on hover and while editing.
        let title: Retained<NSTextField> = Retained::into_super(TitleField::new(mtm));
        title.setBordered(false);
        title.setDrawsBackground(false);
        title.setBezeled(false);
        title.setEditable(true);
        title.setFont(Some(&docs_font(cx, 18.0, Weight::Regular)));
        title.setTextColor(Some(&ink));
        title.setAccessibilityLabel(Some(&NSString::from_str("Document title")));
        title.setToolTip(Some(&NSString::from_str("Rename the doc")));
        // SAFETY: `docTitle:` is on `Target`.
        unsafe {
            title.setTarget(Some(target));
            title.setAction(Some(sel!(docTitle:)));
            // controlTextDidChange: keeps the field as wide as the text while typing.
            let _: () = msg_send![&*title, setDelegate: target];
        }

        // Star, move and the cloud (its tooltip and pop-up are the save state), 20 px each.
        let star = round_button(cx, target, "star", "Star", STAR, 28.0, 15.0);
        let move_to = round_button(cx, target, "folder", "Move", MOVE, 28.0, 15.0);
        let cloud = round_button(cx, target, "checkmark.icloud", "Saved to this Mac", CLOUD, 28.0, 15.0);

        // The menu row: 14 px menus, 24 tall, #e8eaed on hover.
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.setSpacing(0.0);
        let mut menu_buttons = Vec::new();
        for (i, name) in MENUS.iter().enumerate() {
            let b = TbButton::new(mtm);
            // SAFETY: `docMenu:` is on `Target`.
            unsafe {
                b.setTarget(Some(target as &AnyObject));
                b.setAction(Some(sel!(docMenu:)));
            }
            b.setAttributedTitle(&face_text(cx, &format!("\u{2002}{name}\u{2002}"), 14.0, 0x1f1f1f, false));
            b.setTag(i as isize);
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{name} menu"))));
            b.heightAnchor().constraintEqualToConstant(24.0).setActive(true);
            row.addArrangedSubview(&b);
            menu_buttons.push(Retained::into_super(b));
        }

        // "Last edit was ..." opens the version history.
        let last_edit = TbButton::new(mtm);
        // SAFETY: `docHeader:` is on `Target`.
        unsafe {
            last_edit.setTarget(Some(target as &AnyObject));
            last_edit.setAction(Some(sel!(docHeader:)));
        }
        last_edit.setTag(HISTORY);
        last_edit.setAttributedTitle(&face_text(cx, "Last edit was seconds ago", 14.0, 0x5f6368, true));
        last_edit.setToolTip(Some(&NSString::from_str("Version history")));
        last_edit.setAccessibilityLabel(Some(&NSString::from_str("Last edit. Opens version history")));
        last_edit.heightAnchor().constraintEqualToConstant(24.0).setActive(true);

        let notes = round_button(cx, target, "bubble.left", "Comments", COMMENTS, 36.0, 17.0);

        // The Share pill: 36 tall, radius 18, with the button on it.
        let share: Retained<NSView> = Retained::into_super(Fill::new(mtm, 0xc2e7ff, 18.0));
        // SAFETY: `docHeader:` is on `Target`.
        let share_button = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(target as &AnyObject), Some(sel!(docHeader:)), mtm)
        };
        share_button.setBordered(false);
        share_button.setTag(SHARE);
        share_button.setAccessibilityLabel(Some(&NSString::from_str("Share")));
        share_button.setToolTip(Some(&NSString::from_str("Share this doc")));
        let lock = objc2_app_kit::NSImageView::imageViewWithImage(&symbol("lock", "Share", 14.0).unwrap_or_default(), mtm);
        lock.setContentTintColor(Some(&hex(0x001d35)));
        lock.setAccessibilityElement(false);
        let word = NSTextField::labelWithString(&NSString::from_str("Share"), mtm);
        word.setFont(Some(&docs_font(cx, 14.0, Weight::Medium)));
        word.setTextColor(Some(&hex(0x001d35)));
        word.setAccessibilityElement(false);
        let face = NSStackView::new(mtm);
        face.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        face.setSpacing(8.0);
        face.addArrangedSubview(&lock);
        face.addArrangedSubview(&word);
        face.setTranslatesAutoresizingMaskIntoConstraints(false);
        share.addSubview(&face);
        face.leadingAnchor().constraintEqualToAnchor_constant(&share.leadingAnchor(), 20.0).setActive(true);
        face.trailingAnchor().constraintEqualToAnchor_constant(&share.trailingAnchor(), -20.0).setActive(true);
        face.centerYAnchor().constraintEqualToAnchor(&share.centerYAnchor()).setActive(true);
        share.addSubview(&share_button);
        pin_to(&share_button, &share);

        for v in [&*icon as &NSView, &*title, &*star, &*move_to, &*cloud, &*row, &*last_edit, &*notes, &*share] {
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
            view.addSubview(v);
        }
        let v = &view;
        let fixed = |x: &NSView, w: f64, h: f64| {
            x.widthAnchor().constraintEqualToConstant(w).setActive(true);
            x.heightAnchor().constraintEqualToConstant(h).setActive(true);
        };
        icon.leadingAnchor().constraintEqualToAnchor_constant(&v.leadingAnchor(), 16.0).setActive(true);
        icon.topAnchor().constraintEqualToAnchor_constant(&v.topAnchor(), 12.0).setActive(true);
        fixed(&icon, 40.0, 40.0);
        // Title row 26 tall at 8 from the top, 2 px gap, menu row 24 tall: 60 of the 64.
        title.leadingAnchor().constraintEqualToAnchor_constant(&icon.trailingAnchor(), 4.0).setActive(true);
        title.topAnchor().constraintEqualToAnchor_constant(&v.topAnchor(), 8.0).setActive(true);
        // The title is as wide as its text, so the icons follow right after it.
        let title_width = title.widthAnchor().constraintEqualToConstant(80.0);
        title_width.setActive(true);
        title.heightAnchor().constraintEqualToConstant(26.0).setActive(true);
        let mut prev = title.trailingAnchor();
        for b in [&star, &move_to, &cloud] {
            b.leadingAnchor().constraintEqualToAnchor_constant(&prev, 4.0).setActive(true);
            b.centerYAnchor().constraintEqualToAnchor(&title.centerYAnchor()).setActive(true);
            prev = b.trailingAnchor();
        }
        row.leadingAnchor().constraintEqualToAnchor_constant(&icon.trailingAnchor(), 0.0).setActive(true);
        row.topAnchor().constraintEqualToAnchor_constant(&title.bottomAnchor(), 2.0).setActive(true);
        row.heightAnchor().constraintEqualToConstant(24.0).setActive(true);
        share.trailingAnchor().constraintEqualToAnchor_constant(&v.trailingAnchor(), -16.0).setActive(true);
        share.centerYAnchor().constraintEqualToAnchor(&v.centerYAnchor()).setActive(true);
        share.heightAnchor().constraintEqualToConstant(36.0).setActive(true);
        notes.trailingAnchor().constraintEqualToAnchor_constant(&share.leadingAnchor(), -8.0).setActive(true);
        notes.centerYAnchor().constraintEqualToAnchor(&share.centerYAnchor()).setActive(true);
        last_edit.trailingAnchor().constraintEqualToAnchor_constant(&notes.leadingAnchor(), -4.0).setActive(true);
        last_edit.centerYAnchor().constraintEqualToAnchor(&share.centerYAnchor()).setActive(true);
        // The last-edit text gives way in a narrow window.
        last_edit.leadingAnchor().constraintGreaterThanOrEqualToAnchor_constant(&cloud.trailingAnchor(), 16.0).setActive(true);
        last_edit.setContentCompressionResistancePriority_forOrientation(250.0, objc2_app_kit::NSLayoutConstraintOrientation::Horizontal);
        let _ = (NSEdgeInsets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 }, NSTextAlignment::Left, NSControlStateValueOn, NSBezelStyle::Toolbar);
        Header { title_width, view, title, last_edit, cloud, star, move_to, saved_text: std::cell::RefCell::new("Saved to this Mac".into()), share, menu_buttons }
    }

    /// The save state: the cloud icon's tooltip and the text its pop-up shows.
    pub fn set_saved(&self, text: &str) {
        let name = match text {
            "Saved to this Mac" => "checkmark.icloud",
            "Couldn't save" => "exclamationmark.icloud",
            _ => "icloud.and.arrow.up",
        };
        if let Some(i) = symbol(name, text, 20.0) {
            self.cloud.setImage(Some(&i));
        }
        self.cloud.setToolTip(Some(&NSString::from_str(text)));
        self.cloud.setAccessibilityLabel(Some(&NSString::from_str(text)));
        *self.saved_text.borrow_mut() = text.to_owned();
        if text != "Couldn't save" {
            self.set_last_edit(store::now_ms());
        }
    }

    /// "Last edit was ..." for an edit at `ms`.
    pub fn set_last_edit(&self, ms: i64) {
        let text = if ms <= 0 { "Last edit was seconds ago".into() } else { last_edit_text(store::now_ms(), ms) };
        // SAFETY: reading the font the button was made with.
        let cx_font = self.last_edit.attributedTitle();
        let attr = objc2_foundation::NSMutableAttributedString::initWithAttributedString(objc2_foundation::NSMutableAttributedString::alloc(), &cx_font);
        attr.replaceCharactersInRange_withString(objc2_foundation::NSRange::new(0, cx_font.length()), &NSString::from_str(&text));
        self.last_edit.setAttributedTitle(&attr);
    }

    pub fn set_starred(&self, on: bool) {
        let (name, label) = if on { ("star.fill", "Starred") } else { ("star", "Star") };
        if let Some(i) = symbol(name, label, 20.0) {
            self.star.setImage(Some(&i));
        }
        self.star.setToolTip(Some(&NSString::from_str(label)));
        self.star.setContentTintColor(Some(&hex(if on { 0xf9ab00 } else { 0x444746 })));
    }

    /// Shows `title` unless the user is typing in the field.
    pub fn show_title(&self, title: &str) {
        let editing = self.title.currentEditor().is_some();
        if !editing && self.title.stringValue().to_string() != title {
            self.title.setStringValue(&NSString::from_str(title));
        }
        self.fit_title();
    }

    /// Wide enough for the text (at most 420 px), so the icons sit just after it.
    pub fn fit_title(&self) {
        let shown = self.title.attributedStringValue();
        // SAFETY: NSAttributedString's `size` (NSStringDrawing) takes no arguments.
        let size: NSSize = unsafe { msg_send![&*shown, size] };
        self.title_width.setConstant((size.width + 14.0).clamp(60.0, 420.0).ceil());
    }
}

/// An attributed title in the docs font (`px`, #`rgb`), optionally underlined.
fn face_text(cx: &AppContext, text: &str, px: f64, rgb: u32, underline: bool) -> Retained<objc2_foundation::NSMutableAttributedString> {
    let attr = objc2_foundation::NSMutableAttributedString::initWithString(objc2_foundation::NSMutableAttributedString::alloc(), &NSString::from_str(text));
    let font = docs_font(cx, px, Weight::Regular);
    let col = hex(rgb);
    let range = objc2_foundation::NSRange::new(0, text.encode_utf16().count());
    // SAFETY: font, colour and underline attributes over the whole string.
    unsafe {
        let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSFont"), value: &*font, range: range];
        let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSColor"), value: &*col, range: range];
        if underline {
            let one: Retained<AnyObject> = msg_send![objc2::class!(NSNumber), numberWithInt: 1i32];
            let _: () = msg_send![&*attr, addAttribute: &*NSString::from_str("NSUnderline"), value: &*one, range: range];
        }
    }
    attr
}

// Header button tags (docHeader:).
const HISTORY: isize = 1;
const COMMENTS: isize = 2;
const SHARE: isize = 3;
const STAR: isize = 4;
const MOVE: isize = 5;
const CLOUD: isize = 6;
const MOVE_TO: isize = 200; // + index into the spaces

/// A header button was used.
pub fn click(ed: &Rc<Editor>, tag: isize) {
    match tag {
        HISTORY => versions::show(ed),
        COMMENTS => ed.show_comments(!ed.comments_shown()),
        SHARE => toolbar::share(ed),
        STAR => {
            let on = {
                let mut m = ed.meta.borrow_mut();
                m.starred = !m.starred;
                m.starred
            };
            store::save_meta(&ed.cx, ed.doc, &ed.meta.borrow());
            ed.header.set_starred(on);
        }
        MOVE => move_menu(ed),
        CLOUD => {
            let menu = NSMenu::initWithTitle(NSMenu::alloc(ed.cx.mtm), &NSString::from_str("Save state"));
            // SAFETY: a plain item with no action.
            let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(&ed.header.saved_text.borrow()), None, &NSString::from_str("")) };
            item.setEnabled(false);
            let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, -2.0), Some(&*ed.header.cloud));
        }
        _ => {}
    }
}

/// "Move": the doc goes to another space (the space it is listed under).
fn move_menu(ed: &Rc<Editor>) {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(ed.cx.mtm), &NSString::from_str("Move to"));
    menu.setAutoenablesItems(false);
    let here = ed.meta.borrow().space.clone();
    let spaces: Vec<(String, String)> =
        ed.cx.controller.borrow().tree().ordered_spaces().iter().map(|s| (s.id.to_string(), s.name.clone())).collect();
    for (i, (id, name)) in spaces.iter().enumerate() {
        // SAFETY: `docMenuItem:` is on `Target`.
        let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&NSString::from_str(name), Some(sel!(docMenuItem:)), &NSString::from_str("")) };
        item.setTag(MOVE_TO + i as isize);
        // SAFETY: `docMenuItem:` is on `Target`, which the editor keeps alive.
        unsafe { item.setTarget(Some(&ed.target)) };
        item.setState(isize::from(*id == here));
    }
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, -2.0), Some(&*ed.header.move_to));
}

/// The title field was entered or left: the doc takes that name.
pub fn title_entered(ed: &Rc<Editor>) {
    ed.rename(&ed.header.title.stringValue().to_string());
    ed.focus();
}

/// The menu named by row button `index`, popped up under `button`.
pub fn open_menu(ed: &Rc<Editor>, index: usize, button: &NSView) {
    gmenus::open(ed, index, button);
}

/// Words, characters and characters without spaces of the doc.
pub fn counts(text: &str) -> (usize, usize, usize) {
    let words = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count();
    let chars = text
        .chars()
        .filter(|c| *c != '\u{fffc}' && *c != '\n')
        .count();
    let bare = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{fffc}')
        .count();
    (words, chars, bare)
}

/// A menu item was chosen.
pub fn menu_item(ed: &Rc<Editor>, tag: isize) {
    if (MOVE_TO..MOVE_TO + 50).contains(&tag) {
        let id = ed.cx.controller.borrow().tree().ordered_spaces().get((tag - MOVE_TO) as usize).map(|s| s.id.to_string());
        if let Some(id) = id {
            ed.meta.borrow_mut().space = id;
            store::save_meta(&ed.cx, ed.doc, &ed.meta.borrow());
            super::sidebar::refresh_all();
        }
        ed.focus();
        return;
    }
    gmenus::act(ed, tag);
}

pub(super) fn import_panel(ed: &Editor) {
    let panel = NSOpenPanel::openPanel(ed.cx.mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    let types: Vec<Retained<NSString>> = super::import::EXTENSIONS
        .iter()
        .map(|s| NSString::from_str(s))
        .collect();
    // SAFETY: allowedFileTypes takes an array of extensions.
    unsafe {
        let arr = NSArray::from_retained_slice(&types);
        let _: () = msg_send![&*panel, setAllowedFileTypes: &*arr];
    }
    panel.setMessage(Some(&NSString::from_str(
        "Choose a Word, Markdown or RTF file to open as a doc",
    )));
    let p2 = panel.clone();
    crate::features::window::sheet::panel(&panel, ed.cx.mtm, move |ok| {
        if ok
            && let Some(url) = p2.URL()
            && let Some(path) = url.path()
        {
            super::import::open_path(std::path::Path::new(&path.to_string()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_edit_reads_like_google() {
        assert_eq!(last_edit_text(100_000, 99_000), "Last edit was seconds ago");
        assert_eq!(last_edit_text(1_000_000, 1_000_000 - 61_000), "Last edit was 1 minute ago");
        assert_eq!(last_edit_text(10_000_000, 10_000_000 - 3 * 3_600_000), "Last edit was 3 hours ago");
        assert_eq!(last_edit_text(10_000_000_000, 10_000_000_000 - 2 * 86_400_000), "Last edit was 2 days ago");
    }

    #[test]
    fn counts_words_and_characters() {
        assert_eq!(counts(""), (0, 0, 0));
        assert_eq!(counts("Hello  big world\n- \u{fffc}x"), (4, 19, 15));
    }
}
