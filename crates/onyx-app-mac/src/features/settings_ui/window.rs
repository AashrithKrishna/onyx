//! The Settings window: a tab list on the left, a search field and the page on the right. Built
//! on first open; a page is a scrolling column of generated rows, then the tab's contributions.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSBezelStyle, NSBox, NSBoxType, NSButton, NSButtonType,
    NSColor, NSControl, NSFont, NSLayoutAttribute, NSPopUpButton,
    NSScrollView, NSSearchField, NSSlider, NSStackView, NSStepper, NSSwitch, NSTextField,
    NSUserInterfaceItemIdentification, NSUserInterfaceLayoutOrientation, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::Role;
use onyx_settings::{Entry, Tab, Widget};
use serde_json::Value;

use super::model::{self, Coalescer};
use crate::context::{AppContext, Typography, context};

const WIDTH: f64 = 760.0;
const HEIGHT: f64 = 560.0;
const LIST_WIDTH: f64 = 180.0;
const LABEL: f64 = 13.0;
const HELP: f64 = 11.0;

define_class!(
    /// A view whose origin is the top left, so a page's rows start at the top of its scroll view.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsPage"]
    struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// Receives every control action in the window.
    // SAFETY: NSObject may be subclassed; no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxSettingsTarget"]
    pub struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {}

    impl Target {
        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: &NSButton) {
            let i = usize::try_from(sender.tag()).unwrap_or(0);
            show_tab(Tab::ALL[i.min(Tab::ALL.len() - 1)], None);
        }

        #[unsafe(method(valueChanged:))]
        fn value_changed(&self, sender: &NSControl) {
            if let Some(key) = sender.identifier() {
                control_changed(&key.to_string(), sender);
            }
        }

        #[unsafe(method(resetKey:))]
        fn reset_key(&self, sender: &NSButton) {
            if let Some(id) = sender.identifier()
                && let Some(key) = id.to_string().strip_prefix("reset:")
            {
                reset(key);
            }
        }

        #[unsafe(method(searchChanged:))]
        fn search_changed(&self, sender: &NSSearchField) {
            show_search(&sender.stringValue().to_string());
        }

        #[unsafe(method(jumpTo:))]
        fn jump_to(&self, sender: &NSButton) {
            if let Some(key) = sender.identifier() {
                open_at(&key.to_string());
            }
        }
    }
);

struct Ui {
    window: Retained<NSWindow>,
    target: Retained<Target>,
    tabs: Vec<Retained<NSButton>>,
    search: Retained<NSSearchField>,
    page: Retained<NSStackView>,
    tab: Cell<Tab>,
    /// Each row's box and its stepper or slider value label, by key.
    rows: RefCell<HashMap<String, Retained<NSBox>>>,
    values: RefCell<HashMap<String, Retained<NSTextField>>>,
}

thread_local! {
    static UI: RefCell<Option<std::rc::Rc<Ui>>> = const { RefCell::new(None) };
    static SAVE: RefCell<Coalescer> = RefCell::new(Coalescer::default());
    /// Set while the window itself writes a key, so its own broadcast doesn't rebuild the page
    /// under a slider being dragged.
    static OWN_CHANGE: Cell<bool> = const { Cell::new(false) };
}

fn ui() -> Option<std::rc::Rc<Ui>> {
    UI.with(|u| u.borrow().clone())
}

fn label(mtm: MainThreadMarker, text: &str, size: f64) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&Typography.font(size, false)));
    l
}

fn pin(view: &NSView, to: &NSView, inset: f64) {
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    for c in [
        view.leadingAnchor()
            .constraintEqualToAnchor_constant(&to.leadingAnchor(), inset),
        view.trailingAnchor()
            .constraintEqualToAnchor_constant(&to.trailingAnchor(), -inset),
        view.topAnchor()
            .constraintEqualToAnchor_constant(&to.topAnchor(), inset),
        view.bottomAnchor()
            .constraintEqualToAnchor_constant(&to.bottomAnchor(), -inset),
    ] {
        c.setActive(true);
    }
}

fn build(cx: &AppContext) -> std::rc::Rc<Ui> {
    let mtm = cx.mtm;
    let target: Retained<Target> =
        // SAFETY: NSObject's `init`.
        unsafe { msg_send![Target::alloc(mtm), init] };
    // SAFETY: plain window construction on the main thread.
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
    // SAFETY: `UI` keeps the window; AppKit must not release it on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("Settings"));
    window.setMinSize(NSSize::new(620.0, 420.0));
    window.center();
    window.setFrameAutosaveName(&NSString::from_str("OnyxSettings"));

    // The tab list: one toggle button per tab, the selected one pressed.
    let list = NSStackView::new(mtm);
    list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    list.setAlignment(NSLayoutAttribute::Leading);
    list.setSpacing(2.0);
    list.setAccessibilityLabel(Some(&NSString::from_str("Settings sections")));
    let tabs: Vec<_> = Tab::ALL
        .iter()
        .enumerate()
        .map(|(i, t)| {
            // SAFETY: `Target` implements `selectTab:` and lives as long as the window.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(t.title()),
                    Some(&*target as &AnyObject),
                    Some(sel!(selectTab:)),
                    mtm,
                )
            };
            b.setButtonType(NSButtonType::PushOnPushOff);
            b.setBezelStyle(NSBezelStyle::AccessoryBar);
            b.setTag(i as isize);
            b.setFont(Some(&Typography.font(LABEL, false)));
            b.setAccessibilityLabel(Some(&NSString::from_str(t.title())));
            b.widthAnchor()
                .constraintEqualToConstant(LIST_WIDTH - 24.0)
                .setActive(true);
            list.addArrangedSubview(&b);
            b
        })
        .collect();

    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search settings")));
    search.setAccessibilityLabel(Some(&NSString::from_str("Search settings")));
    search.setSendsSearchStringImmediately(true);
    // SAFETY: `Target` implements `searchChanged:` and lives as long as the window.
    unsafe {
        search.setTarget(Some(&*target as &AnyObject));
        search.setAction(Some(sel!(searchChanged:)));
    }

    let page = NSStackView::new(mtm);
    page.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    page.setAlignment(NSLayoutAttribute::Leading);
    page.setSpacing(10.0);
    let doc: Retained<Flipped> =
        // SAFETY: NSView's `init`.
        unsafe { msg_send![Flipped::alloc(mtm), init] };
    doc.addSubview(&page);
    pin(&page, &doc, 20.0);
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDrawsBackground(false);
    scroll.setDocumentView(Some(&doc));
    doc.setTranslatesAutoresizingMaskIntoConstraints(false);
    let clip = scroll.contentView();
    for c in [
        doc.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()),
        doc.trailingAnchor().constraintEqualToAnchor(&clip.trailingAnchor()),
        doc.topAnchor().constraintEqualToAnchor(&clip.topAnchor()),
    ] {
        c.setActive(true);
    }

    let right = NSStackView::new(mtm);
    right.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    right.setAlignment(NSLayoutAttribute::Leading);
    right.addArrangedSubview(&search);
    right.addArrangedSubview(&scroll);
    search
        .widthAnchor()
        .constraintEqualToAnchor_constant(&right.widthAnchor(), -24.0)
        .setActive(true);
    scroll
        .widthAnchor()
        .constraintEqualToAnchor(&right.widthAnchor())
        .setActive(true);

    let root = NSView::new(mtm);
    root.addSubview(&list);
    root.addSubview(&right);
    list.setTranslatesAutoresizingMaskIntoConstraints(false);
    right.setTranslatesAutoresizingMaskIntoConstraints(false);
    for c in [
        list.leadingAnchor()
            .constraintEqualToAnchor_constant(&root.leadingAnchor(), 12.0),
        list.topAnchor()
            .constraintEqualToAnchor_constant(&root.topAnchor(), 12.0),
        list.widthAnchor().constraintEqualToConstant(LIST_WIDTH - 24.0),
        right
            .leadingAnchor()
            .constraintEqualToAnchor_constant(&root.leadingAnchor(), LIST_WIDTH),
        right
            .trailingAnchor()
            .constraintEqualToAnchor(&root.trailingAnchor()),
        right
            .topAnchor()
            .constraintEqualToAnchor_constant(&root.topAnchor(), 12.0),
        right.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()),
    ] {
        c.setActive(true);
    }
    window.setContentView(Some(&root));
    window.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));

    std::rc::Rc::new(Ui {
        window,
        target,
        tabs,
        search,
        page,
        tab: Cell::new(Tab::General),
        rows: RefCell::new(HashMap::new()),
        values: RefCell::new(HashMap::new()),
    })
}

/// Opens the window (building it the first time) on its current tab.
pub fn open(cx: &AppContext) {
    let ui = match ui() {
        Some(u) => u,
        None => {
            let u = build(cx);
            UI.with(|s| *s.borrow_mut() = Some(u.clone()));
            show_tab(Tab::General, None);
            u
        }
    };
    ui.window.makeKeyAndOrderFront(None);
}

/// Opens the window on `key`'s tab and points at its row.
pub fn open_at(key: &str) {
    let Some(cx) = context() else { return };
    open(&cx);
    let Some(e) = cx.settings.borrow().entries().into_iter().find(|e| e.key == key) else {
        return;
    };
    if let Some(ui) = ui() {
        ui.search.setStringValue(&NSString::from_str(""));
    }
    show_tab(model::tab_of(&e), Some(key));
}

/// Rebuilds the page if the window is open and the change came from elsewhere.
pub fn refresh() {
    if OWN_CHANGE.get() {
        return;
    }
    if let Some(ui) = ui()
        && ui.window.isVisible()
        && ui.search.stringValue().is_empty()
    {
        show_tab(ui.tab.get(), None);
    }
}

fn clear(ui: &Ui) {
    for v in ui.page.arrangedSubviews().iter() {
        v.removeFromSuperview();
    }
    ui.rows.borrow_mut().clear();
    ui.values.borrow_mut().clear();
}

fn heading(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let h = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    Typography.set_role_font(&h, Role::Heading, 20.0, true);
    h.setAccessibilityRoleDescription(Some(&NSString::from_str("heading")));
    h
}

fn show_tab(tab: Tab, focus: Option<&str>) {
    let (Some(ui), Some(cx)) = (ui(), context()) else {
        return;
    };
    let mtm = cx.mtm;
    ui.tab.set(tab);
    for (b, t) in ui.tabs.iter().zip(Tab::ALL) {
        b.setState(isize::from(t == tab));
        // Only the selected tab draws its bezel.
        b.setBordered(t == tab);
    }
    clear(&ui);
    ui.page.addArrangedSubview(&heading(mtm, tab.title()));
    let entries = model::visible_entries(&cx.settings.borrow(), tab);
    if tab == Tab::Advanced {
        let changed = entries.iter().filter(|e| e.modified).count();
        let count = label(
            mtm,
            &format!("{} options, {changed} changed", entries.len()),
            HELP,
        );
        ui.page.addArrangedSubview(&count);
    }
    for e in &entries {
        let row = row(mtm, &ui, e, tab == Tab::Advanced);
        ui.page.addArrangedSubview(&row);
        row.widthAnchor()
            .constraintEqualToAnchor_constant(&ui.page.widthAnchor(), 0.0)
            .setActive(true);
        ui.rows.borrow_mut().insert(e.key.to_string(), row);
    }
    for make in model::contributions(tab) {
        let v = make(&cx);
        ui.page.addArrangedSubview(&v);
    }
    if entries.is_empty() && model::contributions(tab).is_empty() {
        ui.page
            .addArrangedSubview(&label(mtm, "Nothing to set here yet.", LABEL));
    }
    if let Some(key) = focus {
        point_at(&ui, key);
    }
}

/// Scrolls to `key`'s row and outlines it for a second (with Reduce Motion, focuses it).
fn point_at(ui: &Ui, key: &str) {
    let Some(row) = ui.rows.borrow().get(key).cloned() else {
        return;
    };
    ui.page.layoutSubtreeIfNeeded();
    row.scrollRectToVisible(row.bounds());
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    if let Some(control) = control_in(&row, key) {
        ui.window.makeFirstResponder(Some(&control));
    }
    if reduce {
        return;
    }
    row.setBorderColor(&NSColor::controlAccentColor());
    row.setBorderWidth(2.0);
    let key = key.to_string();
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_secs(1)).expect("a short delay"),
        move || {
            if let Some(ui) = self::ui()
                && let Some(row) = ui.rows.borrow().get(&key)
            {
                row.setBorderWidth(0.0);
            }
        },
    );
}

/// The control inside `row` that edits `key`.
fn control_in(row: &NSView, key: &str) -> Option<Retained<NSView>> {
    for v in row.subviews() {
        if v.identifier().is_some_and(|i| i.to_string() == key) {
            return Some(v);
        }
        if let Some(found) = control_in(&v, key) {
            return Some(found);
        }
    }
    None
}

fn set_target(c: &NSControl, target: &Target, key: &str) {
    c.setIdentifier(Some(&NSString::from_str(key)));
    // SAFETY: `Target` implements `valueChanged:` and lives as long as the window.
    unsafe {
        c.setTarget(Some(target as &AnyObject));
        c.setAction(Some(sel!(valueChanged:)));
    }
}

/// The control for `e`'s widget.
fn control(mtm: MainThreadMarker, ui: &Ui, e: &Entry) -> Retained<NSView> {
    let key = e.key;
    let ax = NSString::from_str(e.label);
    let v = &e.value;
    let text_field = |text: String, mono: bool| {
        let f = NSTextField::textFieldWithString(&NSString::from_str(&text), mtm);
        if mono {
            f.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
                12.0,
                // SAFETY: an immutable extern static.
                unsafe { objc2_app_kit::NSFontWeightRegular },
            )));
        } else {
            f.setFont(Some(&Typography.font(LABEL, false)));
        }
        f.widthAnchor().constraintEqualToConstant(240.0).setActive(true);
        set_target(&f, &ui.target, key);
        f.setAccessibilityLabel(Some(&ax));
        Retained::into_super(Retained::into_super(f))
    };
    match e.info.widget {
        Widget::Switch => {
            let s = NSSwitch::new(mtm);
            s.setState(isize::from(v.as_bool() == Some(true)));
            set_target(&s, &ui.target, key);
            s.setAccessibilityLabel(Some(&ax));
            Retained::into_super(Retained::into_super(s))
        }
        Widget::Stepper { min, max, step } => {
            let s = NSStepper::new(mtm);
            s.setMinValue(min);
            s.setMaxValue(max);
            s.setIncrement(step);
            s.setValueWraps(false);
            s.setDoubleValue(v.as_f64().unwrap_or(0.0));
            set_target(&s, &ui.target, key);
            s.setAccessibilityLabel(Some(&ax));
            with_value(mtm, ui, e, &s)
        }
        Widget::Slider { min, max } => {
            // SAFETY: `Target` implements `valueChanged:` and lives as long as the window.
            let s = unsafe {
                NSSlider::sliderWithValue_minValue_maxValue_target_action(
                    v.as_f64().unwrap_or(min),
                    min,
                    max,
                    Some(&*ui.target as &AnyObject),
                    Some(sel!(valueChanged:)),
                    mtm,
                )
            };
            s.setIdentifier(Some(&NSString::from_str(key)));
            s.widthAnchor().constraintEqualToConstant(180.0).setActive(true);
            s.setAccessibilityLabel(Some(&ax));
            with_value(mtm, ui, e, &s)
        }
        Widget::Popup(items) => {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::ZERO,
                false,
            );
            for (_, title) in items {
                p.addItemWithTitle(&NSString::from_str(title));
            }
            let current = v.as_str().unwrap_or("");
            if let Some(i) = items.iter().position(|(val, _)| *val == current) {
                p.selectItemAtIndex(i as isize);
            }
            p.setFont(Some(&Typography.font(LABEL, false)));
            set_target(&p, &ui.target, key);
            p.setAccessibilityLabel(Some(&ax));
            Retained::into_super(Retained::into_super(Retained::into_super(p)))
        }
        Widget::Text | Widget::Custom if v.is_string() => {
            text_field(v.as_str().unwrap_or("").to_string(), false)
        }
        Widget::Text => text_field(String::new(), false),
        Widget::List => text_field(model::list_text(v), false),
        Widget::Json | Widget::Custom => text_field(v.to_string(), true),
    }
}

/// `control` followed by a label showing its value.
fn with_value(mtm: MainThreadMarker, ui: &Ui, e: &Entry, control: &NSControl) -> Retained<NSView> {
    let value = label(mtm, &model::value_text(e.key, &e.info.widget, &e.value), LABEL);
    value.setAccessibilityElement(false);
    ui.values.borrow_mut().insert(e.key.to_string(), value.clone());
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.addArrangedSubview(control);
    stack.addArrangedSubview(&value);
    Retained::into_super(stack)
}

/// One setting: label and help on the left, the control and a reset button on the right.
fn row(mtm: MainThreadMarker, ui: &Ui, e: &Entry, show_key: bool) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setBorderWidth(0.0);
    b.setCornerRadius(6.0);
    b.setFillColor(&NSColor::clearColor());
    b.setTitlePosition(objc2_app_kit::NSTitlePosition::NoTitle);
    b.setContentViewMargins(NSSize::new(6.0, 4.0));

    let text = NSStackView::new(mtm);
    text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    text.setAlignment(NSLayoutAttribute::Leading);
    text.setSpacing(2.0);
    text.addArrangedSubview(&label(mtm, e.label, LABEL));
    let help = if show_key { e.key } else { e.info.help };
    if !help.is_empty() {
        let h = label(mtm, help, HELP);
        h.setTextColor(Some(&NSColor::secondaryLabelColor()));
        text.addArrangedSubview(&h);
    }

    let line = NSStackView::new(mtm);
    line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    line.addArrangedSubview(&text);
    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(
        1.0,
        objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
    );
    line.addArrangedSubview(&spacer);
    line.addArrangedSubview(&control(mtm, ui, e));
    if e.modified {
        // SAFETY: `Target` implements `resetKey:` and lives as long as the window.
        let reset = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Reset"),
                Some(&*ui.target as &AnyObject),
                Some(sel!(resetKey:)),
                mtm,
            )
        };
        reset.setIdentifier(Some(&NSString::from_str(&format!("reset:{}", e.key))));
        reset.setAccessibilityLabel(Some(&NSString::from_str(&format!("Reset {}", e.label))));
        line.addArrangedSubview(&reset);
    }
    b.setContentView(Some(&line));
    b
}

/// The value a control shows, shaped like `e`'s default.
fn read(e: &Entry, sender: &NSControl) -> Option<Value> {
    Some(match e.info.widget {
        Widget::Switch => Value::Bool(sender.downcast_ref::<NSSwitch>()?.state() == 1),
        Widget::Stepper { .. } | Widget::Slider { .. } => {
            model::number_value(&e.default, sender.doubleValue())
        }
        Widget::Popup(items) => {
            let i = sender.downcast_ref::<NSPopUpButton>()?.indexOfSelectedItem();
            Value::from(items.get(usize::try_from(i).ok()?)?.0)
        }
        Widget::Text => Value::from(sender.stringValue().to_string()),
        Widget::Custom if e.default.is_string() => Value::from(sender.stringValue().to_string()),
        Widget::Custom => serde_json::from_str(&sender.stringValue().to_string()).ok()?,
        Widget::List => model::list_value(&sender.stringValue().to_string()),
        Widget::Json => serde_json::from_str(&sender.stringValue().to_string()).ok()?,
    })
}

fn control_changed(key: &str, sender: &NSControl) {
    let Some(cx) = context() else { return };
    let Some(e) = cx.settings.borrow().entries().into_iter().find(|e| e.key == key) else {
        return;
    };
    let value = read(&e, sender);
    if let Some(Err(msg)) = value.as_ref().map(|v| model::validate(key, v)) {
        let a = objc2_app_kit::NSAlert::new(cx.mtm);
        a.setMessageText(&NSString::from_str(msg));
        a.runModal();
        if let Some(ui) = ui() {
            show_tab(ui.tab.get(), None);
        }
        return;
    }
    let ok = value.is_some_and(|v| {
        let ok = model::apply_change(&mut cx.settings.borrow_mut(), key, v.clone()).is_ok();
        if ok && let Some(l) = ui().and_then(|u| u.values.borrow().get(key).cloned()) {
            l.setStringValue(&NSString::from_str(&model::value_text(key, &e.info.widget, &v)));
        }
        ok
    });
    if !ok {
        // Refused: the old value stays and the row shows it again.
        objc2_app_kit::NSBeep();
        if let Some(ui) = ui() {
            show_tab(ui.tab.get(), None);
        }
        return;
    }
    changed(&cx, key);
}

fn reset(key: &str) {
    let Some(cx) = context() else { return };
    cx.settings.borrow_mut().reset(key);
    changed(&cx, key);
    if let Some(ui) = ui() {
        show_tab(ui.tab.get(), None);
    }
}

/// After the window wrote `key`: save soon, then tell every feature.
pub fn changed(cx: &AppContext, key: &str) {
    schedule_save();
    OWN_CHANGE.set(true);
    super::broadcast(cx, &format!("settings.changed:{key}"));
    OWN_CHANGE.set(false);
}

/// Saves the settings file half a second after the first of a burst of changes.
pub fn schedule_save() {
    if !SAVE.with(|s| s.borrow_mut().mark()) {
        return;
    }
    let _ = DispatchQueue::main().after(
        DispatchTime::try_from(Duration::from_millis(500)).expect("a short delay"),
        || {
            if SAVE.with(|s| s.borrow_mut().take()) {
                save_now();
            }
        },
    );
}

pub fn save_now() {
    let Some(cx) = context() else { return };
    let path = onyx_store::settings_file(&cx.data_dir);
    let saved = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let json = model::merged_for_save(saved, &cx.settings.borrow());
    let bytes = serde_json::to_vec_pretty(&json).unwrap_or_default();
    if let Err(e) = onyx_store::atomic::write(&path, &bytes) {
        eprintln!("onyx: couldn't save settings: {e}");
    }
}

/// Search results replace the page; an empty query brings the tab back.
fn show_search(q: &str) {
    let (Some(ui), Some(cx)) = (ui(), context()) else {
        return;
    };
    if q.trim().is_empty() {
        return show_tab(ui.tab.get(), None);
    }
    let mtm = cx.mtm;
    clear(&ui);
    let hits = model::search(&cx.settings.borrow(), q);
    ui.page.addArrangedSubview(&heading(mtm, "Search results"));
    if hits.is_empty() {
        ui.page
            .addArrangedSubview(&label(mtm, "No settings match.", LABEL));
    }
    for h in hits {
        let title = format!("{}  ·  {}", h.label, h.tab);
        // SAFETY: `Target` implements `jumpTo:` and lives as long as the window.
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(&title),
                Some(&*ui.target as &AnyObject),
                Some(sel!(jumpTo:)),
                mtm,
            )
        };
        b.setBezelStyle(NSBezelStyle::AccessoryBarAction);
        b.setIdentifier(Some(&NSString::from_str(h.key)));
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, in {}", h.label, h.tab))));
        ui.page.addArrangedSubview(&b);
    }
}

