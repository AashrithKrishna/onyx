//! The Customize panel: the things people change by eye, in one popover. Accent and theme, tab
//! density, tab expansion, the sidebar's side, width and layout, the full address, and which
//! toolbar buttons show and in what order. Opened from its toolbar button (which can be hidden),
//! View > Customize…, or the command bar. Each control writes the same setting Settings edits.

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSColor, NSImage, NSLayoutAttribute, NSPopUpButton,
    NSPopover, NSPopoverBehavior, NSSegmentedControl, NSSegmentSwitchTracking, NSSlider,
    NSStackView, NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
use onyx_core::fonts::{Text, Weight};
use onyx_settings::unowned::{ACCENT_COLOURS, EXPAND_TABS, TAB_DENSITY};

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::sidebar::toolbar_order::{EDITABLE, resolve};
use crate::features::window::{Browser, find};
use crate::features::{Feature, MenuItem};

pub struct Customize;
pub static FEATURE: Customize = Customize;

const OPEN: &str = "customize.open";
const WIDTH: f64 = 380.0;
const LABEL_WIDTH: f64 = 100.0;

struct Panel {
    popover: Retained<NSPopover>,
    /// Serves the panel's controls; replaced with them on every rebuild.
    _target: Retained<FnTarget>,
}

thread_local! {
    static PANELS: RefCell<HashMap<u64, Panel>> = RefCell::default();
    /// Serves the toolbar buttons (Home, Customize).
    static BUTTONS: RefCell<Option<Retained<FnTarget>>> = const { RefCell::new(None) };
    /// Each window's Customize button, the popover's anchor.
    static ANCHORS: RefCell<HashMap<u64, Retained<NSButton>>> = RefCell::default();
}

fn flag(cx: &AppContext, key: &str) -> bool {
    cx.settings.borrow().value_json(key).and_then(|v| v.as_bool()) == Some(true)
}

fn text_of(cx: &AppContext, key: &str, default: &str) -> String {
    cx.settings
        .borrow()
        .value_json(key)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| default.to_owned())
}

fn list_of(cx: &AppContext, key: &str) -> Vec<String> {
    cx.settings
        .borrow()
        .value_json(key)
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn set(id: u64, key: &'static str, v: serde_json::Value) {
    if let Some(b) = find(id) {
        crate::features::settings_ui::set(&b.cx, key, v);
    }
}

fn label(b: &Browser, text: &str, weight: Weight) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), b.cx.mtm);
    l.setFont(Some(&b.cx.typography.font(Text::Body, weight)));
    l
}

/// A section heading above its rows.
fn heading(b: &Browser, text: &str) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), b.cx.mtm);
    l.setFont(Some(&b.cx.typography.font(Text::Label, Weight::Bold)));
    l.setTextColor(Some(&NSColor::secondaryLabelColor()));
    l.setAccessibilityRole(Some(objc2_foundation::ns_string!("AXHeading")));
    l
}

fn hstack(b: &Browser, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(b.cx.mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    s.setAlignment(NSLayoutAttribute::CenterY);
    s.setSpacing(spacing);
    s
}

/// A label on the left, `control` on the right.
fn row(b: &Browser, name: &str, control: &NSView) -> Retained<NSStackView> {
    let r = hstack(b, 10.0);
    let l = label(b, name, Weight::Regular);
    l.widthAnchor().constraintEqualToConstant(LABEL_WIDTH).setActive(true);
    r.addArrangedSubview(&l);
    r.addArrangedSubview(control);
    r
}

fn popup(b: &Browser, target: &FnTarget, id: u64, key: &'static str, items: &'static [(&'static str, &'static str)], current: &str) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(b.cx.mtm),
        NSRect::new(NSPoint::ZERO, NSSize::new(190.0, 26.0)),
        false,
    );
    for (_, title) in items {
        p.addItemWithTitle(&NSString::from_str(title));
    }
    p.selectItemAtIndex(items.iter().position(|(v, _)| *v == current).unwrap_or(0) as isize);
    p.setAccessibilityLabel(Some(&NSString::from_str(key_label(key))));
    target.bind(&p, move |c| {
        if let Some(p) = c.downcast_ref::<NSPopUpButton>() {
            let i = usize::try_from(p.indexOfSelectedItem()).unwrap_or(0).min(items.len() - 1);
            set(id, key, items[i].0.into());
        }
    });
    p
}

fn key_label(key: &str) -> &'static str {
    match key {
        "ui.appearance" => "Appearance",
        "layout.expand_tabs" => "Expand tabs",
        "layout.mode" => "Layout",
        _ => "Setting",
    }
}

fn segmented(b: &Browser, target: &FnTarget, name: &str, labels: &[&str], selected: usize, on_pick: impl Fn(usize) + 'static) -> Retained<NSSegmentedControl> {
    let names: Vec<Retained<NSString>> = labels.iter().map(|l| NSString::from_str(l)).collect();
    let array = NSArray::from_retained_slice(&names);
    // SAFETY: no target or action yet; `bind` sets both.
    let s = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &array,
            NSSegmentSwitchTracking::SelectOne,
            None,
            None,
            b.cx.mtm,
        )
    };
    s.setSelectedSegment(selected as isize);
    s.setAccessibilityLabel(Some(&NSString::from_str(name)));
    target.bind(&s, move |c| {
        if let Some(s) = c.downcast_ref::<NSSegmentedControl>() {
            on_pick(usize::try_from(s.selectedSegment()).unwrap_or(0));
        }
    });
    s
}

const APPEARANCE: &[(&str, &str)] = &[("auto", "Automatic"), ("light", "Light"), ("dark", "Dark")];
const LAYOUT_MODE: &[(&str, &str)] = &[
    ("sidebar_toolbar", "Sidebar and top toolbar"),
    ("only_sidebar", "Only sidebar"),
    ("collapsed_sidebar", "Collapsed sidebar"),
];

/// A round colour button; ringed while chosen.
fn swatch(b: &Browser, target: &FnTarget, id: u64, name: &str, value: &'static str, rgb: Option<(f64, f64, f64)>, chosen: bool) -> Retained<NSButton> {
    // SAFETY: no target or action yet; `bind` sets both.
    let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(""), None, None, b.cx.mtm) };
    button.setBordered(false);
    button.setWantsLayer(true);
    button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{name} accent"))));
    // SAFETY: a plain setter on the main thread.
    unsafe { button.setAccessibilityValue(Some(&NSString::from_str(if chosen { "selected" } else { "" }))) };
    button.setToolTip(Some(&NSString::from_str(name)));
    for (a, c) in [(button.widthAnchor(), 22.0), (button.heightAnchor(), 22.0)] {
        a.constraintEqualToConstant(c).setActive(true);
    }
    if let Some(layer) = button.layer() {
        layer.setCornerRadius(11.0);
        let colour = match rgb {
            Some((r, g, bl)) => NSColor::colorWithSRGBRed_green_blue_alpha(r, g, bl, 1.0),
            None => NSColor::controlAccentColor(),
        };
        layer.setBackgroundColor(Some(&colour.CGColor()));
        layer.setBorderWidth(if chosen { 2.5 } else { 0.0 });
        layer.setBorderColor(Some(&NSColor::labelColor().CGColor()));
    }
    if rgb.is_none() {
        // The system accent shows as a ring around a dot, so it reads as "follow the system".
        button.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("circle.dashed"), None).as_deref());
        button.setContentTintColor(Some(&NSColor::whiteColor()));
    }
    target.bind(&button, move |_| {
        set(id, "ui.accent", value.into());
        rebuild(id);
    });
    button
}

/// The panel's content for window `id`.
fn content(b: &Browser, id: u64, target: &FnTarget) -> Retained<NSView> {
    let cx = &b.cx;
    let stack = NSStackView::new(cx.mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    stack.setEdgeInsets(NSEdgeInsets { top: 16.0, left: 18.0, bottom: 16.0, right: 18.0 });

    let title = label(b, "Customize", Weight::Bold);
    title.setFont(Some(&cx.typography.font(Text::Heading, Weight::Bold)));
    title.setAccessibilityRole(Some(objc2_foundation::ns_string!("AXHeading")));
    stack.addArrangedSubview(&title);

    // Appearance
    stack.addArrangedSubview(&heading(b, "Look"));
    let accent = text_of(cx, "ui.accent", "system");
    let swatches = hstack(b, 6.0);
    swatches.addArrangedSubview(&swatch(b, target, id, "System", "system", None, accent == "system"));
    for (name, label_, hex) in ACCENT_COLOURS {
        let c = onyx_core::theme::Rgb::from_hex(hex).map(|c| (c.0 / 255.0, c.1 / 255.0, c.2 / 255.0));
        swatches.addArrangedSubview(&swatch(b, target, id, label_, name, c, accent == *name));
    }
    stack.addArrangedSubview(&row(b, "Accent colour", &swatches));
    let appearance = text_of(cx, "ui.appearance", "auto");
    stack.addArrangedSubview(&row(b, "Theme", &popup(b, target, id, "ui.appearance", APPEARANCE, &appearance)));

    // Tabs
    stack.addArrangedSubview(&heading(b, "Tabs"));
    let density = text_of(cx, "layout.tab_density", "default");
    let d = segmented(b, target, "Tab density", &["Compact", "Default", "Roomy"], TAB_DENSITY.iter().position(|(v, _)| *v == density).unwrap_or(1), move |i| {
        set(id, "layout.tab_density", TAB_DENSITY[i.min(2)].0.into());
    });
    stack.addArrangedSubview(&row(b, "Density", &d));
    let expand = text_of(cx, "layout.expand_tabs", "default");
    stack.addArrangedSubview(&row(b, "Expand tabs", &popup(b, target, id, "layout.expand_tabs", EXPAND_TABS, &expand)));

    // Sidebar
    stack.addArrangedSubview(&heading(b, "Sidebar"));
    let side = segmented(b, target, "Sidebar side", &["Left", "Right"], usize::from(flag(cx, "layout.sidebar_right")), move |i| {
        set(id, "layout.sidebar_right", (i == 1).into());
    });
    stack.addArrangedSubview(&row(b, "Side", &side));
    let width = cx.settings.borrow().value_json("layout.sidebar_width").and_then(|v| v.as_f64()).unwrap_or(260.0);
    // SAFETY: no target or action yet; `bind` sets both.
    let slider = unsafe { NSSlider::sliderWithValue_minValue_maxValue_target_action(width, 180.0, 500.0, None, None, cx.mtm) };
    slider.setAccessibilityLabel(Some(objc2_foundation::ns_string!("Sidebar width")));
    slider.widthAnchor().constraintEqualToConstant(190.0).setActive(true);
    target.bind(&slider, move |c| {
        if let Some(s) = c.downcast_ref::<NSSlider>() {
            set(id, "layout.sidebar_width", ((s.doubleValue() / 10.0).round() as u32 * 10).into());
        }
    });
    stack.addArrangedSubview(&row(b, "Width", &slider));
    let mode = text_of(cx, "layout.mode", "only_sidebar");
    stack.addArrangedSubview(&row(b, "Layout", &popup(b, target, id, "layout.mode", LAYOUT_MODE, &mode)));

    // Address
    stack.addArrangedSubview(&heading(b, "Address bar"));
    // SAFETY: no target or action yet; `bind` sets both.
    let full = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str("Always show the full address"), None, None, cx.mtm) };
    full.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
    full.setState(if flag(cx, "bar.show_full_url") { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
    target.bind(&full, move |c| {
        if let Some(c) = c.downcast_ref::<NSButton>() {
            set(id, "bar.show_full_url", (c.state() == objc2_app_kit::NSControlStateValueOn).into());
        }
    });
    stack.addArrangedSubview(&full);

    // Toolbar buttons
    stack.addArrangedSubview(&heading(b, "Toolbar buttons"));
    let order = resolve(&list_of(cx, "layout.toolbar_order"));
    let hidden = list_of(cx, "layout.toolbar_hidden");
    let n = order.len();
    for (i, eid) in order.iter().enumerate() {
        let name = EDITABLE.iter().find(|(e, _)| e == eid).map_or(*eid, |(_, l)| *l);
        let line = hstack(b, 6.0);
        // SAFETY: no target or action yet; `bind` sets both.
        let check = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(name), None, None, cx.mtm) };
        check.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
        check.setState(if hidden.iter().any(|h| h == eid) { objc2_app_kit::NSControlStateValueOff } else { objc2_app_kit::NSControlStateValueOn });
        check.setAccessibilityLabel(Some(&NSString::from_str(&format!("Show {name}"))));
        check.widthAnchor().constraintEqualToConstant(WIDTH - 36.0 - 2.0 * 26.0 - 12.0).setActive(true);
        let eid_owned: &'static str = eid;
        target.bind(&check, move |c| {
            let Some(c) = c.downcast_ref::<NSButton>() else { return };
            let on = c.state() == objc2_app_kit::NSControlStateValueOn;
            if let Some(b) = find(id) {
                let mut hidden = list_of(&b.cx, "layout.toolbar_hidden");
                hidden.retain(|h| h != eid_owned);
                if !on {
                    hidden.push(eid_owned.to_owned());
                }
                set(id, "layout.toolbar_hidden", serde_json::json!(hidden));
            }
        });
        line.addArrangedSubview(&check);
        for (symbol, what, delta, enabled) in [("chevron.up", "up", -1isize, i > 0), ("chevron.down", "down", 1, i + 1 < n)] {
            // SAFETY: no target or action yet; `bind` sets both.
            let arrow = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(""), None, None, cx.mtm) };
            arrow.setBordered(false);
            arrow.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), None).as_deref());
            arrow.setEnabled(enabled);
            arrow.setAccessibilityLabel(Some(&NSString::from_str(&format!("Move {name} {what}"))));
            arrow.widthAnchor().constraintEqualToConstant(26.0).setActive(true);
            target.bind(&arrow, move |_| {
                if let Some(b) = find(id) {
                    let mut order: Vec<String> = resolve(&list_of(&b.cx, "layout.toolbar_order")).into_iter().map(str::to_owned).collect();
                    let j = (i as isize + delta) as usize;
                    if j < order.len() {
                        order.swap(i, j);
                        set(id, "layout.toolbar_order", serde_json::json!(order));
                        rebuild(id);
                    }
                }
            });
            line.addArrangedSubview(&arrow);
        }
        stack.addArrangedSubview(&line);
    }
    let note = NSTextField::wrappingLabelWithString(
        &NSString::from_str("Every other option is in Settings."),
        cx.mtm,
    );
    note.setFont(Some(&cx.typography.font(Text::Caption, Weight::Regular)));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    stack.addArrangedSubview(&note);

    stack.setFrameSize(NSSize::new(WIDTH, 10.0));
    stack.layoutSubtreeIfNeeded();
    stack.setFrameSize(stack.fittingSize());
    Retained::into_super(stack)
}

/// The panel's content with its own control target (for a picture, or a rebuild).
pub(crate) fn build_content(b: &Browser) -> (Retained<NSView>, Retained<FnTarget>) {
    let target = FnTarget::new(b.cx.mtm);
    let view = content(b, b.id, &target);
    (view, target)
}

/// Builds the content again after a change that reorders it, keeping the popover where it is.
fn rebuild(id: u64) {
    let Some(b) = find(id) else { return };
    PANELS.with(|p| {
        let mut p = p.borrow_mut();
        let Some(panel) = p.get_mut(&id) else { return };
        let (view, target) = build_content(&b);
        let size = view.frame().size;
        if let Some(vc) = panel.popover.contentViewController() {
            vc.setView(&view);
        }
        panel.popover.setContentSize(size);
        panel._target = target;
    });
}

fn show(b: &Browser) {
    let id = b.id;
    if PANELS.with(|p| p.borrow().get(&id).is_some_and(|p| p.popover.isShown())) {
        PANELS.with(|p| {
            if let Some(panel) = p.borrow().get(&id) {
                panel.popover.close();
            }
        });
        return;
    }
    let (view, target) = build_content(b);
    let controller = NSViewController::new(b.cx.mtm);
    controller.setView(&view);
    let popover = NSPopover::new(b.cx.mtm);
    popover.setBehavior(NSPopoverBehavior::Transient);
    popover.setContentViewController(Some(&controller));
    popover.setContentSize(view.frame().size);
    // From the Customize button when it shows, else from the address field.
    let anchor: Retained<NSView> = ANCHORS
        .with(|a| a.borrow().get(&id).cloned())
        .filter(|a| a.window().is_some() && !a.isHiddenOrHasHiddenAncestor())
        .map_or_else(|| Retained::into_super(Retained::into_super(Retained::into_super(b.field.clone()))), |a| Retained::into_super(Retained::into_super(a)));
    popover.showRelativeToRect_ofView_preferredEdge(anchor.bounds(), &anchor, NSRectEdge::MaxY);
    PANELS.with(|p| p.borrow_mut().insert(id, Panel { popover, _target: target }));
}

/// Applies the saved toolbar order and hidden buttons to one window.
pub(crate) fn apply_toolbar(b: &Browser) {
    b.sidebar.apply_toolbar(&list_of(&b.cx, "layout.toolbar_order"), &list_of(&b.cx, "layout.toolbar_hidden"));
}

fn symbol_button(cx: &AppContext, symbol: &str, name: &str) -> Retained<NSButton> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&NSString::from_str(name)));
    // SAFETY: no target or action yet; `bind` sets both.
    let button = unsafe {
        match &image {
            Some(i) => NSButton::buttonWithImage_target_action(i, None, None, cx.mtm),
            None => NSButton::buttonWithTitle_target_action(&NSString::from_str(name), None, None, cx.mtm),
        }
    };
    button.setBordered(false);
    button.setAccessibilityLabel(Some(&NSString::from_str(name)));
    button.setToolTip(Some(&NSString::from_str(name)));
    button
}

impl Feature for Customize {
    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        let Some(b) = crate::features::window::for_context(cx) else { return Vec::new() };
        let id = b.id;
        let target = BUTTONS.with(|t| t.borrow_mut().get_or_insert_with(|| FnTarget::new(cx.mtm)).clone());
        let home = symbol_button(cx, "house", "Home");
        target.bind(&home, move |_| {
            if let Some(b) = find(id) {
                crate::features::dispatch_action(&b.cx, "options.home");
            }
        });
        let customize = symbol_button(cx, "slider.horizontal.3", "Customize");
        target.bind(&customize, move |_| {
            if let Some(b) = find(id) {
                show(&b);
            }
        });
        ANCHORS.with(|a| a.borrow_mut().insert(id, customize.clone()));
        vec![
            ("home", Retained::into_super(Retained::into_super(home))),
            ("customize", Retained::into_super(Retained::into_super(customize))),
        ]
    }

    fn menu_items(&self, _cx: &AppContext) -> Vec<MenuItem> {
        vec![MenuItem {
            menu: "View",
            title: "Customize…".into(),
            key: String::new(),
            modifiers: objc2_app_kit::NSEventModifierFlags::empty(),
            action: OPEN,
        }]
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == OPEN {
            if let Some(b) = crate::features::window::for_context(cx) {
                show(&b);
            }
            return true;
        }
        if matches!(action, "settings.changed:layout.toolbar_order" | "settings.changed:layout.toolbar_hidden") {
            for b in crate::features::window::windows() {
                apply_toolbar(&b);
            }
        }
        false
    }

    fn on_window_event(&self, cx: &AppContext, event: crate::features::WindowEvent) {
        if event == crate::features::WindowEvent::WillClose
            && let Some(b) = crate::features::window::for_context(cx)
        {
            PANELS.with(|p| p.borrow_mut().remove(&b.id));
            ANCHORS.with(|a| a.borrow_mut().remove(&b.id));
        }
    }
}
