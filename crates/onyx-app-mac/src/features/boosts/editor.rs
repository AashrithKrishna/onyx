//! The Boost editor: a floating panel with Zen's controls. Every change shows on the page at
//! once (150 ms after the last one), is saved to the store, and is one undo step.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSButton, NSColor, NSColorSpace, NSColorWell,
    NSControlStateValueOff, NSControlStateValueOn, NSLayoutAttribute, NSPanel,
    NSSegmentSwitchTracking, NSSegmentedControl, NSSlider, NSStackView, NSSwitch, NSTextField,
    NSTextView, NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSUndoManager};
use onyx_tweaks::boost::Boost;
use uuid::Uuid;

use super::editor_controls::{
    BRIGHTNESS, CASES, CONTRAST, Control, History, SATURATION, SCRIPT_WARNING, SIZE, ScriptGate,
    TINT_STRENGTH, apply, invert_floor, new_boost_host,
};
use super::fn_target::{FnTarget, TextTarget};
use super::{keys, picker, share_file, store};
use crate::context::AppContext;
use crate::features::window::{find, for_context};

const WIDTH: f64 = 340.0;
const TABS: [&str; 4] = ["Colour", "Text", "Code", "Zap"];

type Handler = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

define_class!(
    /// The panel's delegate (undo manager, closing) and the undo manager's target.
    // SAFETY: NSObject has no subclassing requirements and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxBoostEditorDelegate"]
    #[ivars = Parts]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the method signatures match NSWindowDelegate.
    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method_id(windowWillReturnUndoManager:))]
        fn undo_manager_for(&self, _w: &NSWindow) -> Option<Retained<NSUndoManager>> {
            Some(self.ivars().undo.clone())
        }

        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, _n: &objc2_foundation::NSNotification) {
            if let Some(f) = self.ivars().on_close.borrow().clone() {
                f();
            }
        }
    }

    impl Delegate {
        #[unsafe(method(undoEdit:))]
        fn undo_edit(&self, _o: Option<&AnyObject>) {
            if let Some(f) = self.ivars().on_undo.borrow().clone() {
                f();
            }
        }
    }
);

struct Parts {
    undo: Retained<NSUndoManager>,
    on_undo: Handler,
    on_close: Handler,
}

/// The controls whose values change from outside (undo, shuffle, reset).
struct Widgets {
    enabled: Retained<NSSwitch>,
    tint: Retained<NSColorWell>,
    strength: Retained<NSSlider>,
    brightness: Retained<NSSlider>,
    contrast: Retained<NSSlider>,
    saturation: Retained<NSSlider>,
    invert: Retained<NSSwitch>,
    size: Retained<NSSlider>,
    case: Retained<NSSegmentedControl>,
    font: Retained<NSTextField>,
    css: Retained<NSTextView>,
    script: Retained<NSTextView>,
    script_on: Retained<NSButton>,
    anonymous: Retained<NSSwitch>,
    dissolve: Retained<NSSwitch>,
    lists: Retained<NSStackView>,
}

pub struct Editor {
    window_id: u64,
    panel: Retained<NSPanel>,
    boost: RefCell<Boost>,
    history: RefCell<History>,
    gate: RefCell<ScriptGate>,
    generation: Cell<u64>,
    w: Widgets,
    // Kept alive: controls hold their targets and delegates weakly.
    _targets: (Retained<FnTarget>, Retained<TextTarget>, Retained<Delegate>),
    _script_text: Retained<TextTarget>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Editor>>> = const { RefCell::new(None) };
}

pub fn current() -> Option<Rc<Editor>> {
    OPEN.with(|o| o.borrow().clone())
}

// MARK: - Opening

/// "New Boost for this site": opens the editor on the page's Boost, making one if the site has
/// none. Only http and https pages get one.
pub fn new_for_page(cx: &AppContext) {
    let Some(b) = for_context(cx) else { return };
    let host = b
        .shown_page()
        .and_then(|p| onyx_engine::PageView::current_url(&*p))
        .as_ref()
        .and_then(new_boost_host);
    let Some(host) = host else {
        return b.toast("Boosts work on web pages only.");
    };
    let existing = store(cx).borrow().boosts().iter().find(|x| x.host == host).cloned();
    match existing {
        Some(x) => open(cx, x),
        None => {
            let mut x = Boost::new(&host);
            x.name = host.clone();
            x.disable_on_anonymous = cx.settings.borrow().get(&keys().disable_on_anonymous);
            x.dissolve_on_zap = cx.settings.borrow().get(&keys().dissolve_on_zap);
            if store(cx).borrow_mut().add(x.clone()).is_err() {
                return b.toast("Couldn't make a Boost for this site.");
            }
            open(cx, x);
        }
    }
}

pub fn edit(cx: &AppContext, id: Uuid) {
    let found = store(cx).borrow().boosts().iter().find(|b| b.id == id).cloned();
    if let Some(b) = found {
        open(cx, b);
    }
}

pub fn open(cx: &AppContext, boost: Boost) {
    if let Some(old) = current() {
        old.close();
    }
    let Some(b) = for_context(cx) else { return };
    let e = Editor::build(cx, b.id, boost);
    e.panel.makeKeyAndOrderFront(None);
    OPEN.with(|o| *o.borrow_mut() = Some(e));
}

// MARK: - Building

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    t.setFont(Some(&crate::context::Typography.font(size, onyx_core::fonts::Weight::Regular)));
    t
}

fn vstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    s.setAlignment(NSLayoutAttribute::Leading);
    s.setSpacing(spacing);
    s
}

fn row(mtm: MainThreadMarker, text: &str, control: &NSView) -> Retained<NSStackView> {
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.setSpacing(8.0);
    let l = label(mtm, text, onyx_core::fonts::Text::Label);
    l.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(92.0, 18.0)));
    l.widthAnchor().constraintEqualToConstant(92.0).setActive(true);
    r.addArrangedSubview(&l);
    r.addArrangedSubview(control);
    r
}

fn slider(
    mtm: MainThreadMarker,
    t: &FnTarget,
    name: &str,
    range: (f64, f64),
    value: f64,
    on: impl Fn(f64) + 'static,
) -> Retained<NSSlider> {
    // SAFETY: a plain slider; the target is bound below.
    let s = unsafe { NSSlider::sliderWithValue_minValue_maxValue_target_action(value, range.0, range.1, None, None, mtm) };
    s.setAccessibilityLabel(Some(&NSString::from_str(name)));
    s.widthAnchor().constraintGreaterThanOrEqualToConstant(150.0).setActive(true);
    t.bind(&s, move |c| on(c.doubleValue()));
    s
}

fn switch(mtm: MainThreadMarker, t: &FnTarget, name: &str, on: bool, f: impl Fn(bool) + 'static) -> Retained<NSSwitch> {
    let s = NSSwitch::new(mtm);
    s.setAccessibilityLabel(Some(&NSString::from_str(name)));
    s.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
    t.bind(&s, move |c| f(c.integerValue() == NSControlStateValueOn));
    s
}

fn button(mtm: MainThreadMarker, t: &FnTarget, title: &str, f: impl Fn() + 'static) -> Retained<NSButton> {
    // SAFETY: a plain push button; the target is bound below.
    let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) };
    b.setAccessibilityLabel(Some(&NSString::from_str(title)));
    t.bind(&b, move |_| f());
    b
}

fn code_view(mtm: MainThreadMarker, name: &str, text: &str) -> (Retained<objc2_app_kit::NSScrollView>, Retained<NSTextView>) {
    let scroll = NSTextView::scrollableTextView(mtm);
    let view = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())
        .expect("a scrollable text view holds a text view");
    view.setRichText(false);
    view.setAutomaticQuoteSubstitutionEnabled(false);
    view.setAutomaticDashSubstitutionEnabled(false);
    view.setFont(Some(&crate::context::Typography.code(onyx_core::fonts::Text::Caption)));
    view.setString(&NSString::from_str(text));
    view.setAccessibilityLabel(Some(&NSString::from_str(name)));
    scroll.heightAnchor().constraintEqualToConstant(120.0).setActive(true);
    scroll.widthAnchor().constraintEqualToConstant(WIDTH - 24.0).setActive(true);
    (scroll, view)
}

pub fn hex_of(c: &NSColor) -> String {
    let c = c.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
    let Some(c) = c else { return String::new() };
    let b8 = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02X}{:02X}{:02X}", b8(c.redComponent()), b8(c.greenComponent()), b8(c.blueComponent()))
}

fn color_of(hex: &str) -> Retained<NSColor> {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x808080);
    let c = |s: u32| f64::from((v >> s) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0)
}

impl Editor {
    fn build(cx: &AppContext, window_id: u64, boost: Boost) -> Rc<Editor> {
        let mtm = cx.mtm;
        let t = FnTarget::new(mtm);
        let tt = TextTarget::new(mtm);
        // Header: host and the enabled switch.
        let enabled = switch(mtm, &t, "Boost on", boost.is_enabled, |v| act(Control::Enabled(v)));
        let header = NSStackView::new(mtm);
        header.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        header.addArrangedSubview(&label(mtm, &boost.host, onyx_core::fonts::Text::Body));
        header.addArrangedSubview(&enabled);

        // Colour tab.
        let tint = NSColorWell::new(mtm);
        tint.setColor(&color_of(if boost.tint.is_empty() { "#808080" } else { &boost.tint }));
        tint.setAccessibilityLabel(Some(&NSString::from_str("Tint colour")));
        t.bind(&tint, |c| {
            if let Some(w) = c.downcast_ref::<NSColorWell>() {
                act(Control::Tint(Some(hex_of(&w.color()))));
            }
        });
        let strength = slider(mtm, &t, "Tint strength", TINT_STRENGTH, boost.tint_strength, |v| act(Control::TintStrength(v)));
        let tint_row = NSStackView::new(mtm);
        tint_row.setSpacing(8.0);
        tint_row.addArrangedSubview(&tint);
        tint_row.addArrangedSubview(&strength);
        let brightness = slider(mtm, &t, "Brightness", BRIGHTNESS, boost.brightness, |v| act(Control::Brightness(v)));
        let contrast = slider(mtm, &t, "Contrast", CONTRAST, boost.contrast, |v| act(Control::Contrast(v)));
        let saturation = slider(mtm, &t, "Saturation", SATURATION, boost.saturation, |v| act(Control::Saturation(v)));
        let invert = switch(mtm, &t, "Smart invert", boost.dark_page, |v| act(Control::SmartInvert(v)));
        let floor = invert_floor(&cx.settings.borrow(), keys());
        let shuffle = button(mtm, &t, "Shuffle", || with_editor(Editor::shuffle));
        shuffle.setToolTip(Some(&NSString::from_str("Pick a new tint at random")));
        let colour = vstack(mtm, 8.0);
        for v in [
            row(mtm, "Tint", &tint_row),
            row(mtm, "Brightness", &brightness),
            row(mtm, "Contrast", &contrast),
            row(mtm, "Saturation", &saturation),
            row(mtm, "Smart invert", &invert),
        ] {
            colour.addArrangedSubview(&v);
        }
        let hint = label(mtm, &format!("Smart invert keeps each colour channel at {floor} or above."), onyx_core::fonts::Text::Caption);
        hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        colour.addArrangedSubview(&hint);
        colour.addArrangedSubview(&shuffle);

        // Text tab.
        let size = slider(mtm, &t, "Page size", SIZE, boost.size, |v| act(Control::Size(v)));
        let labels: Vec<Retained<NSString>> = CASES.iter().map(|(_, l)| NSString::from_str(l)).collect();
        // SAFETY: a plain segmented control; the target is bound below.
        let case = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&labels),
                NSSegmentSwitchTracking::SelectOne,
                None,
                None,
                mtm,
            )
        };
        case.setSelectedSegment(CASES.iter().position(|(c, _)| *c == boost.text_case).unwrap_or(0) as isize);
        case.setAccessibilityLabel(Some(&NSString::from_str("Text case")));
        t.bind(&case, |c| {
            if let Some(s) = c.downcast_ref::<NSSegmentedControl>() {
                let i = usize::try_from(s.selectedSegment()).unwrap_or(0).min(CASES.len() - 1);
                act(Control::Case(CASES[i].0));
            }
        });
        let font = NSTextField::textFieldWithString(&NSString::from_str(&boost.font_family), mtm);
        font.setPlaceholderString(Some(&NSString::from_str("Font family")));
        font.setAccessibilityLabel(Some(&NSString::from_str("Font family")));
        t.bind(&font, |c| act(Control::Font(c.stringValue().to_string())));
        let custom_fonts = cx.settings.borrow().get(&keys().custom_fonts);
        let reset = button(mtm, &t, "Reset visuals", || with_editor(Editor::reset_visuals));
        let text = vstack(mtm, 8.0);
        text.addArrangedSubview(&row(mtm, "Page size", &size));
        text.addArrangedSubview(&row(mtm, "Case", &case));
        if custom_fonts {
            text.addArrangedSubview(&row(mtm, "Font", &font));
        }
        text.addArrangedSubview(&reset);

        // Code tab.
        let (css_scroll, css) = code_view(mtm, "Custom CSS", &boost.css);
        tt.watch(&css, |v| act(Control::Css(v.string().to_string())));
        let (script_scroll, script) = code_view(mtm, "Custom script", &boost.script);
        script.setEditable(boost.script_enabled);
        let tt2 = TextTarget::new(mtm);
        tt2.watch(&script, |v| act(Control::Script(v.string().to_string())));
        // SAFETY: a plain checkbox; the target is bound below.
        let script_on = unsafe {
            NSButton::checkboxWithTitle_target_action(&NSString::from_str("Enable script"), None, None, mtm)
        };
        script_on.setAccessibilityLabel(Some(&NSString::from_str("Enable script")));
        script_on.setState(if boost.script_enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        t.bind(&script_on, |c| {
            let on = c.integerValue() == NSControlStateValueOn;
            with_editor(move |e| e.set_script(on));
        });
        let code = vstack(mtm, 8.0);
        code.addArrangedSubview(&label(mtm, "CSS", onyx_core::fonts::Text::Caption));
        code.addArrangedSubview(&css_scroll);
        code.addArrangedSubview(&label(mtm, "Script", onyx_core::fonts::Text::Caption));
        code.addArrangedSubview(&script_scroll);
        code.addArrangedSubview(&script_on);

        // Zap tab.
        let zap = button(mtm, &t, "Zap elements", || with_editor(|e| e.start_picker(picker_kind_zap())));
        let focus = button(mtm, &t, "Focus mode", || with_editor(|e| e.start_picker(picker_kind_focus())));
        let dissolve = switch(mtm, &t, "Dissolve on zap", boost.dissolve_on_zap, |v| act(Control::DissolveOnZap(v)));
        let anonymous = switch(mtm, &t, "Disable on anonymous content", boost.disable_on_anonymous, |v| act(Control::DisableOnAnonymous(v)));
        let lists = vstack(mtm, 4.0);
        let zaps = vstack(mtm, 8.0);
        let buttons = NSStackView::new(mtm);
        buttons.setSpacing(8.0);
        buttons.addArrangedSubview(&zap);
        buttons.addArrangedSubview(&focus);
        zaps.addArrangedSubview(&buttons);
        zaps.addArrangedSubview(&lists);
        zaps.addArrangedSubview(&row(mtm, "Dissolve", &dissolve));
        zaps.addArrangedSubview(&row(mtm, "Private", &anonymous));
        let private_hint = label(mtm, "Turn this Boost off in private windows.", onyx_core::fonts::Text::Caption);
        private_hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        zaps.addArrangedSubview(&private_hint);

        // Footer: share and load.
        let share = button(mtm, &t, "Share Boost…", || with_editor(Editor::share));
        let load = button(mtm, &t, "Load Boost…", || with_editor(Editor::load));
        let done = button(mtm, &t, "Done", || with_editor(Editor::close));
        done.setKeyEquivalent(&NSString::from_str("\r"));
        let footer = NSStackView::new(mtm);
        footer.setSpacing(8.0);
        for b in [&share, &load, &done] {
            footer.addArrangedSubview(b);
        }

        // Tab switcher.
        let pages: [Retained<NSStackView>; 4] = [colour, text, code, zaps];
        let tab_labels: Vec<Retained<NSString>> = TABS.iter().map(|l| NSString::from_str(l)).collect();
        // SAFETY: a plain segmented control; the target is bound below.
        let seg = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &NSArray::from_retained_slice(&tab_labels),
                NSSegmentSwitchTracking::SelectOne,
                None,
                None,
                mtm,
            )
        };
        seg.setSelectedSegment(0);
        seg.setAccessibilityLabel(Some(&NSString::from_str("Boost editor section")));
        let shown: Vec<Retained<NSStackView>> = pages.to_vec();
        for (i, p) in shown.iter().enumerate() {
            p.setHidden(i != 0);
        }
        t.bind(&seg, move |c| {
            if let Some(s) = c.downcast_ref::<NSSegmentedControl>() {
                for (i, p) in shown.iter().enumerate() {
                    p.setHidden(i as isize != s.selectedSegment());
                }
            }
        });

        let main = vstack(mtm, 10.0);
        main.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 12.0, left: 12.0, bottom: 12.0, right: 12.0 });
        main.addArrangedSubview(&header);
        main.addArrangedSubview(&seg);
        for p in &pages {
            main.addArrangedSubview(p);
        }
        main.addArrangedSubview(&footer);
        main.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, 10.0)));
        let height = main.fittingSize().height.max(360.0);

        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, height));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::UtilityWindow,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(&format!("Boost for {}", boost.host)));
        panel.setFloatingPanel(true);
        // SAFETY: the panel is kept by the editor, not released on close.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setContentView(Some(&main));
        panel.setAccessibilityLabel(Some(&NSString::from_str("Boost editor")));
        let parent = cx.window.frame();
        panel.setFrameTopLeftPoint(NSPoint::new(
            parent.origin.x + 24.0,
            parent.origin.y + parent.size.height - 96.0,
        ));

        let on_undo: Handler = Rc::default();
        let on_close: Handler = Rc::default();
        let delegate = {
            let this = Delegate::alloc(mtm).set_ivars(Parts {
                undo: NSUndoManager::new(mtm),
                on_undo: on_undo.clone(),
                on_close: on_close.clone(),
            });
            // SAFETY: NSObject's designated initialiser.
            let d: Retained<Delegate> = unsafe { msg_send![super(this), init] };
            d
        };
        panel.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

        let editor = Rc::new(Editor {
            window_id,
            panel,
            boost: RefCell::new(boost),
            history: RefCell::default(),
            gate: RefCell::default(),
            generation: Cell::new(0),
            w: Widgets {
                enabled, tint, strength, brightness, contrast, saturation, invert, size, case, font,
                css, script, script_on, anonymous, dissolve, lists,
            },
            _targets: (t, tt, delegate),
            _script_text: tt2,
        });
        // Held by the delegate only through the editor's own thread-local, never strongly.
        let me = Rc::downgrade(&editor);
        *on_undo.borrow_mut() = Some(Rc::new({
            let me = me.clone();
            move || {
                if let Some(e) = me.upgrade() {
                    e.restore();
                }
            }
        }));
        *on_close.borrow_mut() = Some(Rc::new(move || {
            if let Some(e) = me.upgrade() {
                e.finish();
            }
        }));
        editor.refresh_lists();
        editor
    }
}

fn picker_kind_zap() -> super::zap::Kind {
    super::zap::Kind::Zap
}

fn picker_kind_focus() -> super::zap::Kind {
    super::zap::Kind::Focus
}

fn with_editor(f: impl FnOnce(&Editor)) {
    if let Some(e) = current() {
        f(&e);
    }
}

/// A control changed: one undo step.
fn act(c: Control) {
    with_editor(|e| e.edit(c));
}

// MARK: - Behaviour

impl Editor {
    fn cx(&self) -> Option<Rc<AppContext>> {
        find(self.window_id).map(|b| b.cx.clone())
    }

    pub fn boost(&self) -> Boost {
        self.boost.borrow().clone()
    }

    fn edit(&self, c: Control) {
        let before = self.boost();
        apply(&mut self.boost.borrow_mut(), c);
        if *self.boost.borrow() == before {
            return;
        }
        self.record(before);
    }

    /// Records `before` as an undo step and schedules the save and live apply.
    fn record(&self, before: Boost) {
        self.history.borrow_mut().record(before);
        self.register_undo();
        self.schedule();
    }

    fn register_undo(&self) {
        let d = &self._targets.2;
        // SAFETY: the delegate is the undo target and outlives the registration.
        unsafe {
            d.ivars().undo.registerUndoWithTarget_selector_object(d, sel!(undoEdit:), None);
        }
    }

    /// Undo or redo, whichever the undo manager is doing.
    fn restore(&self) {
        let um = &self._targets.2.ivars().undo;
        let now = self.boost();
        let back = if um.isRedoing() {
            self.history.borrow_mut().redo(&now)
        } else {
            self.history.borrow_mut().undo(&now)
        };
        let Some(b) = back else { return };
        *self.boost.borrow_mut() = b;
        self.register_undo();
        self.sync_widgets();
        self.schedule();
    }

    fn schedule(&self) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        let id = self.boost.borrow().id;
        let _ = DispatchQueue::main().after(
            DispatchTime::try_from(Duration::from_millis(150)).expect("a small duration"),
            move || {
                if let Some(e) = current().filter(|e| e.generation.get() == g && e.boost.borrow().id == id) {
                    e.commit();
                }
            },
        );
    }

    /// Saves and shows the Boost on the page.
    fn commit(&self) {
        let Some(cx) = self.cx() else { return };
        let b = self.boost();
        {
            let st = store(&cx);
            let mut st = st.borrow_mut();
            if !matches!(st.update(b), Ok(true)) {
                return;
            }
            if let Err(e) = st.save() {
                eprintln!("onyx: couldn't save Boosts: {e}");
            }
        }
        crate::features::settings_ui::broadcast(&cx, "boosts.changed");
    }

    fn shuffle(&self) {
        let before = self.boost();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        self.boost.borrow_mut().shuffle(seed);
        self.record(before);
        self.sync_widgets();
    }

    fn reset_visuals(&self) {
        let before = self.boost();
        self.boost.borrow_mut().reset_visuals();
        self.record(before);
        self.sync_widgets();
    }

    /// Enabling the script asks first; the warning is shown once per editor.
    fn set_script(&self, on: bool) {
        let before = self.boost();
        let enabled = if !on {
            self.boost.borrow_mut().script_enabled = false;
            false
        } else if self.gate.borrow().needs_warning() {
            // A sheet on the editor: the switch follows the answer (`script_answered`).
            self.ask_script_warning();
            return;
        } else {
            let b = &mut *self.boost.borrow_mut();
            self.gate.borrow_mut().enable(b, false)
        };
        self.w.script.setEditable(enabled);
        self.w.script_on.setState(if enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        if self.boost() != before {
            self.record(before);
        }
    }

    /// The sheet's answer: enable the script only when it was accepted.
    fn script_answered(&self, accepted: bool) {
        let before = self.boost();
        let enabled = {
            let b = &mut *self.boost.borrow_mut();
            self.gate.borrow_mut().enable(b, accepted)
        };
        self.w.script.setEditable(enabled);
        self.w.script_on.setState(if enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        if self.boost() != before {
            self.record(before);
        }
    }

    fn ask_script_warning(&self) {
        let mtm = self.panel.mtm();
        let alert = objc2_app_kit::NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Turn on this script?"));
        alert.setInformativeText(&NSString::from_str(SCRIPT_WARNING));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        alert.addButtonWithTitle(&NSString::from_str("Turn on"));
        crate::features::window::sheet::alert_on(&alert, &self.panel, |response| {
            if let Some(e) = current() {
                e.script_answered(response == objc2_app_kit::NSAlertSecondButtonReturn);
            }
        });
    }

    /// Puts the model's values back in the controls (after undo, shuffle, reset).
    fn sync_widgets(&self) {
        let b = self.boost();
        let w = &self.w;
        let on = |v: bool| if v { NSControlStateValueOn } else { NSControlStateValueOff };
        w.enabled.setState(on(b.is_enabled));
        w.tint.setColor(&color_of(if b.tint.is_empty() { "#808080" } else { &b.tint }));
        w.strength.setDoubleValue(b.tint_strength);
        w.brightness.setDoubleValue(b.brightness);
        w.contrast.setDoubleValue(b.contrast);
        w.saturation.setDoubleValue(b.saturation);
        w.invert.setState(on(b.dark_page));
        w.size.setDoubleValue(b.size);
        w.case.setSelectedSegment(CASES.iter().position(|(c, _)| *c == b.text_case).unwrap_or(0) as isize);
        w.font.setStringValue(&NSString::from_str(&b.font_family));
        w.css.setString(&NSString::from_str(&b.css));
        w.script.setString(&NSString::from_str(&b.script));
        w.script.setEditable(b.script_enabled);
        w.script_on.setState(on(b.script_enabled));
        w.anonymous.setState(on(b.disable_on_anonymous));
        w.dissolve.setState(on(b.dissolve_on_zap));
        self.refresh_lists();
    }

    /// Rebuilds the zapped and focus lists, each row with a remove button.
    pub fn refresh_lists(&self) {
        let mtm = self.panel.mtm();
        let lists = &self.w.lists;
        for v in lists.arrangedSubviews().iter() {
            lists.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let b = self.boost();
        for (kind, items, title) in [
            (super::zap::Kind::Zap, &b.zaps, "Zapped"),
            (super::zap::Kind::Focus, &b.focus, "Focus"),
        ] {
            if items.is_empty() {
                continue;
            }
            lists.addArrangedSubview(&label(mtm, title, onyx_core::fonts::Text::Caption));
            for (i, sel) in items.iter().enumerate() {
                let r = NSStackView::new(mtm);
                r.setSpacing(6.0);
                let shown: String = sel.chars().take(34).collect();
                let l = label(mtm, &shown, onyx_core::fonts::Text::Caption);
                l.setToolTip(Some(&NSString::from_str(sel)));
                r.addArrangedSubview(&l);
                let name = format!("Remove {sel}");
                // SAFETY: a plain push button; the target is bound below.
                let x = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Remove"), None, None, mtm) };
                x.setAccessibilityLabel(Some(&NSString::from_str(&name)));
                self._targets.0.bind(&x, move |_| with_editor(|e| e.remove_item(kind, i)));
                r.addArrangedSubview(&x);
                lists.addArrangedSubview(&r);
            }
        }
    }

    fn remove_item(&self, kind: super::zap::Kind, i: usize) {
        let before = self.boost();
        if super::zap::remove(&mut self.boost.borrow_mut(), kind, i) {
            self.record(before);
            self.refresh_lists();
        }
    }

    /// Adds a picked selector (from the picker). Returns whether the Boost changed.
    pub fn add_pick(&self, kind: super::zap::Kind, selector: &str) -> bool {
        let before = self.boost();
        let changed = super::zap::add(&mut self.boost.borrow_mut(), kind, selector);
        if changed {
            self.record(before);
            self.refresh_lists();
        }
        changed
    }

    /// Takes back the newest zap (the Zap bar's Undo).
    pub fn undo_zap(&self) {
        let before = self.boost();
        if super::zap::undo_last(&mut self.boost.borrow_mut()).is_some() {
            self.record(before);
            self.refresh_lists();
        }
    }

    fn start_picker(&self, kind: super::zap::Kind) {
        picker::start(self.window_id, self.boost(), kind);
    }

    fn share(&self) {
        let Some(cx) = self.cx() else { return };
        self.commit();
        share_file::share(&cx, &self.panel, self.boost());
    }

    fn load(&self) {
        let Some(cx) = self.cx() else { return };
        share_file::load(&cx);
    }

    pub fn close(&self) {
        self.panel.close();
    }

    /// The panel closed: save, stop any picker, forget the editor.
    fn finish(&self) {
        picker::stop();
        self.commit();
        OPEN.with(|o| {
            if o.borrow().as_ref().is_some_and(|e| std::ptr::eq(&**e, self)) {
                *o.borrow_mut() = None;
            }
        });
    }
}

/// Whether `text` is the case control's label for `case` (for tests of the segment order).
#[cfg(test)]
pub fn case_label(case: onyx_tweaks::boost::TextCase) -> &'static str {
    CASES.iter().find(|(c, _)| *c == case).map_or("", |(_, l)| l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_tweaks::boost::TextCase;

    #[test]
    fn case_segments_are_in_order() {
        assert_eq!(case_label(TextCase::None), "None");
        assert_eq!(case_label(TextCase::Capitalize), "Title");
    }
}
