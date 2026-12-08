//! Find in page: the search session (pure, tested with a fake page) and the overlay bar at
//! the top right of the page area.

use std::cell::{Cell, RefCell};
use onyx_core::fonts::{Text, Weight};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
    NSAccessibilityPostNotificationWithUserInfo, NSAutoresizingMaskOptions, NSBox, NSBoxType,
    NSButton, NSColor, NSControl, NSControlTextEditingDelegate, NSImage, NSLayoutAttribute,
    NSSearchField, NSSearchFieldDelegate, NSStackView, NSTextFieldDelegate, NSTextField, NSTextView, NSTitlePosition, NSView,
    NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use onyx_engine::caps::PageFind;
use onyx_privacy::find::{FindState, MAX_MATCHES, counter_text};
use uuid::Uuid;

use crate::context::AppContext;

pub const FIND: &str = "privacy.find";
pub const FIND_NEXT: &str = "privacy.find_next";
pub const FIND_PREVIOUS: &str = "privacy.find_previous";
pub const FIND_CLOSE: &str = "privacy.find_close";
/// Typing waits this long for another key before searching.
const DEBOUNCE_MS: u64 = 120;

/// (action, menu title, key, shift) for the Edit menu; all use Command.
pub const SHORTCUTS: [(&str, &str, &str, bool); 3] = [
    (FIND, "Find in page…", "f", false),
    (FIND_NEXT, "Find next", "g", false),
    (FIND_PREVIOUS, "Find previous", "g", true),
];

/// Hands out a token per keystroke; only the newest token may search.
#[derive(Debug, Default)]
pub struct Debounce(u64);

impl Debounce {
    pub fn push(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
    pub fn is_current(&self, token: u64) -> bool {
        self.0 == token
    }
}

/// One window's find bar: the tab it is open for, the query and its counter.
#[derive(Debug, Default)]
pub struct Session {
    pub state: FindState,
    pub tab: Option<Uuid>,
    pub debounce: Debounce,
}

impl Session {
    pub fn open(&mut self, tab: Uuid) {
        self.tab = Some(tab);
    }

    /// Closes the bar; true when it was open.
    pub fn close(&mut self) -> bool {
        self.state = FindState::default();
        self.debounce.push();
        self.tab.take().is_some()
    }

    /// The selected tab changed: the bar belongs to one tab, so it closes. True when it did.
    pub fn on_tab_changed(&mut self, selected: Option<Uuid>) -> bool {
        self.tab.is_some() && self.tab != selected && self.close()
    }

    /// A tab navigated: its highlights are gone, so its bar closes. True when it did.
    pub fn on_navigation(&mut self, tab: Uuid) -> bool {
        self.tab == Some(tab) && self.close()
    }

    pub fn query_changed(&mut self, q: &str) -> u64 {
        self.state.set_query(q);
        self.debounce.push()
    }
}

type Shared = Rc<RefCell<Session>>;

/// Counts and selects the first match for the current query, if `token` is still the newest.
pub fn run_search(s: &Shared, token: u64, page: Rc<dyn PageFind>, update: Rc<dyn Fn()>) {
    let query = {
        let s = s.borrow();
        if !s.debounce.is_current(token) {
            return;
        }
        s.state.query.clone()
    };
    if query.is_empty() {
        page.clear_find();
        update();
        return;
    }
    let (s2, page2, q2) = (s.clone(), page.clone(), query.clone());
    page.count_matches(
        &query,
        MAX_MATCHES,
        Box::new(move |n| {
            if !s2.borrow().debounce.is_current(token) {
                return;
            }
            s2.borrow_mut().state.set_result(n, n >= MAX_MATCHES);
            if n > 0 {
                page2.find(&q2, false, true, Box::new(|_| {}));
            } else {
                page2.clear_find();
            }
            update();
        }),
    );
}

/// Selects the next or previous match and moves the counter.
pub fn step(s: &Shared, backwards: bool, page: &Rc<dyn PageFind>, update: &Rc<dyn Fn()>) {
    let query = s.borrow().state.query.clone();
    if query.is_empty() || s.borrow().state.count == 0 {
        return;
    }
    page.find(&query, backwards, true, Box::new(|_| {}));
    {
        let mut s = s.borrow_mut();
        if backwards {
            s.state.previous();
        } else {
            s.state.next();
        }
    }
    update();
}

/// The bar's accessibility labels, in layout order.
pub const LABELS: [&str; 4] = ["Find in page", "Previous match", "Next match", "Close find bar"];

// ---- AppKit ----------------------------------------------------------------------------

define_class!(
    /// Covers the page area but lets every click through except those on the bar.
    // SAFETY: NSView may be subclassed; this class has no ivars and no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxPassThroughView"]
    pub struct PassThrough;

    impl PassThrough {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: calls the superclass implementation with the same argument.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            let me: &NSView = self;
            hit.filter(|v| !std::ptr::eq(&**v, me))
        }
    }
);

impl PassThrough {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: NSRect::ZERO] }
    }
}

#[derive(Default)]
struct TargetIvars {
    window: Cell<u64>,
}

define_class!(
    /// Target of the bar's controls and delegate of its search field.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFindTarget"]
    #[ivars = TargetIvars]
    struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the signature matches NSControlTextEditingDelegate.
    unsafe impl NSControlTextEditingDelegate for Target {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, _c: &NSControl, _t: &NSTextView, command: Sel) -> bool {
            let action = if command == sel!(cancelOperation:) {
                Some(FIND_CLOSE)
            } else if command == sel!(insertNewline:) {
                Some(FIND_NEXT)
            } else if command == sel!(insertNewlineIgnoringFieldEditor:) {
                Some(FIND_PREVIOUS)
            } else {
                None
            };
            if let Some(a) = action {
                self.fire(a);
            }
            action.is_some()
        }
    }

    // SAFETY: no methods are implemented.
    unsafe impl NSTextFieldDelegate for Target {}
    // SAFETY: no methods are implemented.
    unsafe impl NSSearchFieldDelegate for Target {}

    impl Target {
        #[unsafe(method(queryChanged:))]
        fn query_changed(&self, _s: Option<&AnyObject>) {
            super::with_ui(self.ivars().window.get(), |ui| ui.find.query_changed());
        }
        #[unsafe(method(nextMatch:))]
        fn next_match(&self, _s: Option<&AnyObject>) {
            self.fire(FIND_NEXT);
        }
        #[unsafe(method(previousMatch:))]
        fn previous_match(&self, _s: Option<&AnyObject>) {
            self.fire(FIND_PREVIOUS);
        }
        #[unsafe(method(closeBar:))]
        fn close_bar(&self, _s: Option<&AnyObject>) {
            self.fire(FIND_CLOSE);
        }
    }
);

impl Target {
    fn fire(&self, action: &str) {
        if let Some(b) = crate::features::window::find(self.ivars().window.get()) {
            crate::features::dispatch_action(&b.cx, action);
        }
    }
}

/// One window's find bar.
pub struct FindUi {
    pub container: Retained<PassThrough>,
    bar: Retained<NSBox>,
    field: Retained<NSSearchField>,
    counter: Retained<NSTextField>,
    pub session: Shared,
    window: u64,
    _target: Retained<Target>,
}

impl FindUi {
    pub fn new(cx: &AppContext, window: u64) -> FindUi {
        let mtm = cx.mtm;
        let target = Target::alloc(mtm).set_ivars(TargetIvars { window: Cell::new(window) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let obj: &AnyObject = &target;

        let field = NSSearchField::new(mtm);
        field.setPlaceholderString(Some(&NSString::from_str("Find in page")));
        field.setAccessibilityLabel(Some(&NSString::from_str(LABELS[0])));
        field.setFont(Some(&cx.typography.font(Text::Body, Weight::Regular)));
        field.widthAnchor().constraintEqualToConstant(200.0).setActive(true);
        // SAFETY: `Target` implements the selectors and the delegate protocol, and `FindUi`
        // keeps it alive for as long as the field.
        unsafe {
            field.setTarget(Some(obj));
            field.setAction(Some(sel!(queryChanged:)));
            field.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*target)));
        }
        let counter = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        counter.setFont(Some(&cx.typography.font(Text::Label, Weight::Regular)));
        counter.setTextColor(Some(&NSColor::secondaryLabelColor()));
        counter.widthAnchor().constraintEqualToConstant(96.0).setActive(true);
        counter.setAccessibilityLabel(Some(&NSString::from_str("Match count")));

        let symbol = |name: &str, label: &str, action| {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(name),
                Some(&NSString::from_str(label)),
            );
            // SAFETY: `Target` implements the action and `FindUi` keeps it alive.
            let b = unsafe {
                match &image {
                    Some(i) => NSButton::buttonWithImage_target_action(i, Some(obj), Some(action), mtm),
                    None => NSButton::buttonWithTitle_target_action(&NSString::from_str(label), Some(obj), Some(action), mtm),
                }
            };
            b.setBordered(false);
            b.setAccessibilityLabel(Some(&NSString::from_str(label)));
            b
        };
        let previous = symbol("chevron.up", LABELS[1], sel!(previousMatch:));
        let next = symbol("chevron.down", LABELS[2], sel!(nextMatch:));
        // SAFETY: as above.
        let done = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Done"), Some(obj), Some(sel!(closeBar:)), mtm) };
        done.setAccessibilityLabel(Some(&NSString::from_str(LABELS[3])));

        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        stack.setAlignment(NSLayoutAttribute::CenterY);
        stack.setSpacing(8.0);
        for v in [&*field as &NSView, &counter, &previous, &next, &done] {
            stack.addArrangedSubview(v);
        }
        stack.setFrame(NSRect::new(NSPoint::new(10.0, 4.0), NSSize::new(440.0, 28.0)));

        let bar = NSBox::new(mtm);
        bar.setBoxType(NSBoxType::Custom);
        bar.setTitlePosition(NSTitlePosition::NoTitle);
        bar.setCornerRadius(8.0);
        bar.setBorderWidth(1.0);
        bar.setBorderColor(&NSColor::separatorColor());
        bar.setFillColor(&NSColor::windowBackgroundColor());
        bar.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(460.0, 36.0)));
        bar.setContentView(Some(&stack));
        bar.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        bar.setHidden(true);
        bar.setAccessibilityLabel(Some(&NSString::from_str("Find in page")));

        let container = PassThrough::new(mtm);
        container.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        container.addSubview(&bar);
        FindUi { container, bar, field, counter, session: Rc::default(), window, _target: target }
    }

    pub fn is_open(&self) -> bool {
        self.session.borrow().tab.is_some()
    }

    pub fn open(&self, tab: Uuid) {
        self.session.borrow_mut().open(tab);
        // The overlay was sized once, at install; fit it to the page area as it is now so the
        // bar lands inside the window.
        // SAFETY: a plain getter on a main-thread view.
        if let Some(parent) = unsafe { self.container.superview() } {
            self.container.setFrame(parent.bounds());
        }
        let bounds = self.container.bounds();
        let size = self.bar.frame().size;
        self.bar.setFrameOrigin(NSPoint::new(
            (bounds.size.width - size.width - 12.0).max(0.0),
            (bounds.size.height - size.height - 12.0).max(0.0),
        ));
        self.bar.setHidden(false);
        if let Some(w) = self.field.window() {
            w.makeFirstResponder(Some(&self.field));
        }
        // SAFETY: selectText on the main thread; the sender is unused.
        unsafe { self.field.selectText(None) };
    }

    /// Opens the bar with `text` already searched for.
    pub fn open_with(&self, tab: Uuid, text: &str) {
        self.open(tab);
        self.field.setStringValue(&NSString::from_str(text));
        // The field's editor selects its text on focus; typing on goes after it.
        if let Some(editor) = self.field.currentEditor() {
            let end = text.encode_utf16().count();
            editor.setSelectedRange(objc2_foundation::NSRange::new(end, 0));
        }
        self.query_changed();
    }

    /// What the field holds.
    pub fn query(&self) -> String {
        self.field.stringValue().to_string()
    }

    /// Hides the bar and drops the page's highlight.
    pub fn close(&self, page: Option<&dyn PageFind>) {
        if self.session.borrow_mut().close()
            && let Some(p) = page
        {
            p.clear_find();
        }
        self.hide();
        if let Some(b) = crate::features::window::browser() {
            b.focus_page();
        }
    }

    /// Hides the bar without touching a page (the tab it was for is gone or changed).
    pub fn hide(&self) {
        self.bar.setHidden(true);
        self.field.setStringValue(&NSString::from_str(""));
        self.counter.setStringValue(&NSString::from_str(""));
    }

    fn update_counter(&self) {
        let text = counter_text(&self.session.borrow().state);
        if self.counter.stringValue().to_string() == text {
            return;
        }
        self.counter.setStringValue(&NSString::from_str(&text));
        self.announce(&text);
    }

    /// Asks VoiceOver to read the counter.
    fn announce(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let value = NSString::from_str(text);
        let value: &AnyObject = &value;
        // SAFETY: immutable extern statics; the dictionary maps the announcement key to a string.
        unsafe {
            let info = NSDictionary::from_slices(&[NSAccessibilityAnnouncementKey], &[value]);
            NSAccessibilityPostNotificationWithUserInfo(
                &self.counter,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    }

    /// The field's text changed: search after the debounce, if no key follows.
    pub fn query_changed(&self) {
        let q = self.field.stringValue().to_string();
        let token = self.session.borrow_mut().query_changed(&q);
        self.update_counter();
        let id = self.window;
        let when = DispatchTime::try_from(Duration::from_millis(DEBOUNCE_MS)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            super::with_ui(id, |ui| {
                if let Some(page) = super::shown_page_of(id) {
                    let me = ui.clone();
                    run_search(&ui.find.session, token, page, Rc::new(move || me.find.update_counter()));
                }
            })
        });
    }

    pub fn step(&self, backwards: bool, page: Rc<dyn PageFind>, ui: Rc<super::WindowUi>) {
        step(&self.session, backwards, &page, &(Rc::new(move || ui.find.update_counter()) as Rc<dyn Fn()>));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        counts: RefCell<Vec<String>>,
        finds: RefCell<Vec<(String, bool)>>,
        clears: Cell<u32>,
        matches: Cell<usize>,
    }
    impl PageFind for Fake {
        fn find(&self, q: &str, backwards: bool, _wrap: bool, done: Box<dyn FnOnce(onyx_engine::caps::FindOutcome)>) {
            self.finds.borrow_mut().push((q.into(), backwards));
            done(onyx_engine::caps::FindOutcome { matched: true })
        }
        fn clear_find(&self) {
            self.clears.set(self.clears.get() + 1)
        }
        fn count_matches(&self, q: &str, _max: usize, done: Box<dyn FnOnce(usize)>) {
            self.counts.borrow_mut().push(q.into());
            done(self.matches.get())
        }
    }

    fn session() -> (Shared, Rc<Fake>, Rc<dyn PageFind>) {
        let fake = Rc::new(Fake { matches: Cell::new(12), ..Fake::default() });
        (Shared::default(), fake.clone(), fake)
    }

    #[test]
    fn debounce_runs_last_query_only() {
        let (s, fake, page) = session();
        let update: Rc<dyn Fn()> = Rc::new(|| {});
        let tokens: Vec<u64> = ["a", "ab", "abc"].iter().map(|q| s.borrow_mut().query_changed(q)).collect();
        for t in tokens {
            run_search(&s, t, page.clone(), update.clone());
        }
        assert_eq!(*fake.counts.borrow(), ["abc"]);
        assert_eq!(counter_text(&s.borrow().state), "1 of 12");
    }

    #[test]
    fn empty_query_clears_highlights_without_searching() {
        let (s, fake, page) = session();
        let t = s.borrow_mut().query_changed("");
        run_search(&s, t, page, Rc::new(|| {}));
        assert!(fake.counts.borrow().is_empty());
        assert_eq!(fake.clears.get(), 1);
    }

    #[test]
    fn find_closes_on_tab_change_and_navigation() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut s = Session::default();
        s.open(a);
        assert!(!s.on_tab_changed(Some(a)));
        assert!(s.on_tab_changed(Some(b)) && s.tab.is_none());
        s.open(a);
        assert!(!s.on_navigation(b));
        assert!(s.on_navigation(a) && s.tab.is_none());
        assert!(!s.on_navigation(a));
    }

    #[test]
    fn stepping_moves_the_counter_and_asks_the_page() {
        let (s, fake, page) = session();
        let t = s.borrow_mut().query_changed("x");
        let update: Rc<dyn Fn()> = Rc::new(|| {});
        run_search(&s, t, page.clone(), update.clone());
        step(&s, true, &page, &update);
        assert_eq!(counter_text(&s.borrow().state), "12 of 12");
        assert_eq!(fake.finds.borrow().last(), Some(&("x".to_owned(), true)));
        // No matches: nothing to step.
        fake.matches.set(0);
        let t = s.borrow_mut().query_changed("y");
        run_search(&s, t, page.clone(), update.clone());
        let before = fake.finds.borrow().len();
        step(&s, false, &page, &update);
        assert_eq!(fake.finds.borrow().len(), before);
    }

    #[test]
    fn shortcut_actions_map() {
        assert_eq!(SHORTCUTS[0], ("privacy.find", "Find in page…", "f", false));
        assert_eq!(SHORTCUTS[1].2, "g");
        assert!(SHORTCUTS[2].3);
        assert_eq!(LABELS[0], "Find in page");
    }
}
