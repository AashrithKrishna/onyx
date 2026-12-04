//! The browser window: toolbar, address field, sidebar, web view and error panel.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezelStyle, NSButton,
    NSColor, NSFont, NSFontAttributeName, NSFontManager, NSFontTraitMask, NSImage,
    NSLayoutAttribute, NSLayoutConstraintOrientation, NSSplitViewController, NSSplitViewItem,
    NSStackView, NSStackViewGravity, NSTextField, NSToolbar, NSToolbarDelegate, NSToolbarItem,
    NSToolbarItemIdentifier, NSUserInterfaceLayoutOrientation, NSView, NSViewController, NSWindow,
    NSWindowStyleMask, NSWindowTitleVisibility, NSWindowToolbarStyle,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSDictionary, NSMutableAttributedString, NSNotification, NSPoint,
    NSRect, NSSize, NSString, ns_string,
};
use onyx_browser::{Controller, Event};
use onyx_core::model::SidebarSection;
use onyx_core::url_input::{Navigation, RefusalReason, display, interpret};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{WebKitPage, private};
use onyx_settings::Registry as Settings;
use url::Url;
use uuid::Uuid;

use crate::sidebar::Sidebar;

const SEARCH_TEMPLATE: &str = "https://www.google.com/search?q={q}";
const FIELD_SIZE: f64 = 13.0;
const TOOLBAR_ITEMS: [&str; 4] = ["back", "forward", "reload", "address"];

/// Interface fonts, from the `ui.font` setting. Step 10's font picker changes this setting.
pub struct Typography {
    family: String,
}

impl Typography {
    pub fn from_settings(settings: &mut Settings) -> Self {
        let key = settings.register(
            "ui.font",
            "system".to_string(),
            "Interface font",
            &["font", "typeface"],
        );
        Self {
            family: settings.get(&key),
        }
    }

    pub fn font(&self, size: f64, bold: bool) -> Retained<NSFont> {
        let custom = (self.family != "system")
            .then(|| NSFont::fontWithName_size(&NSString::from_str(&self.family), size))
            .flatten();
        match (custom, bold) {
            (Some(f), false) => f,
            (Some(f), true) => {
                NSFontManager::sharedFontManager(MainThreadMarker::new().expect("main thread"))
                    .convertFont_toHaveTrait(&f, NSFontTraitMask::BoldFontMask)
            }
            (None, false) => NSFont::systemFontOfSize(size),
            (None, true) => NSFont::boldSystemFontOfSize(size),
        }
    }
}

thread_local! {
    static BROWSER: RefCell<Option<Rc<Browser>>> = const { RefCell::new(None) };
}

/// The open browser window, if any.
pub fn browser() -> Option<Rc<Browser>> {
    BROWSER.with(|b| b.borrow().clone())
}

pub struct Browser {
    window: Retained<NSWindow>,
    page: WebKitPage,
    actions: Retained<Actions>,
    field: Retained<AddressField>,
    back: Retained<NSButton>,
    forward: Retained<NSButton>,
    reload: Retained<NSButton>,
    notice: Retained<NSTextField>,
    error: Retained<NSStackView>,
    error_reason: Retained<NSTextField>,
    banner: Retained<NSTextField>,
    toast: Retained<NSTextField>,
    split: Retained<NSSplitViewController>,
    sidebar: Sidebar,
    controller: Rc<RefCell<Controller>>,
    typography: Typography,
    current: RefCell<Option<Url>>,
    title: RefCell<String>,
    /// The tab whose page the web view shows.
    shown: Cell<Option<Uuid>>,
    /// Cmd-T was pressed: the next address entered opens a new tab.
    new_tab: Cell<bool>,
    failed: RefCell<Option<Url>>,
    warmed: Cell<bool>,
}

impl Browser {
    pub fn open(
        mtm: MainThreadMarker,
        typography: Typography,
        controller: Rc<RefCell<Controller>>,
    ) -> Rc<Browser> {
        let actions = Actions::new(mtm);
        let target: &AnyObject = &actions;
        let button = |symbol: &NSString, label: &NSString, action| {
            let image =
                NSImage::imageWithSystemSymbolName_accessibilityDescription(symbol, Some(label))
                    .expect("SF Symbol exists");
            // SAFETY: `Actions` implements the action selector and outlives the button.
            let b = unsafe {
                NSButton::buttonWithImage_target_action(&image, Some(target), Some(action), mtm)
            };
            b.setBezelStyle(NSBezelStyle::Toolbar);
            b.setAccessibilityLabel(Some(label));
            b
        };
        let back = button(
            ns_string!("chevron.left"),
            ns_string!("Back"),
            sel!(goBack:),
        );
        let forward = button(
            ns_string!("chevron.right"),
            ns_string!("Forward"),
            sel!(goForward:),
        );
        let reload = button(
            ns_string!("arrow.clockwise"),
            ns_string!("Reload"),
            sel!(reload:),
        );
        back.setEnabled(false);
        forward.setEnabled(false);

        let field = AddressField::new(mtm);
        field.setFont(Some(&typography.font(FIELD_SIZE, false)));
        field.setPlaceholderString(Some(ns_string!("Search or enter address")));
        field.setAccessibilityLabel(Some(ns_string!("Address")));
        // SAFETY: as for the buttons.
        unsafe {
            field.setTarget(Some(target));
            field.setAction(Some(sel!(addressEntered:)));
        }
        let width = field.widthAnchor();
        width
            .constraintGreaterThanOrEqualToConstant(240.0)
            .setActive(true);
        width
            .constraintLessThanOrEqualToConstant(900.0)
            .setActive(true);
        let preferred = width.constraintEqualToConstant(900.0);
        preferred.setPriority(250.0);
        preferred.setActive(true);

        let page = WebKitPage::new(mtm);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1280.0, 800.0));
        let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;
        let web = page.ns_view();
        web.setFrame(frame);
        web.setAutoresizingMask(fill);
        content.addSubview(&web);

        let heading = NSTextField::labelWithString(ns_string!("Can't open this page"), mtm);
        heading.setFont(Some(&typography.font(20.0, true)));
        let error_reason = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        error_reason.setFont(Some(&typography.font(13.0, false)));
        error_reason.setPreferredMaxLayoutWidth(480.0);
        // SAFETY: as for the toolbar buttons.
        let try_again = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("Try again"),
                Some(target),
                Some(sel!(tryAgain:)),
                mtm,
            )
        };
        try_again.setFont(Some(&typography.font(13.0, false)));
        let error = NSStackView::new(mtm);
        error.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        error.setAlignment(NSLayoutAttribute::CenterX);
        error.setSpacing(12.0);
        for view in [&*heading as &NSView, &error_reason, &try_again] {
            error.addView_inGravity(view, NSStackViewGravity::Center);
        }
        error.setHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Vertical);
        error.setFrame(frame);
        error.setAutoresizingMask(fill);
        error.setHidden(true);
        content.addSubview(&error);

        let notice = NSTextField::labelWithString(
            ns_string!("Can't open javascript: links from the address bar."),
            mtm,
        );
        notice.setFont(Some(&typography.font(13.0, false)));
        notice.setDrawsBackground(true);
        notice.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
        notice.setFrame(NSRect::new(
            NSPoint::new(12.0, 800.0 - 28.0),
            NSSize::new(1256.0, 20.0),
        ));
        notice.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        notice.setHidden(true);
        content.addSubview(&notice);

        let banner = NSTextField::labelWithString(
            ns_string!(
                "Couldn't save your tabs. Changes are kept in memory until saving works again."
            ),
            mtm,
        );
        banner.setFont(Some(&typography.font(13.0, false)));
        banner.setDrawsBackground(true);
        banner.setBackgroundColor(Some(&NSColor::systemYellowColor()));
        banner.setTextColor(Some(&NSColor::blackColor()));
        banner.setFrame(NSRect::new(
            NSPoint::new(0.0, 800.0 - 20.0),
            NSSize::new(1280.0, 20.0),
        ));
        banner.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        banner.setHidden(true);
        content.addSubview(&banner);

        let toast = NSTextField::labelWithString(ns_string!(""), mtm);
        toast.setFont(Some(&typography.font(13.0, false)));
        toast.setDrawsBackground(true);
        toast.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
        toast.setFrame(NSRect::new(
            NSPoint::new(12.0, 12.0),
            NSSize::new(480.0, 20.0),
        ));
        toast.setHidden(true);
        content.addSubview(&toast);

        let sidebar = Sidebar::new(mtm, controller.clone(), &typography);
        let pane = |view: &NSView| {
            let vc = NSViewController::new(mtm);
            vc.setView(view);
            vc
        };
        let side = NSSplitViewItem::sidebarWithViewController(&pane(&sidebar.view()));
        side.setMinimumThickness(200.0);
        side.setMaximumThickness(420.0);
        side.setCanCollapse(true);
        let split = NSSplitViewController::new(mtm);
        split.addSplitViewItem(&side);
        split.addSplitViewItem(&NSSplitViewItem::splitViewItemWithViewController(&pane(
            &content,
        )));

        // SAFETY: standard NSWindow initialiser on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: the browser keeps the window alive; AppKit must not release it on close.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("Onyx"));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        window.setContentViewController(Some(&split));
        window.setContentSize(frame.size);
        split.splitView().setPosition_ofDividerAtIndex(260.0, 0);
        window.center();

        let this = Rc::new(Browser {
            window,
            page,
            actions,
            field,
            back,
            forward,
            reload,
            notice,
            error,
            error_reason,
            banner,
            toast,
            split,
            sidebar,
            controller,
            typography,
            current: RefCell::new(None),
            title: RefCell::new(String::new()),
            shown: Cell::new(None),
            new_tab: Cell::new(false),
            failed: RefCell::new(None),
            warmed: Cell::new(false),
        });
        BROWSER.with(|b| *b.borrow_mut() = Some(this.clone()));
        // Look the browser up on each event: the page owns the sink, so holding an Rc would leak.
        this.page.set_event_sink(Box::new(|event| {
            if let Some(b) = browser() {
                b.handle(event);
            }
        }));

        // Listeners run inside controller calls; defer so handlers can borrow the controller.
        this.controller.borrow_mut().subscribe(Box::new(|event| {
            let event = event.clone();
            DispatchQueue::main().exec_async(move || {
                if let Some(b) = browser() {
                    b.on_controller(event);
                }
            });
        }));
        this.sidebar.reload();
        this.show_selected();
        schedule_save_check();

        // The toolbar asks `Actions` for its items, which reads BROWSER, so it is attached last.
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!("onyx.main"));
        toolbar.setDelegate(Some(ProtocolObject::from_ref(&*this.actions)));
        this.window.setToolbar(Some(&toolbar));
        this.window.makeKeyAndOrderFront(None);
        this.focus_address();
        this
    }

    pub fn actions(&self) -> &Actions {
        &self.actions
    }

    /// Opens URLs from the system or a forwarding launch, each in a new tab.
    pub fn open_urls(&self, urls: &[String]) {
        for s in urls {
            if Url::parse(s).is_ok_and(|u| u.scheme() == "onyx") {
                // Declared so the OS routes it here; commands arrive with the command bar.
                eprintln!("onyx: ignoring command URL {s}");
                continue;
            }
            match interpret(s, SEARCH_TEMPLATE) {
                Navigation::Go(u) | Navigation::Search(u) => self.open_tab(u),
                Navigation::Refused(r) => eprintln!("onyx: refused to open {s:?}: {r:?}"),
            }
        }
        self.window.makeKeyAndOrderFront(None);
    }

    fn open_tab(&self, url: Url) {
        let result = self
            .controller
            .borrow_mut()
            .new_tab(url, "", SidebarSection::Tabs);
        if let Err(e) = result {
            eprintln!("onyx: couldn't open a tab: {e}");
        }
    }

    /// Cmd-T: the next address entered opens in a new tab.
    pub fn begin_new_tab(&self) {
        self.new_tab.set(true);
        self.field.setStringValue(ns_string!(""));
        self.focus_address();
    }

    /// Shows "Brought over N spaces and M tabs from Nook" for a few seconds.
    pub fn toast(&self, text: &str) {
        self.toast.setStringValue(&NSString::from_str(text));
        self.toast.sizeToFit();
        self.toast.setHidden(false);
        let when = DispatchTime::try_from(Duration::from_secs(6)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, || {
            if let Some(b) = browser() {
                b.toast.setHidden(true);
            }
        });
    }

    /// Writes any pending save now; called on quit.
    pub fn flush(&self) {
        self.controller.borrow().flush();
    }

    fn on_controller(&self, event: Event) {
        match event {
            Event::TreeChanged | Event::SpaceChanged(_) => self.sidebar.reload(),
            Event::SelectionChanged(_) => {
                self.sidebar.reload();
                self.show_selected();
            }
            // The save check hides the banner again once a write succeeds.
            Event::SaveFailed(e) => {
                eprintln!("onyx: saving tabs failed: {e}");
                self.banner.setHidden(false);
            }
        }
    }

    /// Loads the selected tab's page, unless the web view already shows it.
    fn show_selected(&self) {
        let c = self.controller.borrow();
        let selected = c.selected();
        if selected == self.shown.get() {
            return;
        }
        self.shown.set(selected);
        let url = selected.and_then(|id| {
            let open = c.device().open_pages.get(&id).map(|p| p.url.clone());
            open.or_else(|| c.tree().item(id)?.url().cloned())
        });
        drop(c);
        let url = url.unwrap_or_else(|| Url::parse("about:blank").expect("valid URL"));
        self.page.load(&url);
    }

    /// Records the page the selected tab committed.
    fn record_page(&self) {
        let Some(id) = self.shown.get() else { return };
        let Some(url) = self.current.borrow().clone() else {
            return;
        };
        if url.scheme() == "about" {
            return;
        }
        let title = self.title.borrow().clone();
        let _ = self.controller.borrow_mut().set_page(id, url, &title);
    }

    fn close_tab(&self) {
        let closed = self.controller.borrow_mut().close_selected();
        if closed.is_none() {
            self.window.performClose(None);
        }
    }

    fn submit(&self) {
        self.notice.setHidden(true);
        let new_tab = self.new_tab.replace(false) || self.shown.get().is_none();
        match interpret(&self.field.stringValue().to_string(), SEARCH_TEMPLATE) {
            Navigation::Go(u) | Navigation::Search(u) if new_tab => {
                self.open_tab(u);
                self.window.makeFirstResponder(Some(&self.page.ns_view()));
            }
            Navigation::Go(u) | Navigation::Search(u) => {
                self.page.load(&u);
                self.window.makeFirstResponder(Some(&self.page.ns_view()));
            }
            Navigation::Refused(RefusalReason::JavascriptScheme) => self.notice.setHidden(false),
            Navigation::Refused(RefusalReason::Empty) => {}
        }
    }

    fn try_again(&self) {
        // Take first: `load` may emit LoadFailed synchronously, which writes `failed` again.
        let failed = self.failed.borrow_mut().take();
        match failed {
            Some(u) => self.page.load(&u),
            None => self.page.reload(),
        }
    }

    fn focus_address(&self) {
        self.window.makeFirstResponder(Some(&self.field));
    }

    fn handle(&self, event: PageEvent) {
        match event {
            PageEvent::UrlChanged(u) => {
                *self.current.borrow_mut() = Some(u);
                if self.field.currentEditor().is_none() {
                    self.show_display();
                }
                self.record_page();
            }
            PageEvent::TitleChanged(t) => {
                let title = if t.is_empty() { "Onyx" } else { &t };
                self.window.setTitle(&NSString::from_str(title));
                *self.title.borrow_mut() = t;
                self.record_page();
            }
            PageEvent::LoadStarted => {
                self.notice.setHidden(true);
                self.error.setHidden(true);
                self.page.ns_view().setHidden(false);
            }
            PageEvent::LoadFinished => {
                if !self.warmed.replace(true) {
                    private::warm_initial_process(self.page.web_view());
                }
            }
            PageEvent::LoadFailed { url, reason } => {
                *self.failed.borrow_mut() = url;
                self.error_reason
                    .setStringValue(&NSString::from_str(&reason));
                self.page.ns_view().setHidden(true);
                self.error.setHidden(false);
            }
            PageEvent::CanGoBackChanged(b) => self.back.setEnabled(b),
            PageEvent::CanGoForwardChanged(b) => self.forward.setEnabled(b),
            PageEvent::FirstPaint | PageEvent::FormDirty(_) | PageEvent::IconLinks(_) => {}
        }
    }

    /// The full URL, for editing.
    fn show_full(&self) {
        let full = self
            .current
            .borrow()
            .as_ref()
            .map(|u| u.to_string())
            .unwrap_or_default();
        self.field.setStringValue(&NSString::from_str(&full));
    }

    /// Host with the registrable domain in bold, then the rest of the URL.
    fn show_display(&self) {
        let text = NSMutableAttributedString::new();
        if let Some(url) = self.current.borrow().as_ref() {
            let d = display(url);
            let rest = if d.rest == "/" { "" } else { &d.rest };
            let parts: Vec<(&str, bool)> = if d.host.is_empty() {
                vec![(url.as_str(), false)]
            } else {
                let sub = d.host.strip_suffix(&d.registrable).unwrap_or(&d.host);
                let reg = if sub.len() == d.host.len() {
                    ""
                } else {
                    &d.registrable
                };
                vec![(sub, false), (reg, true), (rest, false)]
            };
            for (s, bold) in parts.into_iter().filter(|(s, _)| !s.is_empty()) {
                text.appendAttributedString(&self.styled(s, bold));
            }
        }
        self.field.setAttributedStringValue(&text);
    }

    fn styled(&self, s: &str, bold: bool) -> Retained<NSAttributedString> {
        let font = self.typography.font(FIELD_SIZE, bold);
        let font: &AnyObject = &font;
        // SAFETY: NSFontAttributeName is an immutable extern static.
        let key = unsafe { NSFontAttributeName };
        let attrs = NSDictionary::from_slices(&[key], &[font]);
        // SAFETY: the attributes dictionary maps an attribute name to an NSFont, as required.
        unsafe { NSAttributedString::new_with_attributes(&NSString::from_str(s), &attrs) }
    }

    fn toolbar_view(&self, id: &str) -> Option<Retained<NSView>> {
        Some(match id {
            "back" => Retained::into_super(Retained::into_super(self.back.clone())),
            "forward" => Retained::into_super(Retained::into_super(self.forward.clone())),
            "reload" => Retained::into_super(Retained::into_super(self.reload.clone())),
            "address" => Retained::into_super(Retained::into_super(Retained::into_super(
                self.field.clone(),
            ))),
            _ => return None,
        })
    }
}

define_class!(
    /// Target for buttons, the address field and menu items; also the toolbar delegate.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxActions"]
    pub struct Actions;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Actions {}

    // SAFETY: the method signatures match NSToolbarDelegate.
    unsafe impl NSToolbarDelegate for Actions {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(
            &self,
            _toolbar: &NSToolbar,
            id: &NSToolbarItemIdentifier,
            _flag: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            let view = browser().and_then(|b| b.toolbar_view(&id.to_string()));
            view.map(|view| {
                let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(self.mtm()), id);
                item.setView(Some(&view));
                item
            })
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_ids()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_ids()
        }
    }

    impl Actions {
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.page.go_back();
            }
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.page.go_forward();
            }
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.page.reload();
            }
        }

        #[unsafe(method(addressEntered:))]
        fn address_entered(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.submit();
            }
        }

        #[unsafe(method(tryAgain:))]
        fn try_again(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.try_again();
            }
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.focus_address();
            }
        }

        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.begin_new_tab();
            }
        }

        #[unsafe(method(closeTab:))]
        fn close_tab(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                b.close_tab();
            }
        }

        #[unsafe(method(reopenClosed:))]
        fn reopen_closed(&self, _sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                let _ = b.controller.borrow_mut().reopen_last();
            }
        }

        #[unsafe(method(undoTabs:))]
        fn undo_tabs(&self, _sender: Option<&AnyObject>) {
            self.undo_or(sel!(undo:), Controller::undo);
        }

        #[unsafe(method(redoTabs:))]
        fn redo_tabs(&self, _sender: Option<&AnyObject>) {
            self.undo_or(sel!(redo:), Controller::redo);
        }

        #[unsafe(method(toggleSidebar:))]
        fn toggle_sidebar(&self, sender: Option<&AnyObject>) {
            if let Some(b) = browser() {
                // SAFETY: NSSplitViewController's own action; `sender` is the menu item or None.
                unsafe { b.split.toggleSidebar(sender) };
            }
        }
    }
);

impl Actions {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }

    /// Text undo while the address field is editing; tab undo otherwise.
    fn undo_or(
        &self,
        text: objc2::runtime::Sel,
        tabs: fn(&mut Controller) -> Result<(), onyx_core::model::TreeError>,
    ) {
        let Some(b) = browser() else { return };
        // The focused editor (address field or a text box in the page) has its own undo.
        let editing = b.field.currentEditor().is_some()
            || b.window
                .firstResponder()
                .and_then(|r| r.undoManager())
                .is_some_and(|m| {
                    if text == sel!(undo:) {
                        m.canUndo()
                    } else {
                        m.canRedo()
                    }
                });
        if editing {
            let app = objc2_app_kit::NSApplication::sharedApplication(self.mtm());
            // SAFETY: a nil target sends the standard action to the first responder.
            unsafe { app.sendAction_to_from(text, None, None) };
        } else {
            let _ = tabs(&mut b.controller.borrow_mut());
        }
    }
}

/// Checks the store's last write about once a second and re-arms itself.
fn schedule_save_check() {
    let when = DispatchTime::try_from(Duration::from_secs(1)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        if let Some(b) = browser() {
            let mut c = b.controller.borrow_mut();
            c.check_save();
            b.banner.setHidden(c.save_error().is_none());
            drop(c);
            schedule_save_check();
        }
    });
}

fn toolbar_ids() -> Retained<NSArray<NSToolbarItemIdentifier>> {
    let ids: Vec<Retained<NSString>> = TOOLBAR_ITEMS
        .iter()
        .map(|s| NSString::from_str(s))
        .collect();
    NSArray::from_retained_slice(&ids)
}

define_class!(
    /// Shows the full URL while editing and the safe display form otherwise.
    // SAFETY: NSTextField may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSTextField))]
    #[name = "OnyxAddressField"]
    pub struct AddressField;

    impl AddressField {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // A pending new tab starts from an empty field.
            if let Some(b) = browser().filter(|b| !b.new_tab.get()) {
                b.show_full();
            }
            // SAFETY: forwards to NSTextField's implementation.
            unsafe { msg_send![super(self), becomeFirstResponder] }
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_did_end_editing(&self, notification: &NSNotification) {
            // SAFETY: forwards to NSTextField's implementation, which sends the action on Return.
            let () = unsafe { msg_send![super(self), textDidEndEditing: notification] };
            if let Some(b) = browser() {
                b.new_tab.set(false);
                b.show_display();
            }
        }
    }
);

impl AddressField {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSTextField's `init` gives an editable, bordered field.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}
