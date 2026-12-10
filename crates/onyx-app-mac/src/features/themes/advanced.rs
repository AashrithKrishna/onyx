//! The full theme editor window: every property of a theme with a live preview, a schedule,
//! and the developer tools (edit as text, reveal, export, import). Opened from the popover's
//! "More options…" button and from Settings.
//!
//! Each override is optional: "Auto" derives it from the gradient exactly as before. Every
//! change paints the real window at once and is written to the space after 500 ms (one undo
//! step) and when the window closes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSButton, NSColor, NSColorSpace, NSColorWell, NSColorWellStyle,
    NSControlSize, NSFontManager, NSLayoutAttribute, NSOpenPanel,
    NSPopUpButton, NSSavePanel, NSScrollView, NSSegmentSwitchTracking, NSSegmentedControl,
    NSSlider, NSStackView, NSStackViewGravity, NSSwitch, NSTextAlignment, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSInteger, NSPoint, NSRect, NSSize, NSString};
use onyx_core::theme::overrides::{
    BASE_RADIUS, BASE_ROW_HEIGHT, BLUR_MAX, Background, DIM_MAX, Density, Fit, Overrides,
    RADIUS_MAX, ROW_HEIGHT_MAX, ROW_HEIGHT_MIN,
};
use onyx_core::theme::schedule::{Mode, Schedule, Slot, format_time, parse_time};
use onyx_core::theme::{Rgb, Scheme, SpaceTheme};
use uuid::Uuid;

use super::dev;
use super::model::{self, HARMONIES, TEXTURES, harmony_label, texture_label};
use super::preview::{self, Preview};
use super::schedule;
use super::views::Wheel;
use crate::context::AppContext;
use crate::features::fonts::page::{MenuEntry, bundled_available, font_menu};
use crate::features::window::theme_look::{Look, Tone, tone_with};

const WIDTH: f64 = 1040.0;
const HEIGHT: f64 = 740.0;
const FORM: f64 = 448.0;
const PAD: f64 = 16.0;
const COMMIT_AFTER: Duration = Duration::from_millis(500);

// The welcome tour's palette (resources/welcome/welcome.css).
const G1: (f64, f64, f64) = (15.0, 59.0, 64.0);
const G2: (f64, f64, f64) = (29.0, 90.0, 82.0);
const INK: (f64, f64, f64) = (241.0, 245.0, 244.0);
/// Errors are amber, never red or pink.
const AMBER: (f64, f64, f64) = (244.0, 184.0, 96.0);

fn rgb8(c: (f64, f64, f64), a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0 / 255.0, c.1 / 255.0, c.2 / 255.0, a)
}

// MARK: - Field tables

struct ColourField {
    label: &'static str,
    help: &'static str,
    get: fn(&Overrides) -> Option<Rgb>,
    set: fn(&mut Overrides, Option<Rgb>),
    /// The Auto colour, shown while Auto is on.
    auto: fn(dark: bool, underlay: Rgb) -> Rgb,
}

fn unit_rgb(c: [f64; 3]) -> Rgb {
    Rgb(c[0] * 255.0, c[1] * 255.0, c[2] * 255.0)
}

fn auto_tone(t: Tone, dark: bool) -> Rgb {
    unit_rgb(tone_with(&Look::default(), t, dark).0)
}

const COLOURS: [ColourField; 6] = [
    ColourField {
        label: "Accent",
        help: "Focus rings and the outline around the selected space.",
        get: |o| o.accent,
        set: |o, c| o.accent = c,
        auto: |_, _| {
            NSColor::controlAccentColor()
                .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
                .map_or(Rgb(10.0, 132.0, 255.0), |c| {
                    Rgb(
                        c.redComponent() * 255.0,
                        c.greenComponent() * 255.0,
                        c.blueComponent() * 255.0,
                    )
                })
        },
    },
    ColourField {
        label: "Sidebar tint",
        help: "A colour over the sidebar, also used by the command bar and toasts.",
        get: |o| o.sidebar_tint,
        set: |o, c| o.sidebar_tint = c,
        auto: |_, underlay| underlay,
    },
    ColourField {
        label: "Primary text",
        help: "Tab titles and the command bar's text.",
        get: |o| o.text_primary,
        set: |o, c| o.text_primary = c,
        auto: |dark, _| auto_tone(Tone::Ink, dark),
    },
    ColourField {
        label: "Secondary text",
        help: "Icons, paths and section labels.",
        get: |o| o.text_secondary,
        set: |o, c| o.text_secondary = c,
        auto: |dark, _| auto_tone(Tone::Ink2, dark),
    },
    ColourField {
        label: "Selected row",
        help: "The current tab's row.",
        get: |o| o.selected_row,
        set: |o, c| o.selected_row = c,
        auto: |dark, _| auto_tone(Tone::Selected, dark),
    },
    ColourField {
        label: "Hovered row",
        help: "The row under the pointer.",
        get: |o| o.hover_row,
        set: |o, c| o.hover_row = c,
        auto: |dark, _| auto_tone(Tone::Hover, dark),
    },
];

struct NumField {
    label: &'static str,
    help: &'static str,
    min: f64,
    max: f64,
    auto: f64,
    unit: &'static str,
    get: fn(&Overrides) -> Option<f64>,
    set: fn(&mut Overrides, Option<f64>),
}

const NUMBERS: [NumField; 3] = [
    NumField {
        label: "Sidebar opacity",
        help: "How strongly the tint covers the sidebar. Needs a sidebar tint.",
        min: 0.0,
        max: 1.0,
        auto: 0.5,
        unit: "%",
        get: |o| o.sidebar_opacity,
        set: |o, v| o.sidebar_opacity = v,
    },
    NumField {
        label: "Corner radius",
        help: "Rows, the page, the command bar and toasts.",
        min: 0.0,
        max: RADIUS_MAX,
        auto: BASE_RADIUS,
        unit: " pt",
        get: |o| o.corner_radius,
        set: |o, v| o.corner_radius = v,
    },
    NumField {
        label: "Row height",
        help: "Sidebar rows, before density.",
        min: ROW_HEIGHT_MIN,
        max: ROW_HEIGHT_MAX,
        auto: BASE_ROW_HEIGHT,
        unit: " pt",
        get: |o| o.row_height,
        set: |o, v| o.row_height = v,
    },
];

const DENSITIES: [(Option<Density>, &str); 4] = [
    (None, "Auto"),
    (Some(Density::Compact), "Compact"),
    (Some(Density::Comfortable), "Comfortable"),
    (Some(Density::Spacious), "Spacious"),
];

const FITS: [(Fit, &str); 4] = [
    (Fit::Cover, "Fill the window"),
    (Fit::Contain, "Fit inside"),
    (Fit::Stretch, "Stretch"),
    (Fit::Center, "Centre"),
];

const MODES: [(Mode, &str); 3] = [
    (Mode::Off, "Off"),
    (Mode::System, "Follow the system's light or dark"),
    (Mode::Times, "Switch at set times"),
];

// MARK: - State

struct ColourRow {
    auto: Retained<NSSwitch>,
    well: Retained<NSColorWell>,
}

struct NumRow {
    auto: Retained<NSSwitch>,
    slider: Retained<NSSlider>,
    value: Retained<NSTextField>,
}

pub struct Adv {
    pub space: Uuid,
    name: String,
    original: Option<SpaceTheme>,
    pub theme: RefCell<SpaceTheme>,
    dirty: Cell<bool>,
    generation: Cell<u64>,
    /// The change came from the theme file, so the file is not written back over the user's
    /// own formatting.
    from_file: Cell<bool>,
    sched: RefCell<Schedule>,
    /// The schedule slot being edited (only with a schedule on).
    slot: Cell<Option<Slot>>,
    pub window: Retained<NSWindow>,
    preview: Preview,
    doc: Retained<NSView>,
    stack: Retained<NSStackView>,
    right: Retained<NSStackView>,
    wheel: Retained<Wheel>,
    scheme: Retained<NSSegmentedControl>,
    harmony: Retained<NSPopUpButton>,
    opacity: Retained<NSSlider>,
    add: Retained<NSButton>,
    remove: Retained<NSButton>,
    colours: Vec<ColourRow>,
    numbers: Vec<NumRow>,
    density: Retained<NSPopUpButton>,
    font: Retained<NSPopUpButton>,
    texture: Retained<NSSegmentedControl>,
    strength: Retained<NSSlider>,
    bg_name: Retained<NSTextField>,
    bg_remove: Retained<NSButton>,
    bg_fit: Retained<NSPopUpButton>,
    bg_blur: Retained<NSSlider>,
    bg_dim: Retained<NSSlider>,
    mode: Retained<NSPopUpButton>,
    times: Retained<NSStackView>,
    day: Retained<NSTextField>,
    night: Retained<NSTextField>,
    editing: Retained<NSStackView>,
    editing_slot: Retained<NSSegmentedControl>,
    copy_other: Retained<NSButton>,
    sched_status: Retained<NSTextField>,
    warning: Retained<NSTextField>,
    errors: Retained<NSTextField>,
    status: Retained<NSTextField>,
    _target: Retained<Target>,
}

thread_local! {
    static ADV: RefCell<Option<Rc<Adv>>> = const { RefCell::new(None) };
    /// The last problems found in the theme file, kept while the window is closed.
    static LAST_ERRORS: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn current() -> Option<Rc<Adv>> {
    ADV.with(|a| a.borrow().clone())
}

fn edit(f: impl FnOnce(&SpaceTheme) -> SpaceTheme) {
    let Some(a) = current() else { return };
    let next = f(&a.theme.borrow());
    a.changed(next, false);
}

fn edit_over(f: impl FnOnce(&mut Overrides)) {
    edit(|t| {
        let mut n = t.clone();
        f(&mut n.overrides);
        n
    });
}

// MARK: - Controls

define_class!(
    /// The window's content: the teal gradient from the welcome tour.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeEditorBackdrop"]
    struct Teal;

    impl Teal {
        /// Esc closes the editor; the theme is already applied and is written on the way out.
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if let Some(w) = self.window() {
                w.close();
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let colors = NSArray::from_retained_slice(&[rgb8(G1, 1.0), rgb8(G2, 1.0)]);
            if let Some(g) = objc2_app_kit::NSGradient::initWithColors(
                objc2_app_kit::NSGradient::alloc(),
                &colors,
            ) {
                g.drawInRect_angle(self.bounds(), -55.0);
            }
        }
    }
);

define_class!(
    /// A view whose origin is the top left, so the form starts at the top of its scroll view.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeEditorFlipped"]
    struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// Receives every control's action and the window's close.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeAdvancedTarget"]
    pub struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &objc2_foundation::NSNotification) {
            finish();
        }
    }

    impl Target {
        #[unsafe(method(schemeChanged:))]
        fn scheme_changed(&self, s: &NSSegmentedControl) {
            let scheme = [Scheme::Auto, Scheme::Light, Scheme::Dark][s.selectedSegment().clamp(0, 2) as usize];
            edit(|t| SpaceTheme { scheme, ..t.clone() });
        }

        #[unsafe(method(harmonyChanged:))]
        fn harmony_changed(&self, s: &NSPopUpButton) {
            let i = s.indexOfSelectedItem().clamp(0, 5) as usize;
            edit(|t| model::set_harmony(t, HARMONIES[i]));
        }

        #[unsafe(method(opacityChanged:))]
        fn opacity_changed(&self, s: &NSSlider) {
            let v = s.doubleValue();
            edit(|t| model::set_opacity(t, v));
        }

        #[unsafe(method(addDot:))]
        fn add_dot(&self, _s: Option<&AnyObject>) {
            edit(model::add_dot);
        }

        #[unsafe(method(removeDot:))]
        fn remove_dot(&self, _s: Option<&AnyObject>) {
            edit(|t| model::remove_dot(t, t.dots.len().saturating_sub(1)));
        }

        #[unsafe(method(colourAuto:))]
        fn colour_auto(&self, s: &NSSwitch) {
            let Some(a) = current() else { return };
            let i = usize::try_from(s.tag()).unwrap_or(0).min(COLOURS.len() - 1);
            let on = s.state() == 1;
            let picked = a.colours[i].well.color();
            edit_over(|o| (COLOURS[i].set)(o, if on { None } else { Some(rgb_of(&picked)) }));
        }

        #[unsafe(method(colourPicked:))]
        fn colour_picked(&self, w: &NSColorWell) {
            let i = usize::try_from(w.tag()).unwrap_or(0).min(COLOURS.len() - 1);
            let c = rgb_of(&w.color());
            edit_over(|o| (COLOURS[i].set)(o, Some(c)));
        }

        #[unsafe(method(numAuto:))]
        fn num_auto(&self, s: &NSSwitch) {
            let Some(a) = current() else { return };
            let i = usize::try_from(s.tag()).unwrap_or(0).min(NUMBERS.len() - 1);
            let v = a.numbers[i].slider.doubleValue();
            let on = s.state() == 1;
            edit_over(|o| (NUMBERS[i].set)(o, if on { None } else { Some(v) }));
        }

        #[unsafe(method(numChanged:))]
        fn num_changed(&self, s: &NSSlider) {
            let i = usize::try_from(s.tag()).unwrap_or(0).min(NUMBERS.len() - 1);
            let v = s.doubleValue();
            edit_over(|o| (NUMBERS[i].set)(o, Some(v)));
        }

        #[unsafe(method(densityChanged:))]
        fn density_changed(&self, s: &NSPopUpButton) {
            let d = DENSITIES[s.indexOfSelectedItem().clamp(0, 3) as usize].0;
            edit_over(|o| o.density = d);
        }

        #[unsafe(method(fontChanged:))]
        fn font_changed(&self, s: &NSPopUpButton) {
            let Some(item) = s.selectedItem() else { return };
            let family = (item.tag() == 1).then(|| item.title().to_string());
            edit_over(|o| o.font = family);
        }

        #[unsafe(method(textureChanged:))]
        fn texture_changed(&self, s: &NSSegmentedControl) {
            let k = TEXTURES[s.selectedSegment().clamp(0, 4) as usize];
            edit(|t| model::set_texture(t, k));
        }

        #[unsafe(method(strengthChanged:))]
        fn strength_changed(&self, s: &NSSlider) {
            let v = s.doubleValue();
            edit(|t| SpaceTheme { texture: v.clamp(0.0, 1.0), ..t.clone() });
        }

        #[unsafe(method(chooseImage:))]
        fn choose_image(&self, _s: Option<&AnyObject>) {
            choose_image(self.mtm());
        }

        #[unsafe(method(removeImage:))]
        fn remove_image(&self, _s: Option<&AnyObject>) {
            edit_over(|o| o.background = None);
        }

        #[unsafe(method(fitChanged:))]
        fn fit_changed(&self, s: &NSPopUpButton) {
            let fit = FITS[s.indexOfSelectedItem().clamp(0, 3) as usize].0;
            edit_over(|o| {
                if let Some(b) = &mut o.background {
                    b.fit = fit;
                }
            });
        }

        #[unsafe(method(blurChanged:))]
        fn blur_changed(&self, s: &NSSlider) {
            let v = s.doubleValue();
            edit_over(|o| {
                if let Some(b) = &mut o.background {
                    b.blur = v;
                }
            });
        }

        #[unsafe(method(dimChanged:))]
        fn dim_changed(&self, s: &NSSlider) {
            let v = s.doubleValue();
            edit_over(|o| {
                if let Some(b) = &mut o.background {
                    b.dim = v;
                }
            });
        }

        #[unsafe(method(modeChanged:))]
        fn mode_changed(&self, s: &NSPopUpButton) {
            if let Some(a) = current() {
                a.set_mode(MODES[s.indexOfSelectedItem().clamp(0, 2) as usize].0);
            }
        }

        #[unsafe(method(timeChanged:))]
        fn time_changed(&self, s: &NSTextField) {
            if let Some(a) = current() {
                a.set_time(s.tag() == 0, &s.stringValue().to_string());
            }
        }

        #[unsafe(method(slotChanged:))]
        fn slot_changed(&self, s: &NSSegmentedControl) {
            if let Some(a) = current() {
                a.switch_slot(if s.selectedSegment() == 0 { Slot::First } else { Slot::Second });
            }
        }

        #[unsafe(method(copyToOther:))]
        fn copy_to_other(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.copy_to_other();
            }
        }

        #[unsafe(method(editAsText:))]
        fn edit_as_text(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.edit_as_text();
            }
        }

        #[unsafe(method(revealFile:))]
        fn reveal_file(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.reveal();
            }
        }

        #[unsafe(method(exportTheme:))]
        fn export_theme(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.export(self.mtm());
            }
        }

        #[unsafe(method(importTheme:))]
        fn import_theme(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.import(self.mtm());
            }
        }

        #[unsafe(method(revert:))]
        fn revert(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                let original = a.original.clone();
                let base = original.unwrap_or_else(|| {
                    crate::context::context()
                        .and_then(|cx| {
                            cx.controller
                                .borrow()
                                .tree()
                                .space(a.space)
                                .map(onyx_browser::tint::space_theme)
                        })
                        .unwrap_or_default()
                });
                a.changed(base, false);
            }
        }

        #[unsafe(method(done:))]
        fn done(&self, _s: Option<&AnyObject>) {
            if let Some(a) = current() {
                a.window.close();
            }
        }
    }
);

fn rgb_of(c: &NSColor) -> Rgb {
    c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
        .map_or(Rgb(0.0, 0.0, 0.0), |c| {
            Rgb(
                c.redComponent() * 255.0,
                c.greenComponent() * 255.0,
                c.blueComponent() * 255.0,
            )
        })
}

fn ns_of(c: Rgb) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0 / 255.0, c.1 / 255.0, c.2 / 255.0, 1.0)
}

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text, alpha: f64, bold: bool) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    let font = crate::context::Typography.font(
        size,
        if bold { onyx_core::fonts::Weight::Bold } else { onyx_core::fonts::Weight::Regular },
    );
    l.setFont(Some(&font));
    l.setTextColor(Some(&rgb8(INK, alpha)));
    l
}

fn wrapping(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text, alpha: f64, width: f64) -> Retained<NSTextField> {
    let l = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&crate::context::Typography.font(size, onyx_core::fonts::Weight::Regular)));
    l.setTextColor(Some(&rgb8(INK, alpha)));
    l.setPreferredMaxLayoutWidth(width);
    l
}

fn hstack(mtm: MainThreadMarker, views: &[&NSView], spacing: f64) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setSpacing(spacing);
    r.setAlignment(NSLayoutAttribute::CenterY);
    for v in views {
        r.addView_inGravity(v, NSStackViewGravity::Leading);
    }
    r
}

fn vstack(mtm: MainThreadMarker, views: &[&NSView], spacing: f64) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    r.setSpacing(spacing);
    r.setAlignment(NSLayoutAttribute::Leading);
    for v in views {
        r.addView_inGravity(v, NSStackViewGravity::Top);
    }
    r
}

fn width(v: &NSView, w: f64) {
    v.widthAnchor().constraintEqualToConstant(w).setActive(true);
}

fn text_button(mtm: MainThreadMarker, title: &str, a11y: &str, target: &Target, action: objc2::runtime::Sel) -> Retained<NSButton> {
    // SAFETY: `Target` implements `action` and outlives the window.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target as &AnyObject), Some(action), mtm)
    };
    b.setControlSize(NSControlSize::Small);
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b
}

fn symbol_button(mtm: MainThreadMarker, symbol: &str, a11y: &str, target: &Target, action: objc2::runtime::Sel) -> Retained<NSButton> {
    let image = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&NSString::from_str(a11y)),
    )
    .expect("SF Symbol exists");
    // SAFETY: as above.
    let b = unsafe {
        NSButton::buttonWithImage_target_action(&image, Some(target as &AnyObject), Some(action), mtm)
    };
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b.setToolTip(Some(&NSString::from_str(a11y)));
    b
}

fn popup(mtm: MainThreadMarker, titles: &[&str], a11y: &str, target: &Target, action: objc2::runtime::Sel) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for t in titles {
        p.addItemWithTitle(&NSString::from_str(t));
    }
    if let Some(m) = p.menu() {
        m.setAutoenablesItems(false);
    }
    p.setControlSize(NSControlSize::Small);
    p.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    // SAFETY: as above.
    unsafe {
        p.setTarget(Some(target as &AnyObject));
        p.setAction(Some(action));
    }
    p
}

fn slider(mtm: MainThreadMarker, min: f64, max: f64, a11y: &str, target: &Target, action: objc2::runtime::Sel) -> Retained<NSSlider> {
    // SAFETY: as above.
    let s = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(min, min, max, Some(target as &AnyObject), Some(action), mtm)
    };
    s.setContinuous(true);
    s.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    width(&s, 170.0);
    s
}

fn auto_switch(mtm: MainThreadMarker, a11y: &str, tag: usize, target: &Target, action: objc2::runtime::Sel) -> Retained<NSSwitch> {
    let s = NSSwitch::new(mtm);
    s.setControlSize(NSControlSize::Mini);
    s.setTag(tag as NSInteger);
    s.setAccessibilityLabel(Some(&NSString::from_str(&format!("{a11y}: Auto"))));
    // SAFETY: as above.
    unsafe {
        s.setTarget(Some(target as &AnyObject));
        s.setAction(Some(action));
    }
    s
}

/// A titled glass card holding `rows`.
fn card(mtm: MainThreadMarker, title: &str, rows: &[&NSView]) -> Retained<NSView> {
    let head = label(mtm, title, onyx_core::fonts::Text::Body, 1.0, true);
    head.setAccessibilityLabel(Some(&NSString::from_str(title)));
    let mut views: Vec<&NSView> = vec![&head];
    views.extend_from_slice(rows);
    let inner = vstack(mtm, &views, 10.0);
    inner.setEdgeInsets(NSEdgeInsets { top: 12.0, left: 12.0, bottom: 12.0, right: 12.0 });
    let b = crate::features::window::look::rounded_box(mtm, &rgb8(INK, 0.07), 12.0, NSSize::ZERO);
    b.setContentView(Some(&inner));
    width(&b, FORM);
    Retained::into_super(b)
}

/// A form line: `title` on the left, the controls on the right.
fn line(mtm: MainThreadMarker, title: &str, controls: &[&NSView]) -> Retained<NSStackView> {
    let l = label(mtm, title, onyx_core::fonts::Text::Label, 0.85, false);
    width(&l, 116.0);
    let right = hstack(mtm, controls, 8.0);
    hstack(mtm, &[&l, &right], 8.0)
}

fn installed_families() -> Vec<String> {
    let fm = NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"));
    fm.availableFontFamilies()
        .iter()
        .map(|s| s.to_string())
        .filter(|f| !f.starts_with('.'))
        .collect()
}

// MARK: - Show

/// Opens the window for `space` (or brings it forward).
pub fn show(cx: &AppContext, space: Uuid) {
    if let Some(a) = current() {
        if a.space == space {
            a.window.makeKeyAndOrderFront(None);
            return;
        }
        a.window.close();
    }
    let mtm = cx.mtm;
    let Some(record) = cx.controller.borrow().tree().space(space).cloned() else {
        return;
    };
    let theme = onyx_browser::tint::space_theme(&record);
    // SAFETY: NSObject's `init`.
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    let t: &Target = &target;

    // Gradient.
    let side = 300.0;
    let wheel = Wheel::new(mtm, side);
    wheel.setAccessibilityLabel(Some(&NSString::from_str("Colour wheel. Arrow keys move the selected colour.")));
    let scheme_labels: Vec<_> = ["Auto", "Light", "Dark"].iter().map(|s| NSString::from_str(s)).collect();
    // SAFETY: `Target` implements `schemeChanged:` and lives as long as the window.
    let scheme = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&scheme_labels),
            NSSegmentSwitchTracking::SelectOne,
            Some(t as &AnyObject),
            Some(sel!(schemeChanged:)),
            mtm,
        )
    };
    scheme.setControlSize(NSControlSize::Small);
    scheme.setAccessibilityLabel(Some(&NSString::from_str("Light or dark")));
    let add = symbol_button(mtm, "plus", "Add colour", t, sel!(addDot:));
    let remove = symbol_button(mtm, "minus", "Remove colour", t, sel!(removeDot:));
    let names: Vec<&str> = HARMONIES.iter().map(|h| harmony_label(*h)).collect();
    let harmony = popup(mtm, &names, "Harmony", t, sel!(harmonyChanged:));
    let opacity = slider(
        mtm,
        onyx_core::theme::gradient::MIN_OPACITY,
        onyx_core::theme::gradient::MAX_OPACITY,
        "Gradient opacity",
        t,
        sel!(opacityChanged:),
    );
    let gradient = card(
        mtm,
        "Gradient",
        &[
            &*wheel as &NSView,
            &hstack(mtm, &[&add, &remove, &harmony], 8.0),
            &line(mtm, "Light or dark", &[&scheme]),
            &line(mtm, "Opacity", &[&opacity]),
        ],
    );

    // Colours.
    let mut colour_rows = Vec::new();
    let mut colour_lines: Vec<Retained<NSStackView>> = Vec::new();
    for (i, f) in COLOURS.iter().enumerate() {
        let auto = auto_switch(mtm, f.label, i, t, sel!(colourAuto:));
        let well = NSColorWell::colorWellWithStyle(NSColorWellStyle::Minimal, mtm);
        well.setTag(i as NSInteger);
        well.setAccessibilityLabel(Some(&NSString::from_str(f.label)));
        well.setAccessibilityHelp(Some(&NSString::from_str(f.help)));
        // SAFETY: as above.
        unsafe {
            well.setTarget(Some(t as &AnyObject));
            well.setAction(Some(sel!(colourPicked:)));
        }
        width(&well, 44.0);
        well.heightAnchor().constraintEqualToConstant(22.0).setActive(true);
        let hint = label(mtm, "Auto", onyx_core::fonts::Text::Caption, 0.6, false);
        colour_lines.push(line(mtm, f.label, &[&auto, &hint, &well]));
        colour_rows.push(ColourRow { auto, well });
    }
    let colour_refs: Vec<&NSView> = colour_lines.iter().map(|l| &***l as &NSView).collect();
    let colours_card = card(mtm, "Colours", &colour_refs);

    // Shape: radius, row height, density.
    let mut number_rows = Vec::new();
    let mut number_lines: Vec<Retained<NSStackView>> = Vec::new();
    for (i, f) in NUMBERS.iter().enumerate() {
        let auto = auto_switch(mtm, f.label, i, t, sel!(numAuto:));
        let s = slider(mtm, f.min, f.max, f.label, t, sel!(numChanged:));
        s.setTag(i as NSInteger);
        s.setAccessibilityHelp(Some(&NSString::from_str(f.help)));
        let value = label(mtm, "", onyx_core::fonts::Text::Caption, 0.7, false);
        width(&value, 44.0);
        number_lines.push(line(mtm, f.label, &[&auto, &s, &value]));
        number_rows.push(NumRow { auto, slider: s, value });
    }
    let density_titles: Vec<&str> = DENSITIES.iter().map(|d| d.1).collect();
    let density = popup(mtm, &density_titles, "Row density", t, sel!(densityChanged:));
    let density_line = line(mtm, "Density", &[&density]);
    let mut shape_views: Vec<&NSView> = number_lines.iter().map(|l| &***l as &NSView).collect();
    shape_views.push(&density_line);
    let shape = card(mtm, "Rows and shape", &shape_views);

    // Font.
    let font = popup(mtm, &["Auto"], "Interface font", t, sel!(fontChanged:));
    font.removeAllItems();
    let auto_item = font.menu().inspect(|m| {
        // SAFETY: plain item with no action of its own; the popup's target gets the action.
        let item = unsafe {
            objc2_app_kit::NSMenuItem::initWithTitle_action_keyEquivalent(
                objc2_app_kit::NSMenuItem::alloc(mtm),
                &NSString::from_str("Auto"),
                None,
                &NSString::from_str(""),
            )
        };
        item.setTag(0);
        m.addItem(&item);
    });
    if let Some(menu) = auto_item {
        let bundled: Vec<&str> = bundled_available();
        for e in font_menu(&installed_families(), &bundled, false) {
            match e {
                MenuEntry::Separator => menu.addItem(&objc2_app_kit::NSMenuItem::separatorItem(mtm)),
                MenuEntry::Header(h) => {
                    let item = objc2_app_kit::NSMenuItem::new(mtm);
                    item.setTitle(&NSString::from_str(h));
                    item.setEnabled(false);
                    item.setTag(2);
                    menu.addItem(&item);
                }
                MenuEntry::Item(value, title) if value != "system" => {
                    let item = objc2_app_kit::NSMenuItem::new(mtm);
                    item.setTitle(&NSString::from_str(&title));
                    item.setTag(1);
                    menu.addItem(&item);
                }
                MenuEntry::Item(..) => {}
            }
        }
    }
    width(&font, 220.0);
    let font_note = wrapping(
        mtm,
        "Used for the sidebar and bar while Settings has no interface font of its own.",
        onyx_core::fonts::Text::Caption,
        0.6,
        FORM - 24.0,
    );
    let font_card = card(mtm, "Font", &[&line(mtm, "Interface font", &[&font]), &font_note]);

    // Background image.
    let choose = text_button(mtm, "Choose image…", "Choose a background image", t, sel!(chooseImage:));
    let bg_remove = text_button(mtm, "Remove", "Remove the background image", t, sel!(removeImage:));
    let bg_name = label(mtm, "None", onyx_core::fonts::Text::Caption, 0.7, false);
    bg_name.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle);
    width(&bg_name, 150.0);
    let fit_titles: Vec<&str> = FITS.iter().map(|f| f.1).collect();
    let bg_fit = popup(mtm, &fit_titles, "Background fit", t, sel!(fitChanged:));
    let bg_blur = slider(mtm, 0.0, BLUR_MAX, "Background blur", t, sel!(blurChanged:));
    let bg_dim = slider(mtm, 0.0, DIM_MAX, "Background dim", t, sel!(dimChanged:));
    let bg_note = wrapping(
        mtm,
        "PNG, JPEG or HEIC, at most 4096 pixels a side.",
        onyx_core::fonts::Text::Caption,
        0.6,
        FORM - 24.0,
    );
    let bg_card = card(
        mtm,
        "Background image",
        &[
            &hstack(mtm, &[&choose, &bg_remove, &bg_name], 8.0),
            &line(mtm, "Fit", &[&bg_fit]),
            &line(mtm, "Blur", &[&bg_blur]),
            &line(mtm, "Dim", &[&bg_dim]),
            &bg_note,
        ],
    );

    // Texture.
    let tex_labels: Vec<_> = TEXTURES.iter().map(|k| NSString::from_str(texture_label(*k))).collect();
    // SAFETY: `Target` implements `textureChanged:`.
    let texture = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&tex_labels),
            NSSegmentSwitchTracking::SelectOne,
            Some(t as &AnyObject),
            Some(sel!(textureChanged:)),
            mtm,
        )
    };
    texture.setControlSize(NSControlSize::Small);
    texture.setAccessibilityLabel(Some(&NSString::from_str("Texture kind")));
    let strength = slider(mtm, 0.0, 1.0, "Texture strength", t, sel!(strengthChanged:));
    let texture_card = card(
        mtm,
        "Texture",
        &[&texture as &NSView, &line(mtm, "Strength", &[&strength])],
    );

    // Schedule.
    let mode_titles: Vec<&str> = MODES.iter().map(|m| m.1).collect();
    let mode = popup(mtm, &mode_titles, "Schedule mode", t, sel!(modeChanged:));
    let time_field = |tag: isize, a11y: &str| {
        let f = NSTextField::textFieldWithString(&NSString::from_str("07:00"), mtm);
        f.setTag(tag as NSInteger);
        f.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
        f.setAlignment(NSTextAlignment::Center);
        // SAFETY: as above.
        unsafe {
            f.setTarget(Some(t as &AnyObject));
            f.setAction(Some(sel!(timeChanged:)));
        }
        width(&f, 64.0);
        f
    };
    let day = time_field(0, "Day theme starts at, as hours and minutes");
    let night = time_field(1, "Night theme starts at, as hours and minutes");
    let times = hstack(
        mtm,
        &[&label(mtm, "Day from", onyx_core::fonts::Text::Label, 0.85, false), &day, &label(mtm, "Night from", onyx_core::fonts::Text::Label, 0.85, false), &night],
        8.0,
    );
    let slot_labels = [NSString::from_str("Light"), NSString::from_str("Dark")];
    // SAFETY: `Target` implements `slotChanged:`.
    let editing_slot = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&slot_labels),
            NSSegmentSwitchTracking::SelectOne,
            Some(t as &AnyObject),
            Some(sel!(slotChanged:)),
            mtm,
        )
    };
    editing_slot.setControlSize(NSControlSize::Small);
    editing_slot.setAccessibilityLabel(Some(&NSString::from_str("Which of the two themes you are editing")));
    let copy_other = text_button(mtm, "Copy to the other theme", "Copy this theme to the other schedule theme", t, sel!(copyToOther:));
    let editing = hstack(mtm, &[&label(mtm, "Editing", onyx_core::fonts::Text::Label, 0.85, false), &editing_slot, &copy_other], 8.0);
    let sched_status = wrapping(mtm, "", onyx_core::fonts::Text::Caption, 0.7, FORM - 24.0);
    let schedule_card = card(
        mtm,
        "Schedule",
        &[&line(mtm, "Switch themes", &[&mode]), &times, &editing, &sched_status],
    );

    // Developer.
    let edit_text = text_button(mtm, "Edit as text…", "Edit this theme as text", t, sel!(editAsText:));
    let reveal = text_button(mtm, "Reveal theme file", "Reveal the theme file in Finder", t, sel!(revealFile:));
    let export = text_button(mtm, "Export…", "Export this theme as an onyxtheme file", t, sel!(exportTheme:));
    let import = text_button(mtm, "Import…", "Import an onyxtheme file", t, sel!(importTheme:));
    let status = wrapping(mtm, "", onyx_core::fonts::Text::Caption, 0.7, FORM - 24.0);
    let dev_card = card(
        mtm,
        "Developer",
        &[
            &hstack(mtm, &[&edit_text, &reveal], 8.0),
            &hstack(mtm, &[&export, &import], 8.0),
            &wrapping(
                mtm,
                "Edit as text opens theme.json in your editor. Onyx applies each valid save at once; mistakes appear below the preview.",
                onyx_core::fonts::Text::Caption,
                0.6,
                FORM - 24.0,
            ),
            &status,
        ],
    );

    // The form column.
    let stack = vstack(
        mtm,
        &[&gradient, &colours_card, &shape, &font_card, &bg_card, &texture_card, &schedule_card, &dev_card],
        12.0,
    );
    stack.setEdgeInsets(NSEdgeInsets { top: PAD, left: PAD, bottom: PAD, right: PAD });
    stack.setTranslatesAutoresizingMaskIntoConstraints(true);
    let doc: Retained<NSView> = {
        // SAFETY: NSView's designated initialiser on a subclass without ivars.
        let v: Retained<Flipped> = unsafe { msg_send![Flipped::alloc(mtm), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(FORM + 2.0 * PAD, 2000.0))] };
        Retained::into_super(v)
    };
    doc.addSubview(&stack);
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDrawsBackground(false);
    scroll.setDocumentView(Some(&doc));
    scroll.setAccessibilityLabel(Some(&NSString::from_str("Theme settings")));

    // The right column: preview, warnings, errors, footer.
    let preview = Preview::new(mtm);
    width(&preview.view, preview::SIZE.0);
    preview.view.heightAnchor().constraintEqualToConstant(preview::SIZE.1).setActive(true);
    let warning = wrapping(mtm, "", onyx_core::fonts::Text::Label, 1.0, preview::SIZE.0);
    warning.setTextColor(Some(&rgb8(AMBER, 1.0)));
    warning.setHidden(true);
    warning.setAccessibilityLabel(Some(&NSString::from_str("Contrast warning")));
    let errors = wrapping(mtm, "", onyx_core::fonts::Text::Label, 1.0, preview::SIZE.0);
    errors.setTextColor(Some(&rgb8(AMBER, 1.0)));
    errors.setHidden(true);
    errors.setAccessibilityLabel(Some(&NSString::from_str("Problems in the theme file")));
    let revert = text_button(mtm, "Revert changes", "Revert to how the theme was when this window opened", t, sel!(revert:));
    let done = text_button(mtm, "Done", "Close the theme editor", t, sel!(done:));
    done.setKeyEquivalent(&NSString::from_str("\r"));
    let footer = hstack(mtm, &[&revert, &done], 8.0);
    let right = vstack(mtm, &[&preview.view, &warning, &errors, &footer], 12.0);
    right.setEdgeInsets(NSEdgeInsets { top: PAD, left: 4.0, bottom: PAD, right: PAD });

    let backdrop: Retained<Teal> = unsafe { msg_send![Teal::alloc(mtm), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, HEIGHT))] };
    let scroll_w = FORM + 2.0 * PAD + 14.0;
    // The form scrolls on the left, full height; the preview column sticks to the top right.
    scroll.setTranslatesAutoresizingMaskIntoConstraints(true);
    scroll.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(scroll_w, HEIGHT)));
    scroll.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable);
    backdrop.addSubview(&scroll);
    right.setTranslatesAutoresizingMaskIntoConstraints(true);
    let fit = right.fittingSize();
    right.setFrame(NSRect::new(
        NSPoint::new(scroll_w, HEIGHT - fit.height),
        NSSize::new(WIDTH - scroll_w, fit.height),
    ));
    right.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewMinYMargin);
    backdrop.addSubview(&right);

    // SAFETY: the standard window initialiser on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, HEIGHT)),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned here and the editor closes it before it is dropped.
    unsafe { window.setReleasedWhenClosed(false) };
    crate::features::window::skip_snapshot(&window);
    window.setTitle(&NSString::from_str(&format!("Theme editor: {}", record.name)));
    window.setContentView(Some(&backdrop));
    window.setMinSize(NSSize::new(900.0, 560.0));
    // The teal is dark, so controls draw in their dark style whatever the system is.
    // SAFETY: the name is an immutable extern static.
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    window.setDelegate(Some(ProtocolObject::from_ref(t)));
    window.setAccessibilityLabel(Some(&NSString::from_str("Theme editor")));

    let sched = schedule::get(&cx.data_dir, space);
    let slot = sched.slot_at(schedule::local_minutes(), false).filter(|_| sched.is_on());
    let adv = Rc::new(Adv {
        space,
        name: record.name.clone(),
        original: record.theme.clone(),
        theme: RefCell::new(theme),
        dirty: Cell::new(false),
        generation: Cell::new(0),
        from_file: Cell::new(false),
        sched: RefCell::new(sched),
        slot: Cell::new(slot),
        window,
        preview,
        doc,
        stack,
        right,
        wheel,
        scheme,
        harmony,
        opacity,
        add,
        remove,
        colours: colour_rows,
        numbers: number_rows,
        density,
        font,
        texture,
        strength,
        bg_name,
        bg_remove,
        bg_fit,
        bg_blur,
        bg_dim,
        mode,
        times,
        day,
        night,
        editing,
        editing_slot,
        copy_other,
        sched_status,
        warning,
        errors,
        status,
        _target: target,
    });
    adv.wheel.set_on_change(Box::new(|t| edit(|_| t.clone())));
    ADV.with(|a| *a.borrow_mut() = Some(adv.clone()));
    let last = LAST_ERRORS.with(|e| e.borrow().clone());
    adv.set_errors(&last);
    adv.sync();
    adv.apply();
    adv.window.makeKeyAndOrderFront(None);
    adv.window.makeFirstResponder(Some(&*adv.wheel));
}

fn finish() {
    let Some(a) = ADV.with(|x| x.borrow_mut().take()) else {
        return;
    };
    a.generation.set(a.generation.get() + 1);
    if a.dirty.get() {
        a.commit();
    }
    if let Some(cx) = crate::context::context() {
        schedule::evaluate(&cx);
        super::apply_current(&cx);
    }
}

fn choose_image(mtm: MainThreadMarker) {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str("Choose a PNG, JPEG or HEIC image")));
    let types: Vec<_> = ["png", "jpg", "jpeg", "heic"].iter().map(|s| NSString::from_str(s)).collect();
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else { return };
        let Some(a) = current() else { return };
        a.use_image(std::path::Path::new(&path.to_string()));
    });
}

// MARK: - Behaviour

impl Adv {
    fn cx(&self) -> Option<Rc<AppContext>> {
        crate::context::context()
    }

    /// A change from a control (or, with `from_file`, from the theme file).
    fn changed(self: &Rc<Self>, next: SpaceTheme, from_file: bool) {
        if *self.theme.borrow() == next {
            return;
        }
        *self.theme.borrow_mut() = next;
        self.dirty.set(true);
        self.from_file.set(from_file);
        self.sync();
        self.apply();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let when = DispatchTime::try_from(COMMIT_AFTER).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(a) = current()
                && a.generation.get() == generation
            {
                a.commit();
            }
        });
    }

    /// Paints the window and the preview with the theme, and refreshes the warnings.
    fn apply(&self) {
        let Some(cx) = self.cx() else { return };
        let theme = self.theme.borrow().clone();
        self.preview.show(&cx, &theme);
        super::apply_current(&cx);
        self.show_warnings();
        self.sync_colours_auto();
    }

    /// The preview column grows with a warning or an error, keeping its top fixed.
    fn relayout_right(&self) {
        self.right.layoutSubtreeIfNeeded();
        let fit = self.right.fittingSize();
        let f = self.right.frame();
        self.right.setFrame(NSRect::new(
            NSPoint::new(f.origin.x, self.window.contentView().map_or(HEIGHT, |v| v.bounds().size.height) - fit.height),
            NSSize::new(f.size.width, fit.height),
        ));
    }

    fn show_warnings(&self) {
        let w = super::contrast_warnings();
        let text = w
            .iter()
            .map(|(what, ratio)| {
                format!("{what} is hard to read on the sidebar ({ratio:.1} to 1; 4.5 to 1 is the least that reads well).")
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.warning.setStringValue(&NSString::from_str(&text));
        self.warning.setHidden(w.is_empty());
        self.relayout_right();
    }

    /// Writes the theme to the space (or to the schedule slot being edited), and to the theme
    /// folder when one is being edited as text.
    fn commit(&self) {
        let Some(cx) = self.cx() else { return };
        let theme = self.theme.borrow().clone();
        let active = schedule::active_slot(&cx, self.space);
        if let Some(slot) = self.slot.get() {
            let mut s = self.sched.borrow_mut();
            s.set_theme(slot, theme.clone());
            schedule::set(&cx.data_dir, self.space, s.clone());
            if active == Some(slot) {
                super::editor::write(self.space, Some(theme.clone()));
            }
        } else {
            super::editor::write(self.space, Some(theme.clone()));
        }
        if dev::is_watching() && !self.from_file.get() {
            let _ = dev::write_dev_folder(&cx.data_dir, self.space, &self.name, &theme);
        }
    }

    /// Puts every control in step with the theme.
    fn sync(&self) {
        let t = self.theme.borrow().clone();
        self.wheel.set_theme(&t);
        self.scheme.setSelectedSegment(match t.scheme {
            Scheme::Auto => 0,
            Scheme::Light => 1,
            Scheme::Dark => 2,
        });
        let n = t.dots.len();
        self.add.setEnabled(n > 0 && n < 3 && !t.dots.iter().any(|d| d.custom));
        self.remove.setEnabled(n > 0);
        let enabled = model::enabled_harmonies(&t);
        for (i, h) in HARMONIES.iter().enumerate() {
            if let Some(item) = self.harmony.itemAtIndex(i as NSInteger) {
                item.setEnabled(enabled.contains(h));
            }
        }
        self.harmony
            .selectItemAtIndex(HARMONIES.iter().position(|h| *h == t.harmony).unwrap_or(5) as NSInteger);
        self.harmony.setEnabled(n > 1);
        self.opacity.setDoubleValue(t.opacity);
        let o = &t.overrides;
        for (i, f) in NUMBERS.iter().enumerate() {
            let row = &self.numbers[i];
            let v = (f.get)(o);
            row.auto.setState(isize::from(v.is_none()));
            row.slider.setEnabled(v.is_some());
            let shown = v.unwrap_or(f.auto);
            row.slider.setDoubleValue(shown);
            let text = if f.unit == "%" {
                format!("{:.0}%", shown * 100.0)
            } else {
                format!("{shown:.0}{}", f.unit)
            };
            row.value.setStringValue(&NSString::from_str(&if v.is_some() { text } else { "Auto".into() }));
        }
        self.density.selectItemAtIndex(
            DENSITIES.iter().position(|d| d.0 == o.density).unwrap_or(0) as NSInteger,
        );
        let font_index = o
            .font
            .as_ref()
            .map(|f| self.font.indexOfItemWithTitle(&NSString::from_str(f)))
            .filter(|i| *i >= 0);
        self.font.selectItemAtIndex(font_index.unwrap_or(0));
        self.texture
            .setSelectedSegment(TEXTURES.iter().position(|k| *k == t.texture_kind).unwrap_or(0) as NSInteger);
        self.strength.setDoubleValue(t.texture);
        self.strength.setEnabled(t.texture_kind != onyx_core::theme::Texture::None);
        let bg = o.background.as_ref();
        self.bg_name.setStringValue(&NSString::from_str(if bg.is_some() { "Image chosen" } else { "None" }));
        self.bg_remove.setEnabled(bg.is_some());
        for c in [&*self.bg_fit as &objc2_app_kit::NSControl, &*self.bg_blur, &*self.bg_dim] {
            c.setEnabled(bg.is_some());
        }
        if let Some(b) = bg {
            self.bg_fit
                .selectItemAtIndex(FITS.iter().position(|f| f.0 == b.fit).unwrap_or(0) as NSInteger);
            self.bg_blur.setDoubleValue(b.blur);
            self.bg_dim.setDoubleValue(b.dim);
        }
        self.sync_colours_auto();
        self.sync_schedule();
    }

    /// Colour wells: the picked colour, or the Auto colour (disabled) for the current gradient.
    fn sync_colours_auto(&self) {
        let t = self.theme.borrow().clone();
        let (dark, underlay) = self.preview.dark_and_underlay();
        for (i, f) in COLOURS.iter().enumerate() {
            let row = &self.colours[i];
            let v = (f.get)(&t.overrides);
            row.auto.setState(isize::from(v.is_none()));
            row.well.setEnabled(v.is_some());
            row.well.setColor(&ns_of(v.unwrap_or_else(|| (f.auto)(dark, underlay))));
        }
    }

    fn sync_schedule(&self) {
        let s = self.sched.borrow().clone();
        let mode_index = MODES.iter().position(|m| m.0 == s.mode).unwrap_or(0);
        self.mode.selectItemAtIndex(mode_index as NSInteger);
        let on = s.is_on();
        self.times.setHidden(s.mode != Mode::Times);
        self.editing.setHidden(!on);
        self.sched_status.setHidden(!on);
        self.day.setStringValue(&NSString::from_str(&format_time(s.day_start)));
        self.night.setStringValue(&NSString::from_str(&format_time(s.night_start)));
        let (a, b) = schedule::slot_names(s.mode);
        self.editing_slot.setLabel_forSegment(&NSString::from_str(a), 0);
        self.editing_slot.setLabel_forSegment(&NSString::from_str(b), 1);
        let slot = self.slot.get().unwrap_or(Slot::First);
        self.editing_slot.setSelectedSegment(if slot == Slot::First { 0 } else { 1 });
        self.copy_other.setTitle(&NSString::from_str(&format!(
            "Copy to the {} theme",
            (if slot == Slot::First { b } else { a }).to_lowercase()
        )));
        let now = schedule::local_minutes();
        let mut text = String::new();
        if let Some(active) = s.slot_at(now, self.system_dark()) {
            let name = if active == Slot::First { a } else { b };
            text = format!("Right now the {} theme is in use.", name.to_lowercase());
        }
        if let Some(m) = s.minutes_to_next(now) {
            text.push_str(&format!(" The next switch is at {}.", format_time((now + m) % 1440)));
        }
        self.sched_status.setStringValue(&NSString::from_str(&text));
        self.resize_doc();
    }

    fn system_dark(&self) -> bool {
        self.cx()
            .map(|cx| {
                crate::features::window::look::is_dark(
                    &objc2_app_kit::NSApplication::sharedApplication(cx.mtm).effectiveAppearance(),
                )
            })
            .unwrap_or(false)
    }

    /// The form's scroll content is as tall as its stack.
    fn resize_doc(&self) {
        self.stack.layoutSubtreeIfNeeded();
        let fit = self.stack.fittingSize();
        self.stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(FORM + 2.0 * PAD, fit.height)));
        self.doc.setFrameSize(NSSize::new(FORM + 2.0 * PAD, fit.height));
    }

    // Schedule.

    fn save_schedule(&self) {
        if let Some(cx) = self.cx() {
            schedule::set(&cx.data_dir, self.space, self.sched.borrow().clone());
        }
    }

    fn set_mode(self: &Rc<Self>, mode: Mode) {
        let Some(cx) = self.cx() else { return };
        let now = self.theme.borrow().clone();
        {
            let mut s = self.sched.borrow_mut();
            s.mode = mode;
            if mode != Mode::Off {
                // Both themes start as this one, so a switch always has something to show.
                s.first.get_or_insert_with(|| now.clone());
                s.second.get_or_insert_with(|| now.clone());
            }
        }
        let active = self.sched.borrow().slot_at(schedule::local_minutes(), self.system_dark());
        self.slot.set(active);
        self.save_schedule();
        let _ = cx;
        self.sync_schedule();
    }

    fn set_time(self: &Rc<Self>, day: bool, text: &str) {
        let parsed = parse_time(text);
        {
            let mut s = self.sched.borrow_mut();
            if let Some(m) = parsed {
                if day {
                    s.day_start = m;
                } else {
                    s.night_start = m;
                }
            }
        }
        if parsed.is_none() {
            self.set_status("Times are written as hours and minutes, like 07:30.");
        }
        self.save_schedule();
        self.sync_schedule();
    }

    /// Moves editing to the other theme of the schedule: the current one is kept first.
    fn switch_slot(self: &Rc<Self>, to: Slot) {
        if self.slot.get() == Some(to) || !self.sched.borrow().is_on() {
            return;
        }
        if self.dirty.get() {
            self.commit();
        }
        self.slot.set(Some(to));
        let next = self.sched.borrow().theme(to).cloned();
        if let Some(t) = next {
            *self.theme.borrow_mut() = t;
            self.sync();
            self.apply();
        }
    }

    fn copy_to_other(self: &Rc<Self>) {
        let Some(slot) = self.slot.get() else { return };
        let other = if slot == Slot::First { Slot::Second } else { Slot::First };
        let t = self.theme.borrow().clone();
        self.sched.borrow_mut().set_theme(other, t);
        self.save_schedule();
        let (a, b) = schedule::slot_names(self.sched.borrow().mode);
        self.set_status(&format!("Copied to the {} theme.", (if other == Slot::First { a } else { b }).to_lowercase()));
    }

    // Background.

    fn use_image(self: &Rc<Self>, path: &std::path::Path) {
        use std::io::Read;
        let Some(cx) = self.cx() else { return };
        let mut bytes = Vec::new();
        let read = std::fs::File::open(path)
            .and_then(|f| f.take(onyx_core::theme::package::MAX_TOTAL + 1).read_to_end(&mut bytes));
        if read.is_err() || bytes.len() as u64 > onyx_core::theme::package::MAX_TOTAL {
            self.set_errors("That image can't be read, or it is larger than 10 MB.");
            return;
        }
        match super::background::store(&cx.data_dir, &bytes) {
            Ok(name) => {
                self.set_errors("");
                edit_over(|o| {
                    let old = o.background.take();
                    o.background = Some(Background {
                        image: name,
                        fit: old.as_ref().map_or(Fit::Cover, |b| b.fit),
                        blur: old.as_ref().map_or(0.0, |b| b.blur),
                        dim: old.as_ref().map_or(0.0, |b| b.dim),
                    });
                });
            }
            Err(e) => self.set_errors(&e),
        }
    }

    // Developer.

    fn set_status(&self, text: &str) {
        self.status.setStringValue(&NSString::from_str(text));
        self.resize_doc();
    }

    fn set_errors(&self, text: &str) {
        LAST_ERRORS.with(|e| *e.borrow_mut() = text.to_owned());
        self.errors.setStringValue(&NSString::from_str(text));
        self.errors.setHidden(text.is_empty());
        self.relayout_right();
        if !text.is_empty() {
            // SAFETY: announces the text to VoiceOver; the notification name is a static.
            unsafe {
                objc2_app_kit::NSAccessibilityPostNotification(
                    &self.errors,
                    objc2_app_kit::NSAccessibilityLayoutChangedNotification,
                );
            }
        }
    }

    fn folder(&self) -> Option<std::path::PathBuf> {
        let cx = self.cx()?;
        let theme = self.theme.borrow().clone();
        dev::write_dev_folder(&cx.data_dir, self.space, &self.name, &theme).ok()
    }

    /// The theme the window opened with (what Revert goes back to).
    pub fn original_theme(&self) -> Option<SpaceTheme> {
        self.original.clone()
    }

    pub fn edit_as_text(self: &Rc<Self>) {
        let Some(cx) = self.cx() else { return };
        if self.dirty.get() {
            self.commit();
        }
        let Some(dir) = self.folder() else {
            self.set_errors("Onyx couldn't write the theme file.");
            return;
        };
        self.set_errors("");
        let space = self.space;
        dev::watch(&dir, move || reload_from_file(space));
        let file = dir.join(onyx_core::theme::package::THEME_JSON);
        let opened = dev::open_in_editor(&file);
        let _ = cx;
        self.set_status(&if opened {
            "Editing theme.json. Each valid save applies at once.".to_owned()
        } else {
            format!("Couldn't open an editor. The file is at {}", file.display())
        });
    }

    pub fn reveal(self: &Rc<Self>) {
        let Some(dir) = self.folder() else {
            self.set_errors("Onyx couldn't write the theme file.");
            return;
        };
        let file = dir.join(onyx_core::theme::package::THEME_JSON);
        dev::reveal_in_finder(&file);
        self.set_status("The theme file is selected in Finder.");
    }

    fn export(self: &Rc<Self>, mtm: MainThreadMarker) {
        let Some(cx) = self.cx() else { return };
        let panel = NSSavePanel::savePanel(mtm);
        panel.setNameFieldStringValue(&NSString::from_str(&format!("{}.onyxtheme", self.name)));
        panel.setMessage(Some(&NSString::from_str("Export this theme as an onyxtheme file")));
        let (this, shown) = (self.clone(), panel.clone());
        crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
            let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else { return };
            let theme = this.theme.borrow().clone();
            let pkg = dev::package_of(&cx.data_dir, &this.name, &theme, this.preview.png());
            match onyx_core::theme::package::write_zip(&pkg).and_then(|z| std::fs::write(path.to_string(), z)) {
                Ok(()) => this.set_status("Exported."),
                Err(e) => this.set_errors(&format!("Onyx couldn't export the theme: {e}")),
            }
        });
    }

    fn import(self: &Rc<Self>, mtm: MainThreadMarker) {
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(true);
        panel.setAllowsMultipleSelection(false);
        panel.setMessage(Some(&NSString::from_str("Choose an onyxtheme file or folder, or an older .theme file")));
        let (this, shown) = (self.clone(), panel.clone());
        crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
            let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else { return };
            this.import_path(std::path::Path::new(&path.to_string()));
        });
    }

    /// Applies the theme in `path`, or shows what is wrong with it.
    pub fn import_path(self: &Rc<Self>, path: &std::path::Path) -> bool {
        let Some(cx) = self.cx() else { return false };
        match dev::import_file(&cx.data_dir, path) {
            Ok((_, theme)) => {
                self.set_errors("");
                self.changed(theme, false);
                self.set_status("Imported.");
                true
            }
            Err(p) => {
                self.set_errors(&dev::describe(&p));
                false
            }
        }
    }

    /// Test hook: the controls' view of the current theme, as the self-test reads it.
    /// Test hook: uses a file as the background image, as choosing it in the panel would.
    pub fn use_image_for_test(self: &Rc<Self>, path: &std::path::Path) {
        self.use_image(path);
    }

    pub fn preview_png(&self) -> Option<Vec<u8>> {
        self.preview.png()
    }

    pub fn errors_text(&self) -> String {
        self.errors.stringValue().to_string()
    }

    pub fn warning_text(&self) -> String {
        if self.warning.isHidden() {
            String::new()
        } else {
            self.warning.stringValue().to_string()
        }
    }

    pub fn content_view(&self) -> Option<Retained<NSView>> {
        self.window.contentView()
    }

    /// Sets an override or theme field like a control would (the self-test's driver).
    pub fn set(self: &Rc<Self>, f: impl FnOnce(&SpaceTheme) -> SpaceTheme) {
        let next = f(&self.theme.borrow());
        self.changed(next, false);
    }
}

/// The theme file changed: apply it if it is valid, else show the problems and keep the
/// theme as it was. Never panics.
fn reload_from_file(space: Uuid) {
    let Some(cx) = crate::context::context() else { return };
    match dev::read_dev_folder(&cx.data_dir, space) {
        Ok(theme) => match current().filter(|a| a.space == space) {
            Some(a) => {
                a.set_errors("");
                a.changed(theme, true);
                a.set_status("Applied the latest save.");
            }
            None => {
                LAST_ERRORS.with(|e| e.borrow_mut().clear());
                super::editor::write(space, Some(theme));
                super::apply_current(&cx);
            }
        },
        Err(p) => {
            let text = dev::describe(&p);
            match current().filter(|a| a.space == space) {
                Some(a) => a.set_errors(&text),
                None => LAST_ERRORS.with(|e| *e.borrow_mut() = text),
            }
        }
    }
}

/// Test hook: runs the file reload as the watcher would.
pub(crate) fn test_reload(space: Uuid) {
    reload_from_file(space);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_table_entry_round_trips_through_overrides() {
        let mut o = Overrides::default();
        for f in &COLOURS {
            (f.set)(&mut o, Some(Rgb(1.0, 2.0, 3.0)));
            assert_eq!((f.get)(&o), Some(Rgb(1.0, 2.0, 3.0)), "{}", f.label);
            (f.set)(&mut o, None);
            assert_eq!((f.get)(&o), None);
        }
        for f in &NUMBERS {
            (f.set)(&mut o, Some(f.max));
            assert_eq!((f.get)(&o), Some(f.max), "{}", f.label);
            (f.set)(&mut o, None);
            assert!(o.is_auto());
            assert!((f.min..=f.max).contains(&f.auto));
        }
    }

    #[test]
    fn auto_colours_are_the_tones_the_window_uses_today() {
        let dark = (COLOURS[2].auto)(true, Rgb(0.0, 0.0, 0.0));
        assert_eq!(dark.hex(), "#EAF2F1");
        let light = (COLOURS[2].auto)(false, Rgb(0.0, 0.0, 0.0));
        assert_eq!(light.hex(), "#12292B");
    }
}
