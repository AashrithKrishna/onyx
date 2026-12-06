//! The theme editor: Zen's gradient picker as a popover. The wheel with its scheme and dot
//! buttons, presets in pages of nine, harmony and dark style, opacity and the texture knob,
//! a custom colour, your own presets, and `.theme` import and export.
//!
//! Every change paints the window at once; it is written to the space (one undo step) after
//! 500 ms without changes and when the popover closes. Esc puts back the theme it opened with.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSColor, NSColorWell, NSColorWellStyle,
    NSControlSize, NSLayoutAttribute, NSMenu, NSMenuItem, NSOpenPanel,
    NSPopUpButton, NSPopover, NSPopoverBehavior, NSPopoverDelegate, NSSavePanel,
    NSSegmentSwitchTracking, NSSegmentedControl, NSSlider, NSStackView, NSStackViewGravity,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{
    NSArray, NSEdgeInsets, NSInteger, NSPoint, NSRect, NSRectEdge, NSSize, NSString,
};
use onyx_core::theme::gradient::{MAX_OPACITY, MIN_OPACITY};
use onyx_core::theme::presets::PRESETS;
use onyx_core::theme::{DarkStyle, Rgb, Scheme, SpaceTheme};
use uuid::Uuid;

use super::model::{self, HARMONIES, TEXTURES, harmony_label, texture_label};
use super::store::{self, Saved};
use super::views::{Knob, Wheel};
use crate::context::AppContext;
use crate::features::window::look::rgba_image;

const WIDTH: f64 = 364.0;
const PAD: f64 = 10.0;
const PER_PAGE: usize = 9;
const SWATCH: f64 = 26.0;
const COMMIT_AFTER: Duration = Duration::from_millis(500);
const DARK_STYLES: [(DarkStyle, &str, &str); 3] = [
    (DarkStyle::Default, "default", "Default"),
    (DarkStyle::Night, "night", "Night"),
    (DarkStyle::Colorful, "colorful", "Colourful"),
];

pub fn dark_style_of(key: &str) -> DarkStyle {
    DARK_STYLES
        .iter()
        .find(|(_, k, _)| *k == key)
        .map_or(DarkStyle::Default, |(s, _, _)| *s)
}

/// Lays groups out so each starts on a new page of `per` slots; `None` pads short pages.
fn paged<T: Copy>(groups: &[Vec<T>], per: usize) -> Vec<Option<T>> {
    let mut out = Vec::new();
    for g in groups.iter().filter(|g| !g.is_empty()) {
        out.extend(g.iter().copied().map(Some));
        while out.len() % per != 0 {
            out.push(None);
        }
    }
    out
}

/// One swatch in the preset pages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Entry {
    Builtin(usize),
    /// A preset with its analogous companions (Zen's three-colour pages).
    Trio(usize),
    /// Grey `i` of Zen's black-and-white page.
    Grey(usize),
    Mine(usize),
}

pub struct Editor {
    pub space: Uuid,
    /// The space's stored theme when the editor opened; Esc puts it back.
    original: Option<SpaceTheme>,
    pub theme: RefCell<SpaceTheme>,
    dirty: Cell<bool>,
    reverted: Cell<bool>,
    generation: Cell<u64>,
    page: Cell<usize>,
    /// The presets offered as trios (computed once).
    trios: Vec<usize>,
    saved: RefCell<Saved>,
    popover: Retained<NSPopover>,
    wheel: Retained<Wheel>,
    knob: Retained<Knob>,
    scheme: Retained<NSSegmentedControl>,
    add: Retained<NSButton>,
    remove: Retained<NSButton>,
    hint: Retained<NSTextField>,
    /// The theme's custom colours (off the wheel, as in Zen); clicking one removes it.
    customs: Retained<NSStackView>,
    harmony: Retained<NSPopUpButton>,
    opacity: Retained<NSSlider>,
    texture: Retained<NSSegmentedControl>,
    swatches: Retained<NSStackView>,
    left: Retained<NSButton>,
    right: Retained<NSButton>,
    well: Retained<NSColorWell>,
    warning: Retained<NSTextField>,
    _target: Retained<Target>,
}

thread_local! {
    static EDITOR: RefCell<Option<Rc<Editor>>> = const { RefCell::new(None) };
}

/// The open editor, if any.
/// Self-test hook: drives the open editor's wheel (see `Wheel::test_mouse`).
pub(crate) fn test_wheel(from: onyx_core::theme::Point, to: onyx_core::theme::Point) -> bool {
    current().is_some_and(|e| e.wheel.test_mouse(from, to))
}

/// Self-test hook: the open editor's content view, so a test can find its controls by label.
pub(crate) fn content_view() -> Option<Retained<NSView>> {
    current().and_then(|e| e.popover.contentViewController().map(|c| c.view()))
}

pub fn current() -> Option<Rc<Editor>> {
    EDITOR.with(|e| e.borrow().clone())
}

define_class!(
    /// Receives the editor's control actions and the popover's close.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeEditorTarget"]
    pub struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSPopoverDelegate for Target {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, n: &objc2_foundation::NSNotification) {
            // A popover closed by `show` reports its close late (the close animates): only
            // the popover of the open editor may finish it, or the new editor is orphaned
            // and every control goes dead.
            finish_if(n.object().as_deref());
        }
    }

    impl Target {
        #[unsafe(method(schemeChanged:))]
        fn scheme_changed(&self, sender: &NSSegmentedControl) {
            let scheme = [Scheme::Auto, Scheme::Light, Scheme::Dark]
                [sender.selectedSegment().clamp(0, 2) as usize];
            edit(|t| SpaceTheme { scheme, ..t.clone() });
        }

        #[unsafe(method(addDot:))]
        fn add_dot(&self, _sender: Option<&AnyObject>) {
            edit(model::add_dot);
        }

        #[unsafe(method(removeDot:))]
        fn remove_dot(&self, _sender: Option<&AnyObject>) {
            edit(|t| model::remove_dot(t, t.dots.len().saturating_sub(1)));
        }

        #[unsafe(method(harmonyChanged:))]
        fn harmony_changed(&self, sender: &NSPopUpButton) {
            let i = sender.indexOfSelectedItem().clamp(0, 5) as usize;
            edit(|t| model::set_harmony(t, HARMONIES[i]));
        }

        #[unsafe(method(darkStyleChanged:))]
        fn dark_style_changed(&self, sender: &NSPopUpButton) {
            let i = sender.indexOfSelectedItem().clamp(0, 2) as usize;
            super::set_dark_style(DARK_STYLES[i].1);
        }

        #[unsafe(method(opacityChanged:))]
        fn opacity_changed(&self, sender: &NSSlider) {
            let v = sender.doubleValue();
            edit(|t| model::set_opacity(t, v));
        }

        #[unsafe(method(textureChanged:))]
        fn texture_changed(&self, sender: &NSSegmentedControl) {
            let i = sender.selectedSegment().clamp(0, 4) as usize;
            edit(|t| model::set_texture(t, TEXTURES[i]));
        }

        #[unsafe(method(presetClicked:))]
        fn preset_clicked(&self, sender: &NSButton) {
            let Some(e) = current() else { return };
            let entry = e.entries().get(sender.tag() as usize).copied().flatten();
            match entry {
                Some(Entry::Builtin(i)) => edit(|t| model::apply_preset(t, &PRESETS[i])),
                Some(Entry::Trio(i)) => edit(|t| model::apply_trio(t, &PRESETS[i])),
                Some(Entry::Grey(i)) => edit(|t| model::apply_grey(t, i)),
                Some(Entry::Mine(i)) => {
                    let mine = e.saved.borrow().presets.get(i).map(|p| p.theme.clone());
                    if let Some(theme) = mine {
                        edit(|_| theme.clone());
                    }
                }
                None => {}
            }
        }

        #[unsafe(method(deletePreset:))]
        fn delete_preset(&self, sender: &NSMenuItem) {
            let Some(e) = current() else { return };
            let i = sender.tag() as usize;
            let mut saved = e.saved.borrow_mut();
            if i < saved.presets.len() {
                saved.presets.remove(i);
                save(&saved);
            }
            drop(saved);
            e.show_page();
        }

        #[unsafe(method(pageLeft:))]
        fn page_left(&self, _sender: Option<&AnyObject>) {
            if let Some(e) = current() {
                e.page.set(e.page.get().saturating_sub(1));
                e.show_page();
            }
        }

        #[unsafe(method(pageRight:))]
        fn page_right(&self, _sender: Option<&AnyObject>) {
            if let Some(e) = current() {
                e.page.set((e.page.get() + 1).min(e.pages() - 1));
                e.show_page();
            }
        }

        #[unsafe(method(addCustom:))]
        fn add_custom(&self, _sender: Option<&AnyObject>) {
            let Some(e) = current() else { return };
            let Some(c) = e.well.color().colorUsingColorSpace(
                &objc2_app_kit::NSColorSpace::sRGBColorSpace(),
            ) else {
                return;
            };
            let rgb = Rgb(
                c.redComponent() * 255.0,
                c.greenComponent() * 255.0,
                c.blueComponent() * 255.0,
            );
            edit(|t| model::add_custom(t, rgb));
        }

        #[unsafe(method(removeCustom:))]
        fn remove_custom(&self, sender: &NSButton) {
            let i = usize::try_from(sender.tag()).unwrap_or(usize::MAX);
            edit(|t| model::remove_dot(t, i));
        }

        #[unsafe(method(savePreset:))]
        fn save_preset(&self, _sender: Option<&AnyObject>) {
            let Some(e) = current() else { return };
            let theme = e.theme.borrow().clone();
            e.saved.borrow_mut().add(theme);
            save(&e.saved.borrow());
            e.page.set(e.pages() - 1);
            e.show_page();
        }

        #[unsafe(method(exportTheme:))]
        fn export_theme(&self, _sender: Option<&AnyObject>) {
            let Some(e) = current() else { return };
            let (space, theme) = (e.space, e.theme.borrow().clone());
            e.popover.close();
            export(self.mtm(), space, theme);
        }

        #[unsafe(method(moreOptions:))]
        fn more_options(&self, _sender: Option<&AnyObject>) {
            let Some(e) = current() else { return };
            let space = e.space;
            // The popover writes its theme as it closes; the window opens on that. Finishing
            // here too makes it certain even when the close notification is late.
            e.popover.close();
            finish();
            if let Some(cx) = crate::context::context() {
                super::advanced::show(&cx, space);
            }
        }

        #[unsafe(method(importTheme:))]
        fn import_theme(&self, _sender: Option<&AnyObject>) {
            let Some(e) = current() else { return };
            let space = e.space;
            e.popover.close();
            import(self.mtm(), space);
        }
    }
);

define_class!(
    /// The popover's content; Esc (`cancelOperation:`) reverts.
    // SAFETY: NSStackView may be subclassed; no ivars.
    #[unsafe(super(NSStackView, NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemeEditorView"]
    struct EditorView;

    impl EditorView {
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if let Some(e) = current() {
                e.reverted.set(true);
                e.popover.close();
            }
        }
    }
);

fn save(saved: &Saved) {
    if let Some(cx) = crate::context::context()
        && let Err(err) = saved.save(&cx.data_dir)
    {
        eprintln!("onyx: couldn't save theme presets: {err}");
    }
}

/// Applies `f` to the editor's theme, then syncs the controls, paints and schedules the write.
fn edit(f: impl FnOnce(&SpaceTheme) -> SpaceTheme) {
    let Some(e) = current() else { return };
    let next = f(&e.theme.borrow());
    e.changed(next);
}

fn label(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    l
}

fn symbol_button(
    mtm: MainThreadMarker,
    symbol: &str,
    a11y: &str,
    target: &Target,
    action: objc2::runtime::Sel,
) -> Retained<NSButton> {
    let image = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&NSString::from_str(a11y)),
    )
    .expect("SF Symbol exists");
    // SAFETY: `Target` implements `action` and lives as long as the editor.
    let b = unsafe {
        NSButton::buttonWithImage_target_action(&image, Some(target as &AnyObject), Some(action), mtm)
    };
    b.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    b.setToolTip(Some(&NSString::from_str(a11y)));
    b
}

fn text_button(
    mtm: MainThreadMarker,
    title: &str,
    target: &Target,
    action: objc2::runtime::Sel,
) -> Retained<NSButton> {
    // SAFETY: as for `symbol_button`.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(title),
            Some(target as &AnyObject),
            Some(action),
            mtm,
        )
    };
    b.setControlSize(NSControlSize::Small);
    b
}

fn popup(
    mtm: MainThreadMarker,
    titles: &[&str],
    a11y: &str,
    target: &Target,
    action: objc2::runtime::Sel,
) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for t in titles {
        p.addItemWithTitle(&NSString::from_str(t));
    }
    if let Some(menu) = p.menu() {
        menu.setAutoenablesItems(false);
    }
    p.setControlSize(NSControlSize::Small);
    p.setAccessibilityLabel(Some(&NSString::from_str(a11y)));
    // SAFETY: as for `symbol_button`.
    unsafe {
        p.setTarget(Some(target as &AnyObject));
        p.setAction(Some(action));
    }
    p
}

fn row(mtm: MainThreadMarker, views: &[&NSView], spacing: f64) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setSpacing(spacing);
    r.setAlignment(NSLayoutAttribute::CenterY);
    for v in views {
        r.addView_inGravity(v, NSStackViewGravity::Leading);
    }
    r
}

/// A swatch: the dots' colours blended along the diagonal, in a circle. 2x pixels.
pub fn swatch_pixels(colours: &[Rgb], px: u32) -> Vec<u8> {
    let n = f64::from(px);
    let mut out = Vec::with_capacity((px * px * 4) as usize);
    for y in 0..px {
        for x in 0..px {
            let (fx, fy) = ((f64::from(x) + 0.5) / n, (f64::from(y) + 0.5) / n);
            let a = ((0.5 - (fx - 0.5).hypot(fy - 0.5)) * n).clamp(0.0, 1.0);
            let c = match colours {
                [] => Rgb(128.0, 128.0, 128.0),
                [one] => *one,
                many => {
                    let t = (fx + fy) / 2.0 * (many.len() - 1) as f64;
                    let i = (t.floor() as usize).min(many.len() - 2);
                    let f = t - i as f64;
                    let (p, q) = (many[i], many[i + 1]);
                    Rgb(
                        p.0 + (q.0 - p.0) * f,
                        p.1 + (q.1 - p.1) * f,
                        p.2 + (q.2 - p.2) * f,
                    )
                }
            };
            let pm = |v: f64| (v * a).round().clamp(0.0, 255.0) as u8;
            out.extend([pm(c.0), pm(c.1), pm(c.2), (a * 255.0).round() as u8]);
        }
    }
    out
}

/// Opens the editor for `space`, pointing at `anchor` (or the sidebar's bottom edge).
pub fn show(cx: &AppContext, space: Uuid, anchor: Option<(&NSView, NSRect)>) {
    // The old editor ends now, so its late `popoverDidClose:` finds nothing of its own to end.
    let old = current();
    finish();
    if let Some(e) = old {
        e.popover.close();
    }
    let mtm = cx.mtm;
    let Some(record) = cx.controller.borrow().tree().space(space).cloned() else {
        return;
    };
    let theme = onyx_browser::tint::space_theme(&record);
    let target: Retained<Target> =
        // SAFETY: NSObject's `init`.
        unsafe { msg_send![Target::alloc(mtm), init] };

    let wheel = Wheel::new(mtm, WIDTH - 2.0 * PAD);
    let scheme_images: Vec<_> = [
        ("circle.lefthalf.filled", "Automatic light or dark"),
        ("sun.max", "Light"),
        ("moon", "Dark"),
    ]
    .iter()
    .map(|(s, l)| {
        objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(s),
            Some(&NSString::from_str(l)),
        )
        .expect("SF Symbol exists")
    })
    .collect();
    // SAFETY: `Target` implements `schemeChanged:` and lives as long as the editor.
    let scheme = unsafe {
        NSSegmentedControl::segmentedControlWithImages_trackingMode_target_action(
            &NSArray::from_retained_slice(&scheme_images),
            NSSegmentSwitchTracking::SelectOne,
            Some(&*target as &AnyObject),
            Some(sel!(schemeChanged:)),
            mtm,
        )
    };
    scheme.setControlSize(NSControlSize::Small);
    scheme.setAccessibilityLabel(Some(&NSString::from_str("Light or dark")));
    for (i, tip) in ["Automatic", "Light", "Dark"].iter().enumerate() {
        scheme.setToolTip_forSegment(Some(&NSString::from_str(tip)), i as NSInteger);
    }
    let add = symbol_button(mtm, "plus", "Add colour", &target, sel!(addDot:));
    let remove = symbol_button(mtm, "minus", "Remove colour", &target, sel!(removeDot:));
    let hint = label("Click to add a colour", mtm);
    // Zen's overlay: scheme top left, colour actions bottom left, the hint in the middle.
    let side = WIDTH - 2.0 * PAD;
    let put = |v: &NSView, x: f64, y: f64| {
        let size = v.fittingSize();
        v.setFrame(NSRect::new(NSPoint::new(x, y), size));
        wheel.addSubview(v);
    };
    put(&scheme, 8.0, 8.0);
    let actions = row(mtm, &[&add, &remove], 2.0);
    put(&actions, 8.0, side - 30.0);
    let hs = hint.fittingSize();
    put(&hint, (side - hs.width) / 2.0, (side - hs.height) / 2.0);

    // Presets in pages of nine, with arrows.
    let left = symbol_button(mtm, "chevron.left", "Previous presets", &target, sel!(pageLeft:));
    let right = symbol_button(mtm, "chevron.right", "Next presets", &target, sel!(pageRight:));
    for b in [&left, &right] {
        b.setBordered(false);
    }
    let swatches = NSStackView::new(mtm);
    swatches.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    swatches.setSpacing(6.0);
    swatches.setDistribution(objc2_app_kit::NSStackViewDistribution::EqualSpacing);
    swatches
        .widthAnchor()
        .constraintEqualToConstant(side - 52.0)
        .setActive(true);
    swatches.setAccessibilityLabel(Some(&NSString::from_str("Presets")));
    let presets = row(mtm, &[&left, &swatches, &right], 4.0);

    let names: Vec<&str> = HARMONIES.iter().map(|h| harmony_label(*h)).collect();
    let harmony = popup(mtm, &names, "Harmony", &target, sel!(harmonyChanged:));
    let dark_names: Vec<&str> = DARK_STYLES.iter().map(|d| d.2).collect();
    let dark = popup(mtm, &dark_names, "Dark style", &target, sel!(darkStyleChanged:));
    let style = cx
        .settings
        .borrow()
        .get(&super::keys().dark_style);
    dark.selectItemAtIndex(
        DARK_STYLES
            .iter()
            .position(|d| d.1 == style)
            .unwrap_or(0) as NSInteger,
    );
    for (p, w) in [(&harmony, 128.0), (&dark, 96.0)] {
        p.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    let choices = row(
        mtm,
        &[&label("Harmony", mtm), &harmony, &label("Dark style", mtm), &dark],
        6.0,
    );

    // SAFETY: `Target` implements `opacityChanged:` and lives as long as the editor.
    let opacity = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(
            theme.opacity,
            MIN_OPACITY,
            MAX_OPACITY,
            Some(&*target as &AnyObject),
            Some(sel!(opacityChanged:)),
            mtm,
        )
    };
    opacity.setContinuous(true);
    opacity.setAccessibilityLabel(Some(&NSString::from_str("Opacity")));
    opacity
        .widthAnchor()
        .constraintEqualToConstant(side - 72.0)
        .setActive(true);
    let opacity_box = NSStackView::new(mtm);
    opacity_box.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    opacity_box.setAlignment(NSLayoutAttribute::Leading);
    opacity_box.setSpacing(2.0);
    opacity_box.addView_inGravity(&label("Opacity", mtm), NSStackViewGravity::Top);
    opacity_box.addView_inGravity(&opacity, NSStackViewGravity::Top);
    let knob = Knob::new(mtm, 56.0);
    let sliders = row(mtm, &[&opacity_box, &knob], 12.0);

    let texture_labels: Vec<_> = TEXTURES
        .iter()
        .map(|t| NSString::from_str(texture_label(*t)))
        .collect();
    // SAFETY: `Target` implements `textureChanged:` and lives as long as the editor.
    let texture = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&texture_labels),
            NSSegmentSwitchTracking::SelectOne,
            Some(&*target as &AnyObject),
            Some(sel!(textureChanged:)),
            mtm,
        )
    };
    texture.setControlSize(NSControlSize::Small);
    texture.setAccessibilityLabel(Some(&NSString::from_str("Texture")));

    let well = NSColorWell::colorWellWithStyle(NSColorWellStyle::Minimal, mtm);
    well.setAccessibilityLabel(Some(&NSString::from_str("Custom colour")));
    well.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(0.16, 0.59, 0.55, 1.0));
    for (anchor, v) in [(well.widthAnchor(), 44.0), (well.heightAnchor(), 22.0)] {
        anchor.constraintEqualToConstant(v).setActive(true);
    }
    let add_custom = text_button(mtm, "Add custom colour", &target, sel!(addCustom:));
    let customs = NSStackView::new(mtm);
    customs.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    customs.setSpacing(6.0);
    customs.setAccessibilityLabel(Some(&NSString::from_str("Custom colours")));
    let custom = row(mtm, &[&well, &add_custom, &customs], 8.0);

    let save_preset = text_button(mtm, "Save as preset", &target, sel!(savePreset:));
    let import = text_button(mtm, "Load theme…", &target, sel!(importTheme:));
    let export = text_button(mtm, "Save theme…", &target, sel!(exportTheme:));
    let more = text_button(mtm, "More options…", &target, sel!(moreOptions:));
    more.setAccessibilityLabel(Some(&NSString::from_str("More options: open the full theme editor")));
    let files = row(mtm, &[&save_preset, &import, &export], 6.0);
    let more_row = row(mtm, &[&more], 6.0);

    let warning = NSTextField::wrappingLabelWithString(
        &NSString::from_str(
            "Text may be hard to read on this gradient, so Onyx adds a backdrop behind it.",
        ),
        mtm,
    );
    warning.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    warning.setTextColor(Some(&NSColor::secondaryLabelColor()));
    warning.setPreferredMaxLayoutWidth(side);
    warning.setHidden(true);

    // SAFETY: NSStackView's `init`.
    let content: Retained<EditorView> = unsafe { msg_send![EditorView::alloc(mtm), init] };
    content.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    content.setAlignment(NSLayoutAttribute::Leading);
    content.setSpacing(PAD);
    content.setEdgeInsets(NSEdgeInsets {
        top: PAD,
        left: PAD,
        bottom: PAD + 2.0,
        right: PAD,
    });
    for v in [
        &*wheel as &NSView,
        &presets,
        &choices,
        &sliders,
        &texture,
        &custom,
        &files,
        &more_row,
        &warning,
    ] {
        content.addView_inGravity(v, NSStackViewGravity::Top);
    }
    content.setCustomSpacing_afterView(14.0, &sliders);
    content
        .widthAnchor()
        .constraintEqualToConstant(WIDTH)
        .setActive(true);
    let vc = NSViewController::new(mtm);
    vc.setView(&content);

    let popover = NSPopover::new(mtm);
    popover.setBehavior(NSPopoverBehavior::Transient);
    popover.setAnimates(true);
    popover.setContentViewController(Some(&vc));
    popover.setDelegate(Some(ProtocolObject::from_ref(&*target)));

    let editor = Rc::new(Editor {
        space,
        original: record.theme.clone(),
        theme: RefCell::new(theme.clone()),
        dirty: Cell::new(false),
        reverted: Cell::new(false),
        generation: Cell::new(0),
        page: Cell::new(0),
        trios: model::trio_presets(),
        saved: RefCell::new(Saved::load(&cx.data_dir)),
        popover,
        wheel,
        knob,
        scheme,
        add,
        remove,
        hint,
        customs,
        harmony,
        opacity,
        texture,
        swatches,
        left,
        right,
        well,
        warning,
        _target: target,
    });
    editor.wheel.set_on_change(Box::new(|t| edit(|_| t.clone())));
    editor.knob.set_on_change(Box::new(|t| edit(|_| t.clone())));
    EDITOR.with(|e| *e.borrow_mut() = Some(editor.clone()));
    editor.sync();
    editor.show_page();
    super::apply_current(cx);
    super::set_warning(super::scrim_needed());

    let browser = crate::features::window::browser();
    let fallback = browser.as_ref().map(|b| b.sidebar.view());
    let (view, rect) = match (anchor, &fallback) {
        (Some((v, r)), _) => (v, r),
        (None, Some(v)) => {
            let b = v.bounds();
            (&**v, NSRect::new(NSPoint::new(b.size.width - 1.0, 0.0), NSSize::new(1.0, b.size.height)))
        }
        (None, None) => return,
    };
    editor
        .popover
        .showRelativeToRect_ofView_preferredEdge(rect, view, NSRectEdge::MaxX);
    if let Some(w) = editor.wheel.window() {
        w.makeFirstResponder(Some(&*editor.wheel));
    }
}

/// `finish` when `closed` is the open editor's popover (anything else is a stale close).
fn finish_if(closed: Option<&objc2::runtime::AnyObject>) {
    let mine = current().is_some_and(|e| {
        closed.is_some_and(|c| std::ptr::eq(&*e.popover as *const NSPopover as *const u8, c as *const _ as *const u8))
    });
    if mine {
        finish();
    }
}

/// The popover closed: write the final theme (or put the original back after Esc).
fn finish() {
    let Some(e) = EDITOR.with(|x| x.borrow_mut().take()) else {
        return;
    };
    e.generation.set(e.generation.get() + 1);
    if e.dirty.get() {
        let final_theme = if e.reverted.get() {
            e.original.clone()
        } else {
            Some(e.theme.borrow().clone())
        };
        write(e.space, final_theme);
    }
    if let Some(cx) = crate::context::context() {
        super::apply_current(&cx);
    }
}

/// Stores `theme` on `space` unless it is already there (one undo step).
pub(crate) fn write(space: Uuid, theme: Option<SpaceTheme>) {
    let Some(cx) = crate::context::context() else {
        return;
    };
    let stored = cx
        .controller
        .borrow()
        .tree()
        .space(space)
        .map(|s| s.theme.clone());
    if stored.is_some_and(|s| s != theme)
        && let Err(err) = cx
            .controller
            .borrow_mut()
            .set_space_theme(space, theme.clone())
    {
        eprintln!("onyx: couldn't save the space's theme: {err}");
    }
    // A scheduled space keeps this edit in the theme that is in force.
    if let Some(t) = &theme {
        super::schedule::note_edit(&cx, space, t);
    }
    // An image nothing names any more goes (a minute's grace for one just chosen).
    super::prune_images(&cx, std::time::Duration::from_secs(60));
}

impl Editor {
    /// The theme the popover opened with.
    pub fn original_theme(&self) -> Option<SpaceTheme> {
        self.original.clone()
    }

    fn changed(self: &Rc<Self>, next: SpaceTheme) {
        if *self.theme.borrow() == next {
            return;
        }
        *self.theme.borrow_mut() = next;
        self.dirty.set(true);
        self.sync();
        if let Some(cx) = crate::context::context() {
            super::apply_current(&cx);
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let when = DispatchTime::try_from(COMMIT_AFTER).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(e) = current()
                && e.generation.get() == generation
            {
                write(e.space, Some(e.theme.borrow().clone()));
            }
        });
    }

    /// Puts every control in step with the theme.
    /// One swatch per custom colour, each a button that removes it.
    fn show_customs(&self, t: &SpaceTheme) {
        let mtm = self.wheel.mtm();
        for v in self.customs.arrangedSubviews().iter() {
            v.removeFromSuperview();
        }
        let target: &Target = &self._target;
        for (i, d) in t.dots.iter().enumerate().filter(|(_, d)| d.custom) {
            let px = 36;
            let Some(image) = rgba_image(px, px, &swatch_pixels(&[d.rgb], px)) else {
                continue;
            };
            image.setSize(NSSize::new(18.0, 18.0));
            // SAFETY: `Target` implements `removeCustom:` and lives as long as the editor.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(
                    &image,
                    Some(target as &AnyObject),
                    Some(sel!(removeCustom:)),
                    mtm,
                )
            };
            b.setBordered(false);
            b.setTag(i as NSInteger);
            let hex = d.rgb.hex();
            b.setToolTip(Some(&NSString::from_str(&format!("Remove custom colour {hex}"))));
            b.setAccessibilityLabel(Some(&NSString::from_str(&format!(
                "Remove custom colour {hex}"
            ))));
            for (a, v) in [(b.widthAnchor(), 18.0), (b.heightAnchor(), 18.0)] {
                a.constraintEqualToConstant(v).setActive(true);
            }
            self.customs.addArrangedSubview(&b);
        }
    }

    fn sync(&self) {
        let t = self.theme.borrow().clone();
        self.wheel.set_theme(&t);
        self.knob.set_theme(&t);
        let scheme = match t.scheme {
            Scheme::Auto => 0,
            Scheme::Light => 1,
            Scheme::Dark => 2,
        };
        self.scheme.setSelectedSegment(scheme);
        let n = t.dots.len();
        self.add.setEnabled(n > 0 && n < 3 && !t.dots.iter().any(|d| d.custom));
        self.remove.setEnabled(n > 0);
        // Zen's hint shows while the wheel has no colour of its own (custom colours are listed
        // under it instead).
        self.hint.setHidden(t.dots.iter().any(|d| !d.custom));
        self.show_customs(&t);
        let enabled = model::enabled_harmonies(&t);
        for (i, h) in HARMONIES.iter().enumerate() {
            if let Some(item) = self.harmony.itemAtIndex(i as NSInteger) {
                item.setEnabled(enabled.contains(h));
            }
        }
        let at = HARMONIES.iter().position(|h| *h == t.harmony).unwrap_or(5);
        self.harmony.selectItemAtIndex(at as NSInteger);
        self.harmony.setEnabled(n > 1);
        self.opacity.setDoubleValue(t.opacity);
        let tex = TEXTURES.iter().position(|x| *x == t.texture_kind).unwrap_or(0);
        self.texture.setSelectedSegment(tex as NSInteger);
    }

    /// The swatch slots, page by page: single presets, three-colour presets, greys, then your
    /// own, each kind starting on a fresh page of nine as in Zen (`None` pads a short page).
    fn entries(&self) -> Vec<Option<Entry>> {
        paged(
            &[
                (0..PRESETS.len()).map(Entry::Builtin).collect(),
                self.trios.iter().copied().map(Entry::Trio).collect(),
                (0..model::GREYS.len()).map(Entry::Grey).collect(),
                (0..self.saved.borrow().presets.len()).map(Entry::Mine).collect(),
            ],
            PER_PAGE,
        )
    }

    fn pages(&self) -> usize {
        self.entries().len().div_ceil(PER_PAGE).max(1)
    }

    fn show_page(&self) {
        let mtm = self.wheel.mtm();
        let page = self.page.get().min(self.pages() - 1);
        self.page.set(page);
        for v in self.swatches.arrangedSubviews().iter() {
            v.removeFromSuperview();
        }
        let entries = self.entries();
        let saved = self.saved.borrow();
        for (i, entry) in entries.iter().enumerate().skip(page * PER_PAGE).take(PER_PAGE) {
            let Some(entry) = entry else { continue };
            let (colours, name): (Vec<Rgb>, String) = match *entry {
                Entry::Builtin(p) => {
                    let c = PRESETS[p].rgb.map(f64::from);
                    let rgb = Rgb(c[0], c[1], c[2]);
                    let (h, ..) = onyx_core::theme::color::rgb_to_hsl(rgb);
                    (vec![rgb], format!("Preset, {}", model::hue_name(h)))
                }
                Entry::Trio(p) => {
                    let t = model::apply_trio(&model::blank(), &PRESETS[p]);
                    let (h, ..) = onyx_core::theme::color::rgb_to_hsl(t.dots[0].rgb);
                    (
                        t.dots.iter().map(|d| d.rgb).collect(),
                        format!("Three-colour preset, {}", model::hue_name(h)),
                    )
                }
                Entry::Grey(g) => {
                    let v = f64::from(model::GREYS[g]);
                    (vec![Rgb(v, v, v)], format!("Grey preset {}", g + 1))
                }
                Entry::Mine(m) => (
                    saved.presets[m].theme.dots.iter().map(|d| d.rgb).collect(),
                    saved.presets[m].name.clone(),
                ),
            };
            let px = (SWATCH * 2.0) as u32;
            let Some(image) = rgba_image(px, px, &swatch_pixels(&colours, px)) else {
                continue;
            };
            image.setSize(NSSize::new(SWATCH, SWATCH));
            // SAFETY: `Target` implements `presetClicked:` and lives as long as the editor.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(
                    &image,
                    Some(&*self._target as &AnyObject),
                    Some(sel!(presetClicked:)),
                    mtm,
                )
            };
            b.setBordered(false);
            b.setTag(i as NSInteger);
            b.setAccessibilityLabel(Some(&NSString::from_str(&name)));
            b.setToolTip(Some(&NSString::from_str(&name)));
            if let Entry::Mine(m) = *entry {
                let menu = NSMenu::new(mtm);
                // SAFETY: `Target` implements `deletePreset:`.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str("Delete preset"),
                        Some(sel!(deletePreset:)),
                        &NSString::from_str(""),
                    )
                };
                item.setTag(m as NSInteger);
                // SAFETY: the target outlives the menu (both live as long as the editor).
                unsafe { item.setTarget(Some(&*self._target as &AnyObject)) };
                menu.addItem(&item);
                // SAFETY: the button keeps its menu.
                unsafe { b.setMenu(Some(&menu)) };
            }
            for anchor in [b.widthAnchor(), b.heightAnchor()] {
                anchor.constraintEqualToConstant(SWATCH).setActive(true);
            }
            self.swatches
                .addView_inGravity(&b, NSStackViewGravity::Leading);
        }
        self.left.setEnabled(page > 0);
        self.right.setEnabled(page + 1 < self.pages());
    }

    pub fn set_warning(&self, on: bool) {
        self.warning.setHidden(!on);
    }

    pub fn close(&self) {
        self.popover.close();
        // A popover that was never shown, or closes without a notice, would leave this editor
        // registered: end it now (the notice then finds nothing to end).
        if current().is_some_and(|e| std::ptr::eq(&*e, self)) {
            finish();
        }
    }
}

fn alert(mtm: MainThreadMarker, text: &str) {
    crate::features::window::sheet::notice(mtm, text, None);
}

fn export(mtm: MainThreadMarker, space: Uuid, theme: SpaceTheme) {
    let name = crate::context::context()
        .and_then(|cx| cx.controller.borrow().tree().space(space).map(|s| s.name.clone()))
        .unwrap_or_else(|| "Space".into());
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(&format!("{name}.theme")));
    panel.setMessage(Some(&NSString::from_str("Save this space's theme as a file")));
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else {
            return;
        };
        let bytes = store::theme_file(&name, theme).to_bytes();
        if let Err(err) = std::fs::write(path.to_string(), bytes) {
            eprintln!("onyx: couldn't save the theme: {err}");
            alert(mtm, "Onyx couldn't save the theme there.");
        }
    });
}

fn import(mtm: MainThreadMarker, space: Uuid) {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str("Choose a .theme file or an .onyxtheme file")));
    panel.setCanChooseDirectories(true);
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, mtm, move |chosen| {
        let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() else {
            return;
        };
        load_into(mtm, space, std::path::Path::new(&path.to_string()));
    });
}

/// Reads a theme file (`.onyxtheme` folder or zip, or an older `.theme`) onto `space`; an
/// alert says why when it can't.
pub fn load_into(mtm: MainThreadMarker, space: Uuid, path: &std::path::Path) {
    let Some(cx) = crate::context::context() else { return };
    match super::dev::import_file(&cx.data_dir, path) {
        Ok((_, theme)) => write(space, Some(theme)),
        Err(problems) => alert(mtm, &super::dev::describe(&problems)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatch_is_a_circle_blending_the_dots() {
        let px = swatch_pixels(&[Rgb(0.0, 0.0, 0.0), Rgb(255.0, 255.0, 255.0)], 52);
        assert_eq!(px[3], 0, "corner is clear");
        let mid = ((26 * 52 + 26) * 4) as usize;
        assert_eq!(px[mid + 3], 255);
        assert!((100..160).contains(&px[mid]), "middle is half way: {}", px[mid]);
    }

    #[test]
    fn each_preset_kind_starts_its_own_page() {
        let p = paged(&[vec![1; 16], vec![2; 10], vec![], vec![3; 9]], 9);
        assert_eq!(p.len(), 18 + 18 + 9);
        assert_eq!(p[16], None);
        assert_eq!(p[18], Some(2));
        assert_eq!(p[28], None);
        assert_eq!(p[36], Some(3));
    }

    #[test]
    fn dark_style_keys_round_trip() {
        for (style, key, _) in DARK_STYLES {
            assert_eq!(dark_style_of(key), style);
        }
        assert_eq!(dark_style_of("nonsense"), DarkStyle::Default);
    }
}
