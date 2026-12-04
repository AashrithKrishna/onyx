//! The browser window: toolbar, address field, sidebar, web view and error panel.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAutoresizingMaskOptions, NSBackingStoreType, NSBezelStyle, NSButton,
    NSColor, NSFont, NSFontAttributeName, NSFontManager, NSFontTraitMask, NSImage, NSImageScaling,
    NSImageView, NSLayoutAttribute, NSLayoutConstraintOrientation, NSSplitViewController,
    NSSplitViewItem, NSStackView, NSStackViewGravity, NSTextField, NSToolbar, NSToolbarDelegate,
    NSToolbarItem, NSToolbarItemIdentifier, NSUserInterfaceLayoutOrientation, NSView,
    NSViewController, NSWindow, NSWindowOrderingMode, NSWindowStyleMask, NSWindowTitleVisibility,
    NSWindowToolbarStyle,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSData, NSDictionary, NSMutableAttributedString, NSNotification,
    NSPoint, NSRect, NSSize, NSString, ns_string,
};
use onyx_browser::sleeper::{Level, Rules};
use onyx_browser::{Controller, Event};
use onyx_core::model::SidebarSection;
use onyx_core::url_input::{Navigation, RefusalReason, display, interpret};
use onyx_engine::{PageEvent, PageView};
use onyx_engine_webkit::{WebKitPage, private};
use onyx_settings::Registry as Settings;
use onyx_store::pages::PageCache;
use url::Url;
use uuid::Uuid;

use crate::favicons::Favicons;
use crate::pages::Pages;
use crate::preview::{Memory, Preview};
use crate::sidebar::Sidebar;

/// Snapshot width in pixels (spec §3: about 700 px).
const SNAPSHOT_PIXELS: f64 = 700.0;

const SEARCH_TEMPLATE: &str = "https://www.google.com/search?q={q}";
const FIELD_SIZE: f64 = 13.0;
const TOOLBAR_ITEMS: [&str; 4] = ["back", "forward", "reload", "address"];

/// Interface fonts, from the `ui.font` setting. Step 10's font picker changes this setting.
pub struct Typography {
    family: String,
}

impl Typography {
    /// Registers `ui.font`, then reads it from the saved settings `json`.
    pub fn from_settings(settings: &mut Settings, json: &serde_json::Value) -> Self {
        let key = settings.register(
            "ui.font",
            "system".to_string(),
            "Interface font",
            &["font", "typeface"],
        );
        settings.load_json(json);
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
    pages: RefCell<Pages>,
    /// Holds the shown web view, the snapshot cover and the overlays.
    content: Retained<NSView>,
    /// The tab's last snapshot, shown until its live page first paints.
    cover: Retained<NSImageView>,
    covering: Cell<Option<Uuid>>,
    /// The newest hide of each tab, so a late detach from an older hide is ignored.
    hides: RefCell<HashMap<Uuid, u64>>,
    /// Bumped on each re-arm, so only the newest sleeper timer acts.
    timer_gen: Cell<u64>,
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
    favicons: Rc<Favicons>,
    preview: Preview,
    controller: Rc<RefCell<Controller>>,
    typography: Typography,
    /// The shown tab's URL, for the address field.
    current: RefCell<Option<Url>>,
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
        cache: PageCache,
        rules: Rules,
        favicons: Favicons,
        preview_delay_ms: u64,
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

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1280.0, 800.0));
        let content = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;
        // Web views go below the cover; the overlays added after it sit above both.
        let cover = NSImageView::new(mtm);
        cover.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        cover.setFrame(frame);
        cover.setAutoresizingMask(fill);
        cover.setAccessibilityLabel(Some(ns_string!("Page preview")));
        cover.setHidden(true);
        content.addSubview(&cover);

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

        let favicons = Rc::new(favicons);
        let sidebar = Sidebar::new(mtm, controller.clone(), &typography, favicons.clone());
        let preview = Preview::new(mtm, &typography, preview_delay_ms);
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
            pages: RefCell::new(Pages::new(cache, rules)),
            content,
            cover,
            covering: Cell::new(None),
            hides: RefCell::default(),
            timer_gen: Cell::new(0),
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
            favicons,
            preview,
            controller,
            typography,
            current: RefCell::new(None),
            new_tab: Cell::new(false),
            failed: RefCell::new(None),
            warmed: Cell::new(false),
        });
        BROWSER.with(|b| *b.borrow_mut() = Some(this.clone()));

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
        // First frame: the snapshot only; the web view comes on the next runloop turn.
        this.show_selected(true);
        schedule_save_check();

        // The toolbar asks `Actions` for its items, which reads BROWSER, so it is attached last.
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!("onyx.main"));
        toolbar.setDelegate(Some(ProtocolObject::from_ref(&*this.actions)));
        this.window.setToolbar(Some(&toolbar));
        this.window.makeKeyAndOrderFront(None);
        this.focus_address();
        // Commit the first frame now, so the window is on screen before the web view is built.
        this.window.displayIfNeeded();
        if let Some(transaction) = objc2::runtime::AnyClass::get(c"CATransaction") {
            // SAFETY: +[CATransaction flush] is public QuartzCore API with no arguments.
            let () = unsafe { msg_send![transaction, flush] };
        }
        crate::report_first_frame();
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

    /// Writes any pending save and every awake tab's history now; called on quit.
    pub fn flush(&self) {
        self.pages.borrow().save_all_states();
        self.controller.borrow().flush();
    }

    fn on_controller(&self, event: Event) {
        match event {
            Event::TreeChanged | Event::SpaceChanged(_) => {
                self.sidebar.reload();
                self.drop_closed_pages();
            }
            Event::SelectionChanged(_) => {
                self.sidebar.reload();
                self.show_selected(false);
            }
            // The save check hides the banner again once a write succeeds.
            Event::SaveFailed(e) => {
                eprintln!("onyx: saving tabs failed: {e}");
                self.banner.setHidden(false);
            }
        }
    }

    pub fn favicons(&self) -> &Favicons {
        &self.favicons
    }

    /// The mouse moved onto sidebar row `id` (or off the tabs), at `rect` in `view`.
    pub fn hover_row(&self, id: Option<Uuid>, view: &NSView, rect: NSRect) {
        self.preview.hover(id, view, rect);
    }

    pub fn hover_end(&self) {
        self.preview.end();
    }

    /// The hover delay ran out: fill and show the card for `id`.
    pub fn open_preview(&self, id: Uuid, generation: u64) {
        if !self.preview.is_current(id, generation) {
            return;
        }
        let (title, url) = {
            let c = self.controller.borrow();
            let Some(item) = c.tree().item(id).filter(|i| !i.is_folder()) else {
                return;
            };
            (item.display_title().to_string(), item.url().cloned())
        };
        let live = self.pages.borrow().page_info(id);
        let url = live.as_ref().and_then(|(u, _)| u.clone()).or(url);
        let title = match live.map(|(_, t)| t).filter(|t| !t.is_empty()) {
            Some(t) => t,
            None if title.is_empty() => url.as_ref().map_or("Untitled".into(), |u| u.to_string()),
            None => title,
        };
        let host = url
            .as_ref()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let shown_page = self.shown_page().filter(|_| self.shown() == Some(id));
        let snapshot = match shown_page {
            Some(_) => None,
            None => self.pages.borrow().cache().snapshot(id),
        };
        self.preview
            .show(&title, &host, snapshot, &self.memory_of(id));
        if !self.preview.is_open() {
            // The row's view isn't visible (sidebar collapsed): no card, no sampling.
            return;
        }
        // The shown tab's stored snapshot is stale: take a fresh one for the card.
        if let Some(page) = shown_page {
            page.snapshot_jpeg(
                SNAPSHOT_PIXELS / 2.0,
                Box::new(move |jpeg| {
                    if let Some(b) = browser().filter(|b| b.preview.is_current(id, generation)) {
                        b.preview.set_snapshot(jpeg);
                    }
                }),
            );
        }
        self.preview.schedule_refresh(id);
    }

    pub fn refresh_preview(&self, id: Uuid, generation: u64) {
        if self.preview.is_current(id, generation) && self.preview.is_open() {
            self.preview.set_memory(&self.memory_of(id));
            self.preview.schedule_refresh(id);
        }
    }

    /// The tab's WebContent footprint, and how many other awake tabs share that process.
    fn memory_of(&self, id: Uuid) -> Memory {
        let pages = self.pages.borrow();
        if pages.get(id).is_none() {
            return Memory::Asleep;
        }
        let pids = pages.pids();
        let Some(pid) = pids.iter().find(|(t, _)| *t == id).map(|(_, p)| *p) else {
            return Memory::Measuring;
        };
        match onyx_engine_webkit::memory::footprint(pid) {
            Some(bytes) => Memory::Live {
                bytes,
                shared_with: pids.iter().filter(|(t, p)| *t != id && *p == pid).count(),
            },
            None => Memory::Measuring,
        }
    }

    fn shown(&self) -> Option<Uuid> {
        self.pages.borrow().shown()
    }

    fn shown_page(&self) -> Option<Rc<WebKitPage>> {
        let pages = self.pages.borrow();
        pages.shown().and_then(|id| pages.get(id))
    }

    /// The URL a tab opens at: its live page for pinned tabs and favourites, else its own.
    fn tab_url(&self, id: Uuid) -> Url {
        let c = self.controller.borrow();
        let open = c.device().open_pages.get(&id).map(|p| p.url.clone());
        open.or_else(|| c.tree().item(id)?.url().cloned())
            .unwrap_or_else(|| Url::parse("about:blank").expect("valid URL"))
    }

    /// Shows the selected tab: the old page is snapshotted while still on screen, then
    /// hidden; the new one is attached, or made (lazily) if it has no page yet. `defer` makes
    /// the web view on the next runloop turn, so the first frame shows only the snapshot.
    fn show_selected(&self, defer: bool) {
        let selected = self.controller.borrow().selected();
        let previous = self.shown();
        if selected == previous && previous.is_some() {
            return;
        }
        let old = previous.and_then(|id| Some((id, self.pages.borrow().get(id)?)));
        self.pages.borrow_mut().set_shown(selected);
        if let Some((id, page)) = old {
            self.snapshot_then_detach(id, &page);
        }
        self.notice.setHidden(true);
        self.error.setHidden(true);
        self.cover_off(None);
        let Some(id) = selected else {
            *self.current.borrow_mut() = None;
            self.show_display();
            self.window.setTitle(ns_string!("Onyx"));
            self.back.setEnabled(false);
            self.forward.setEnabled(false);
            return;
        };
        let existing = self.pages.borrow().get(id);
        match existing {
            Some(page) => {
                self.attach(&page);
                self.sync_chrome(id, &page);
            }
            None => {
                let url = self.tab_url(id);
                *self.current.borrow_mut() = Some(url.clone());
                self.show_display();
                self.back.setEnabled(false);
                self.forward.setEnabled(false);
                self.cover_with_snapshot(id);
                if defer {
                    DispatchQueue::main().exec_async(move || {
                        if let Some(b) = browser() {
                            b.create_page(id, url);
                        }
                    });
                } else {
                    self.create_page(id, url);
                }
            }
        }
        self.run_sleeper();
    }

    /// Makes the tab's web view, restoring its saved history, else loading its URL.
    fn create_page(&self, id: Uuid, url: Url) {
        if self.shown() != Some(id) || self.pages.borrow().get(id).is_some() {
            return;
        }
        let mtm = self.window.mtm();
        let page = Rc::new(WebKitPage::new(mtm));
        // Look the browser up on each event: the page owns the sink, so holding an Rc would leak.
        page.set_event_sink(Box::new(move |event| {
            if let Some(b) = browser() {
                b.handle(id, event);
            }
        }));
        let state = self.pages.borrow().cache().state(id);
        self.pages
            .borrow_mut()
            .insert(id, page.clone(), url.clone());
        self.attach(&page);
        let restored = state.is_some_and(|s| page.restore_state(&s));
        if !restored {
            page.load(&url);
        }
    }

    fn attach(&self, page: &WebKitPage) {
        let view = page.ns_view();
        view.setHidden(false);
        view.setFrame(self.content.bounds());
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        self.content.addSubview_positioned_relativeTo(
            &view,
            NSWindowOrderingMode::Below,
            Some(&self.cover),
        );
        // Typing in the address field (at launch, after Cmd-T) keeps the focus.
        if self.field.currentEditor().is_none() {
            self.window.makeFirstResponder(Some(&view));
        }
    }

    /// Takes the hidden page's snapshot while its view is still in the window (behind the new
    /// one), then detaches it. A page that never answers is detached after a second anyway.
    fn snapshot_then_detach(&self, id: Uuid, page: &WebKitPage) {
        // Only the newest hide of a tab may detach it: an older one's callback can land after
        // the tab was shown and hidden again.
        let token = {
            let mut hides = self.hides.borrow_mut();
            let t = hides.entry(id).or_default();
            *t += 1;
            *t
        };
        let cache = self.pages.borrow().cache().clone();
        page.snapshot_jpeg(
            SNAPSHOT_PIXELS,
            Box::new(move |jpeg| {
                if let Some(jpeg) = jpeg {
                    std::thread::spawn(move || {
                        if let Err(e) = cache.put_snapshot(id, &jpeg) {
                            eprintln!("onyx: couldn't save a tab snapshot: {e}");
                        }
                    });
                }
                if let Some(b) = browser() {
                    b.detach_if_hidden(id, token);
                }
            }),
        );
        let when = DispatchTime::try_from(Duration::from_secs(1)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = browser() {
                b.detach_if_hidden(id, token);
            }
        });
    }

    fn detach_if_hidden(&self, id: Uuid, token: u64) {
        if self.shown() == Some(id) || self.hides.borrow().get(&id) != Some(&token) {
            return;
        }
        if let Some(page) = self.pages.borrow().get(id) {
            page.ns_view().removeFromSuperview();
        }
    }

    fn cover_with_snapshot(&self, id: Uuid) {
        let jpeg = self.pages.borrow().cache().snapshot(id);
        let image =
            jpeg.and_then(|j| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&j)));
        if let Some(image) = image {
            self.cover.setImage(Some(&image));
            self.cover.setHidden(false);
            self.covering.set(Some(id));
        }
    }

    /// Removes the snapshot cover, if it covers `id` (or anything, for `None`).
    fn cover_off(&self, id: Option<Uuid>) {
        if id.is_none() || self.covering.get() == id {
            self.cover.setHidden(true);
            self.cover.setImage(None);
            self.covering.set(None);
        }
    }

    /// Address field, title and buttons for the shown page.
    fn sync_chrome(&self, id: Uuid, page: &WebKitPage) {
        let (url, title) = self.pages.borrow().page_info(id).unwrap_or_default();
        *self.current.borrow_mut() = page.current_url().or(url);
        if self.field.currentEditor().is_none() {
            self.show_display();
        }
        let title = if title.is_empty() { "Onyx" } else { &title };
        self.window.setTitle(&NSString::from_str(title));
        // SAFETY: property getters on the main thread.
        let (back, forward) =
            unsafe { (page.web_view().canGoBack(), page.web_view().canGoForward()) };
        self.back.setEnabled(back);
        self.forward.setEnabled(forward);
        let failure = self.pages.borrow().failure(id);
        self.show_failure(failure, page);
    }

    /// The error panel for the shown page's last failed load, or the page if it has none.
    fn show_failure(&self, failure: Option<(Option<Url>, String)>, page: &WebKitPage) {
        match failure {
            Some((url, reason)) => {
                *self.failed.borrow_mut() = url;
                self.error_reason
                    .setStringValue(&NSString::from_str(&reason));
                page.ns_view().setHidden(true);
                self.error.setHidden(false);
            }
            None => {
                self.failed.borrow_mut().take();
                page.ns_view().setHidden(false);
                self.error.setHidden(true);
            }
        }
    }

    /// Releases pages of tabs that were closed.
    fn drop_closed_pages(&self) {
        let ids = self.pages.borrow().ids();
        let gone: Vec<Uuid> = {
            let c = self.controller.borrow();
            ids.into_iter()
                .filter(|id| c.tree().item(*id).is_none())
                .collect()
        };
        for id in gone {
            let page = self.pages.borrow_mut().drop_closed(id);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
            }
        }
    }

    /// Puts to sleep what the sleeper says is due, then re-arms its timer.
    fn run_sleeper(&self) {
        let due = self.pages.borrow_mut().due();
        self.sleep(due);
        self.arm_sleeper();
    }

    fn sleep(&self, ids: Vec<Uuid>) {
        if !ids.is_empty() {
            eprintln!("onyx: putting {} tabs to sleep", ids.len());
        }
        for id in ids {
            let page = self.pages.borrow_mut().take(id);
            if let Some(page) = page {
                page.ns_view().removeFromSuperview();
            }
        }
    }

    fn arm_sleeper(&self) {
        let generation = self.timer_gen.get() + 1;
        self.timer_gen.set(generation);
        let Some(wait) = self.pages.borrow().next_wait() else {
            return;
        };
        let when =
            DispatchTime::try_from(Duration::from_secs_f64(wait)).unwrap_or(DispatchTime::NOW);
        let _ = DispatchQueue::main().after(when, move || {
            if let Some(b) = browser().filter(|b| b.timer_gen.get() == generation) {
                b.run_sleeper();
            }
        });
    }

    /// The system says memory is short.
    pub fn on_memory_pressure(&self, level: Level) {
        let ids = self.pages.borrow_mut().on_pressure(level);
        eprintln!(
            "onyx: memory pressure ({level:?}), sleeping {} tabs",
            ids.len()
        );
        self.sleep(ids);
        self.arm_sleeper();
    }

    /// Onyx went to the background.
    pub fn on_background(&self) {
        let ids = self.pages.borrow_mut().on_background();
        self.sleep(ids);
        self.arm_sleeper();
    }

    /// Records the page a tab committed.
    fn record_page(&self, id: Uuid) {
        let Some((Some(url), title)) = self.pages.borrow().page_info(id) else {
            return;
        };
        if url.scheme() == "about" {
            return;
        }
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
        let new_tab = self.new_tab.replace(false) || self.shown().is_none();
        match interpret(&self.field.stringValue().to_string(), SEARCH_TEMPLATE) {
            Navigation::Go(u) | Navigation::Search(u) if new_tab => {
                self.open_tab(u);
                if let Some(page) = self.shown_page() {
                    self.window.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Go(u) | Navigation::Search(u) => {
                if let Some(page) = self.shown_page() {
                    page.load(&u);
                    self.window.makeFirstResponder(Some(&page.ns_view()));
                }
            }
            Navigation::Refused(RefusalReason::JavascriptScheme) => self.notice.setHidden(false),
            Navigation::Refused(RefusalReason::Empty) => {}
        }
    }

    fn try_again(&self) {
        // Take first: `load` may emit LoadFailed synchronously, which writes `failed` again.
        let failed = self.failed.borrow_mut().take();
        let Some(page) = self.shown_page() else {
            return;
        };
        match failed {
            Some(u) => page.load(&u),
            None => page.reload(),
        }
    }

    fn focus_address(&self) {
        self.window.makeFirstResponder(Some(&self.field));
    }

    /// An event from tab `id`'s page. Only the shown tab drives the toolbar and error view.
    fn handle(&self, id: Uuid, event: PageEvent) {
        let shown = self.shown() == Some(id);
        match event {
            PageEvent::UrlChanged(u) => {
                self.pages.borrow_mut().set_url(id, u.clone());
                if shown {
                    *self.current.borrow_mut() = Some(u);
                    if self.field.currentEditor().is_none() {
                        self.show_display();
                    }
                }
                self.record_page(id);
            }
            PageEvent::TitleChanged(t) => {
                if shown {
                    let title = if t.is_empty() { "Onyx" } else { &t };
                    self.window.setTitle(&NSString::from_str(title));
                }
                self.pages.borrow_mut().set_title(id, t);
                self.record_page(id);
            }
            PageEvent::LoadStarted => {
                self.pages.borrow_mut().set_failure(id, None);
                if let Some(page) = self.shown_page().filter(|_| shown) {
                    self.notice.setHidden(true);
                    self.show_failure(None, &page);
                }
            }
            PageEvent::LoadFinished => {
                self.cover_off(Some(id));
                if !self.warmed.replace(true)
                    && let Some(page) = self.pages.borrow().get(id)
                {
                    private::warm_initial_process(page.web_view());
                }
            }
            PageEvent::LoadFailed { url, reason } => {
                let failure = Some((url, reason));
                self.pages.borrow_mut().set_failure(id, failure.clone());
                if let Some(page) = self.shown_page().filter(|_| shown) {
                    self.cover_off(Some(id));
                    self.show_failure(failure, &page);
                }
            }
            PageEvent::CanGoBackChanged(b) if shown => self.back.setEnabled(b),
            PageEvent::CanGoForwardChanged(b) if shown => self.forward.setEnabled(b),
            PageEvent::FirstPaint => self.cover_off(Some(id)),
            PageEvent::FormDirty(dirty) => self.pages.borrow_mut().set_dirty(id, dirty),
            PageEvent::IconLinks(json) => {
                let url = self.pages.borrow().page_info(id).and_then(|(u, _)| u);
                if let Some(url) = url {
                    self.favicons.refresh(&url, &json, || {
                        if let Some(b) = browser() {
                            b.sidebar.reload();
                        }
                    });
                }
            }
            PageEvent::CanGoBackChanged(_) | PageEvent::CanGoForwardChanged(_) => {}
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
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.go_back();
            }
        }

        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.go_forward();
            }
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.reload();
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
