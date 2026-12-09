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
    NSBezelStyle, NSBezierPath, NSButton, NSColor, NSControlStateValueOn, NSFontTraitMask, NSImage,
    NSImageScaling, NSImageSymbolConfiguration, NSLayoutConstraint, NSMenu, NSMenuItem, NSOpenPanel, NSStackView,
    NSTextAlignment, NSTextField, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSDictionary, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Weight};

use super::editor::{Editor, Target};
use super::format::{self, ListKind, Style};
use super::toolbar::TbButton;
use super::{comments, store, toolbar, versions};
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
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocRuler"]
    pub struct Ruler;

    impl Ruler {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let margin = 96.0;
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
        let this = Self::alloc(mtm).set_ivars(());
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

// Menu item tags (docMenuItem:).
const NEW: isize = 1;
const IMPORT: isize = 2;
const COPY: isize = 3;
const EXPORT_DOCX: isize = 4;
const EXPORT_PDF: isize = 5;
const EXPORT_MD: isize = 6;
const SHARE_ITEM: isize = 7;
const VERSIONS: isize = 8;
const PRINT: isize = 9;
const UNDO: isize = 10;
const REDO: isize = 11;
const FIND: isize = 12;
const VIEW_OUTLINE: isize = 13;
const VIEW_COMMENTS: isize = 14;
const VIEW_RULER: isize = 15;
const VIEW_WORDS: isize = 16;
const INSERT_IMAGE: isize = 17;
const INSERT_TABLE: isize = 18;
const INSERT_LINK: isize = 19;
const INSERT_CHECKLIST: isize = 20;
const INSERT_COMMENT: isize = 21;
const STYLE: isize = 30; // + index into Style::ALL (7)
const BOLD: isize = 40;
const ITALIC: isize = 41;
const UNDERLINE: isize = 42;
const STRIKE: isize = 43;
const ALIGN: isize = 44; // + 0 left, 1 centre, 2 right, 3 justify
const SPACING: isize = 50; // + index into SPACINGS
const BULLETS: isize = 60;
const NUMBERS: isize = 61;
const CLEAR: isize = 62;
const WORD_COUNT: isize = 70;
const SHORTCUTS: isize = 71;

const SPACINGS: [(&str, f64); 4] = [
    ("Single", 1.0),
    ("1.15", 1.15),
    ("1.5", 1.5),
    ("Double", 2.0),
];

const SHORTCUT_LIST: &str = "Bold  \u{2318}B\nItalic  \u{2318}I\nUnderline  \u{2318}U\nStrikethrough  \u{21E7}\u{2318}X\nLink  \u{2318}K\nUndo  \u{2318}Z\nRedo  \u{21E7}\u{2318}Z\nFind  \u{2318}F\nNormal text  \u{2325}\u{2318}0\nHeading 1 to 3  \u{2325}\u{2318}1 to 3\nAlign left, centre, right, justify  \u{21E7}\u{2318}L, E, R, J\nHeading, bullet or checklist while typing  # , - or [ ] then a space";

struct MenuBuilder<'a> {
    menu: Retained<NSMenu>,
    ed: &'a Editor,
}

impl MenuBuilder<'_> {
    fn item(&self, title: &str, tag: isize, key: &str, shift: bool, checked: bool) {
        let item = self.new_item(title, Some(sel!(docMenuItem:)), key, shift);
        item.setTag(tag);
        // SAFETY: `docMenuItem:` is on `Target`, which the editor keeps alive.
        unsafe { item.setTarget(Some(&self.ed.target)) };
        item.setState(isize::from(checked));
        self.menu.addItem(&item);
    }

    fn new_item(
        &self,
        title: &str,
        action: Option<objc2::runtime::Sel>,
        key: &str,
        shift: bool,
    ) -> Retained<NSMenuItem> {
        // SAFETY: a plain menu item.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.ed.cx.mtm),
                &NSString::from_str(title),
                action,
                &NSString::from_str(key),
            )
        };
        let mut m = objc2_app_kit::NSEventModifierFlags::Command;
        if shift {
            m |= objc2_app_kit::NSEventModifierFlags::Shift;
        }
        item.setKeyEquivalentModifierMask(m);
        item
    }

    /// An item the responder chain answers (cut, copy, paste, select all).
    fn standard(&self, title: &str, action: objc2::runtime::Sel, key: &str) {
        self.menu
            .addItem(&self.new_item(title, Some(action), key, false));
    }

    fn sub(&self, title: &str, build: impl FnOnce(&MenuBuilder)) {
        let item = self.new_item(title, None, "", false);
        let inner = MenuBuilder {
            menu: NSMenu::initWithTitle(NSMenu::alloc(self.ed.cx.mtm), &NSString::from_str(title)),
            ed: self.ed,
        };
        inner.menu.setAutoenablesItems(false);
        build(&inner);
        item.setSubmenu(Some(&inner.menu));
        self.menu.addItem(&item);
    }

    fn line(&self) {
        self.menu
            .addItem(&NSMenuItem::separatorItem(self.ed.cx.mtm));
    }
}

/// The menu named by row button `index`, popped up under `button`.
pub fn open_menu(ed: &Rc<Editor>, index: usize, button: &NSView) {
    let name = MENUS.get(index).copied().unwrap_or("File");
    let b = MenuBuilder {
        menu: NSMenu::initWithTitle(NSMenu::alloc(ed.cx.mtm), &NSString::from_str(name)),
        ed,
    };
    b.menu.setAutoenablesItems(false);
    match name {
        "File" => {
            b.item("New doc", NEW, "", false, false);
            b.item("Open or import\u{2026}", IMPORT, "", false, false);
            b.item("Make a copy", COPY, "", false, false);
            b.line();
            b.sub("Export as", |m| {
                m.item("Word (.docx)", EXPORT_DOCX, "", false, false);
                m.item("PDF", EXPORT_PDF, "", false, false);
                m.item("Markdown (.md)", EXPORT_MD, "", false, false);
            });
            b.item("Share\u{2026}", SHARE_ITEM, "", false, false);
            b.item("Version history\u{2026}", VERSIONS, "", false, false);
            b.line();
            b.item("Print\u{2026}", PRINT, "p", false, false);
        }
        "Edit" => {
            b.item("Undo", UNDO, "z", false, false);
            b.item("Redo", REDO, "z", true, false);
            b.line();
            b.standard("Cut", sel!(cut:), "x");
            b.standard("Copy", sel!(copy:), "c");
            b.standard("Paste", sel!(paste:), "v");
            b.standard("Select all", sel!(selectAll:), "a");
            b.line();
            b.item("Find\u{2026}", FIND, "f", false, false);
        }
        "View" => {
            b.item("Outline", VIEW_OUTLINE, "", false, ed.outline_shown());
            b.item("Comments", VIEW_COMMENTS, "", false, ed.comments_shown());
            b.item("Ruler", VIEW_RULER, "", false, ed.ruler_shown());
            b.item("Word count", VIEW_WORDS, "", false, ed.words_shown());
        }
        "Insert" => {
            b.item("Image\u{2026}", INSERT_IMAGE, "", false, false);
            b.item("Table\u{2026}", INSERT_TABLE, "", false, false);
            b.item("Link\u{2026}", INSERT_LINK, "k", false, false);
            b.item("Checklist", INSERT_CHECKLIST, "", false, false);
            b.item("Comment\u{2026}", INSERT_COMMENT, "", false, false);
        }
        "Format" => {
            let style = format::style_of_selection(ed);
            b.sub("Styles", |m| {
                for (i, s) in Style::ALL.into_iter().enumerate() {
                    m.item(s.name(), STYLE + i as isize, "", false, style == s);
                }
            });
            b.line();
            b.item("Bold", BOLD, "b", false, format::is_bold(ed));
            b.item("Italic", ITALIC, "i", false, format::is_italic(ed));
            b.item("Underline", UNDERLINE, "u", false, format::is_underline(ed));
            b.item("Strikethrough", STRIKE, "x", true, format::is_strike(ed));
            b.line();
            let align = format::alignment(ed);
            b.sub("Align", |m| {
                for (i, (name, a)) in [
                    ("Left", NSTextAlignment::Left),
                    ("Centre", NSTextAlignment::Center),
                    ("Right", NSTextAlignment::Right),
                    ("Justified", NSTextAlignment::Justified),
                ]
                .into_iter()
                .enumerate()
                {
                    m.item(
                        name,
                        ALIGN + i as isize,
                        "",
                        false,
                        align == a || (i == 0 && align == NSTextAlignment::Natural),
                    );
                }
            });
            let ls = format::line_spacing(ed);
            b.sub("Line spacing", |m| {
                for (i, (name, v)) in SPACINGS.iter().enumerate() {
                    m.item(name, SPACING + i as isize, "", false, (v - ls).abs() < 0.03);
                }
            });
            let list = format::list_kind_of_caret(ed);
            b.sub("Lists", |m| {
                m.item(
                    "Bulleted list",
                    BULLETS,
                    "",
                    false,
                    list == Some(ListKind::Bullet),
                );
                m.item(
                    "Numbered list",
                    NUMBERS,
                    "",
                    false,
                    list == Some(ListKind::Number),
                );
                m.item(
                    "Checklist",
                    INSERT_CHECKLIST,
                    "",
                    false,
                    format::is_checklist(ed),
                );
            });
            b.line();
            b.item("Clear formatting", CLEAR, "", false, false);
        }
        "Tools" => b.item("Word count\u{2026}", WORD_COUNT, "", false, false),
        _ => b.item("Keyboard shortcuts", SHORTCUTS, "", false, false),
    }
    b.menu
        .popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, 0.0), Some(button));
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
    let cx = ed.cx.clone();
    match tag {
        NEW => {
            crate::features::dispatch_action(&cx, super::NEW);
        }
        IMPORT => import_panel(ed),
        COPY => {
            let title = format!("Copy of {}", ed.meta.borrow().title);
            store::new_doc_from(&cx, &ed.text_copy(), &title);
        }
        EXPORT_DOCX => {
            crate::features::dispatch_action(&cx, "docs.export.docx");
        }
        EXPORT_PDF => {
            crate::features::dispatch_action(&cx, "docs.export.pdf");
        }
        EXPORT_MD => {
            crate::features::dispatch_action(&cx, "docs.export.md");
        }
        SHARE_ITEM => toolbar::share(ed),
        VERSIONS => versions::show(ed),
        PRINT => ed.print(),
        UNDO => ed.text.undoManager().iter().for_each(|u| u.undo()),
        REDO => ed.text.undoManager().iter().for_each(|u| u.redo()),
        FIND => {
            ed.focus();
            ed.finder(1);
        }
        VIEW_OUTLINE => ed.show_outline(!ed.outline_shown()),
        VIEW_COMMENTS => ed.show_comments(!ed.comments_shown()),
        VIEW_RULER => ed.show_ruler(!ed.ruler_shown()),
        VIEW_WORDS => ed.show_words(!ed.words_shown()),
        INSERT_IMAGE => toolbar::image_panel(ed),
        INSERT_TABLE => toolbar::table_sheet(ed),
        INSERT_LINK => toolbar::link_sheet(ed),
        INSERT_CHECKLIST => format::toggle_checklist(ed),
        INSERT_COMMENT => comments::add_sheet(ed),
        t if (STYLE..STYLE + Style::ALL.len() as isize).contains(&t) => format::set_style(ed, Style::ALL[(t - STYLE) as usize]),
        t if (MOVE_TO..MOVE_TO + 50).contains(&t) => {
            let id = ed.cx.controller.borrow().tree().ordered_spaces().get((t - MOVE_TO) as usize).map(|s| s.id.to_string());
            if let Some(id) = id {
                ed.meta.borrow_mut().space = id;
                store::save_meta(&ed.cx, ed.doc, &ed.meta.borrow());
                super::sidebar::refresh_all();
            }
        }
        BOLD => format::toggle_trait(ed, NSFontTraitMask::BoldFontMask),
        ITALIC => format::toggle_trait(ed, NSFontTraitMask::ItalicFontMask),
        UNDERLINE => format::toggle_underline(ed),
        STRIKE => format::toggle_strike(ed),
        t if (ALIGN..ALIGN + 4).contains(&t) => {
            let a = [
                NSTextAlignment::Left,
                NSTextAlignment::Center,
                NSTextAlignment::Right,
                NSTextAlignment::Justified,
            ][(t - ALIGN) as usize];
            format::set_alignment(ed, a);
        }
        t if (SPACING..SPACING + 4).contains(&t) => {
            format::set_line_spacing(ed, SPACINGS[(t - SPACING) as usize].1)
        }
        BULLETS => format::toggle_list(ed, ListKind::Bullet),
        NUMBERS => format::toggle_list(ed, ListKind::Number),
        CLEAR => clear_formatting(ed),
        WORD_COUNT => {
            let (w, c, bare) = counts(&ed.text.string().to_string());
            let detail = format!("Words: {w}\nCharacters: {c}\nCharacters without spaces: {bare}");
            crate::features::window::sheet::notice(cx.mtm, "Word count", Some(&detail));
        }
        SHORTCUTS => crate::features::window::sheet::notice(
            cx.mtm,
            "Keyboard shortcuts",
            Some(SHORTCUT_LIST),
        ),
        _ => {}
    }
    if !matches!(tag, NEW | IMPORT | PRINT | FIND | WORD_COUNT | SHORTCUTS) {
        ed.focus();
    }
    toolbar::sync(ed);
}

/// Back to plain text: normal style, no colours, no bold, italic, underline or strikethrough.
fn clear_formatting(ed: &Rc<Editor>) {
    format::set_style(ed, Style::Normal);
    format::set_text_color(ed, None);
    format::set_highlight(ed, None);
    if format::is_bold(ed) {
        format::toggle_trait(ed, NSFontTraitMask::BoldFontMask);
    }
    if format::is_italic(ed) {
        format::toggle_trait(ed, NSFontTraitMask::ItalicFontMask);
    }
    if format::is_underline(ed) {
        format::toggle_underline(ed);
    }
    if format::is_strike(ed) {
        format::toggle_strike(ed);
    }
}

fn import_panel(ed: &Editor) {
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
